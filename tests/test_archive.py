import hashlib
import os
import tempfile
import unittest
from pathlib import Path

from pydsf import BackendAddr, BusyStatus, DatasetStatus, FileRow
from registry_fixture import isolated_service


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        self.svc = isolated_service(self.addCleanup)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.data = Path(tmp.name)
        self.a = self.data / "a"
        self.a.write_bytes(b"abc")
        os.utime(self.a, (100, 100))
        self.args = ("data", "v1", tmp.name, str(self.a))

    def test_sha256_single_pass_and_updates(self):
        # Cross the Rust read buffer boundary and include an incomplete final chunk.
        payload = b"abcd" * (4 * 1024 * 1024) + b"end"
        self.a.write_bytes(payload)
        os.utime(self.a, (100, 100))
        events = []
        self.svc.register("data", "v1", str(self.a), str(self.data), sha256=True,
                          progress=events.append)
        self.assertEqual(events[-1]["bytes_read"], len(payload))
        self.assertEqual(events[-1]["completed_files"], 1)
        self.assertTrue(self.svc.query_meta("data@v1")[0].metadata.sha256_enabled)

        def row():
            item, = self.svc.list_files("data@v1")
            return item

        self.assertEqual(row().rel_path, Path("."))
        expected = hashlib.sha256(payload).hexdigest()
        self.assertEqual(row().sha256, expected)
        self.svc.set_file_extra("data@v1", [{"path": ".", "extra": {"sha256": "vendor"}}])
        self.svc.update_merkle("data@v1", mode="quick", progress=events.append)
        self.assertEqual(events[-1]["bytes_read"], 0)
        self.assertEqual(row().sha256, expected)
        self.a.write_bytes(b"new")
        self.assertEqual(self.svc.verify_self("data@v1").status, DatasetStatus.Broken)
        self.assertEqual(row().sha256, expected)
        self.svc.update_merkle("data@v1", mode="quick", progress=events.append)
        self.assertEqual(events[-1]["bytes_read"], 3)
        self.assertEqual(row().sha256, hashlib.sha256(b"new").hexdigest())
        self.assertEqual(row().extra, {"sha256": "vendor"})
        self.svc.register(*self.args, overwrite=True)
        self.assertFalse(self.svc.query_meta("data@v1")[0].metadata.sha256_enabled)
        self.assertIsNone(row().sha256)

    def test_sha256_survives_empty_dataset(self):
        self.a.unlink()
        self.svc.register("empty", "v1", str(self.data), str(self.data), sha256=True)
        self.a.write_bytes(b"hello")
        self.svc.update_merkle("empty@v1")
        item, = self.svc.list_files("empty@v1")
        self.assertEqual(item.sha256, hashlib.sha256(b"hello").hexdigest())

    def test_metadata_files_progress_and_diff(self):
        events = []
        self.svc.register(*self.args, extra={"range": [1, 2]}, script_commit="abc",
                          progress=events.append, jobs=1)
        self.assertEqual(events[-1]["bytes_read"], 3)
        meta = self.svc.query_meta("data@v1")[0].metadata
        self.assertEqual(meta.extra["range"], [1, 2])
        self.assertEqual(meta.script_commit, "abc")
        self.assertEqual(meta.merkle_version, 2)
        graph = self.svc.query_dependency_graph("data@v1")
        self.assertEqual(graph["nodes"][0]["status"], "unverified")
        self.assertEqual(self.svc.query_dependency_graph("data@v1", verify="quick")["nodes"][0]["status"], "healthy")
        with self.assertRaises(FileExistsError):
            self.svc.register(*self.args)
        self.svc.set_extra("data@v1", {"team": "qa"})
        self.svc.set_file_extra("data@v1", [{"path": "a", "extra": {"rows": 2}}])
        self.svc.update_merkle("data@v1", mode="quick", progress=events.append)
        self.assertEqual(events[-1]["bytes_read"], 0)
        row, = self.svc.list_files("data@v1")
        self.assertIsInstance(row, FileRow)
        self.assertEqual(row.extra, {"rows": 2})
        self.assertEqual(row.content_hash, meta.script_hash)
        self.assertEqual(row.rel_path, Path("a"))
        self.svc.set_file_extra("data@v1", [{"path": row.rel_path, "extra": {"rows": 3}}])
        self.assertEqual(self.svc.list_files("data@v1")[0].extra["rows"], 3)
        self.a.rename(self.data / "b")
        result = self.svc.verify_self("data@v1", mode="quick", show_diff=True)
        self.assertEqual(result.mode, "quick")
        self.assertEqual(result.status, DatasetStatus.Broken)
        self.assertEqual(result.diff["removed"], ["a"])
        self.assertEqual(result.diff["added"], ["b"])
        self.svc.register("copy", "v1", str(self.data), str(self.data))
        self.assertEqual(self.svc.compare("data@v1", "copy@v1")["shared"][0]["b"], ["b"])

    def test_fence_error_mapping_and_unlock(self):
        with self.assertRaises(ValueError):
            self.svc.register("bad/id", *self.args[1:])
        with self.assertRaises(FileNotFoundError):
            self.svc.query_meta("missing@v1")
        self.svc.register(*self.args)
        self.svc.mark_status("data@v1", BusyStatus.Modifying)
        meta = self.svc.query_meta("data@v1")[0].metadata
        self.assertIn("@", meta.busy_owner)
        self.assertIsNotNone(meta.busy_since)
        with self.assertRaises(RuntimeError):
            self.svc.register(*self.args, overwrite=True)
        self.svc.unlock("data@v1")
        self.assertIsNone(self.svc.query_meta("data@v1")[0].metadata.busy_owner)

    def test_remote_targets_are_unsupported(self):
        for method, args in [
            ("register", self.args), ("query_meta", ()), ("list_files", ()),
            ("update_merkle", ()), ("delete_metadata", ()), ("verify_self", ()),
            ("verify_deep", ()), ("mark_status", ("data@v1", BusyStatus.Free)),
            ("set_extra", ("data@v1", {})), ("set_file_extra", ("data@v1", [])),
            ("unlock", ()),
        ]:
            with self.subTest(method=method), self.assertRaises(NotImplementedError):
                getattr(self.svc, method)(*(args or ("data@v1",)),
                                          target_backend=BackendAddr.remote_global("https://example.invalid"))
