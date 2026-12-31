"""Registration from a caller's file list: listed SHA-256 digests are adopted unread."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from registry_fixture import isolated_service

FILES = {"manifest.json": b"{}", "a.bin": b"abc", "sub/b.bin": b"xyz"}


def sha(data):
    return hashlib.sha256(data).hexdigest()


class FileListTests(unittest.TestCase):
    def setUp(self):
        self.svc = isolated_service(self.addCleanup)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.data = self.root / "data"
        for name, content in FILES.items():
            path = self.data / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)

    def listing(self, without=()):
        rows = []
        for name, content in FILES.items():
            row = {"path": name, "size": len(content), "source": "vendor list"}
            if name not in without:
                row["sha256"] = sha(content)
            rows.append(row)
        return rows

    def register(self, name="data", **kwargs):
        events = []
        self.svc.register(name, "v1", str(self.data), str(self.root), progress=events.append, **kwargs)
        return events[-1]["bytes_read"]

    def rows(self, name="data"):
        return {r.rel_path.as_posix(): r for r in self.svc.list_files(f"{name}@v1") if r.entry_type == "file"}

    def test_listed_digests_are_adopted_and_the_rest_is_read(self):
        self.assertEqual(self.register(files=self.listing(without=["manifest.json"])), 2)
        meta = self.svc.query_meta("data@v1")[0].metadata
        self.assertEqual((meta.merkle_version, meta.sha256_enabled, meta.file_count), (3, True, 3))
        rows = self.rows()
        self.assertEqual(rows["manifest.json"].digest_origin, "measured")
        for name in ("a.bin", "sub/b.bin"):
            self.assertEqual(rows[name].digest_origin, "provided")
            self.assertEqual(rows[name].digest_source, "vendor list")
            self.assertEqual(rows[name].sha256, sha(FILES[name]))
            self.assertEqual(rows[name].content_hash, rows[name].sha256)

        # A full verification reads everything; provided digests become measured, the root stays.
        root = meta.hash
        self.assertEqual(str(self.svc.verify_self("data@v1").status), "Healthy")
        self.assertEqual({r.digest_origin for r in self.rows().values()}, {"measured"})
        self.assertEqual(self.svc.query_meta("data@v1")[0].metadata.hash, root)

    def test_list_from_a_jsonl_file_and_measure(self):
        listed = self.root / "files.jsonl"
        listed.write_text("".join(json.dumps(r) + "\n" for r in self.listing()))
        self.assertEqual(self.register(files=str(listed)), 0)
        self.assertEqual(self.register("measured", files=self.listing(), measure=True), 8)
        hashes = {self.svc.query_meta(f"{n}@v1")[0].metadata.hash for n in ("data", "measured")}
        self.assertEqual(len(hashes), 1)
        # Registrations made the default way have no origin.
        self.register("plain", sha256=True)
        self.assertEqual({r.digest_origin for r in self.rows("plain").values()}, {None})
        self.assertEqual(len(self.svc.compare("data@v1", "plain@v1")["shared"]), 3)

    def test_a_list_that_disagrees_with_the_directory_is_refused(self):
        cases = {
            "not in the file list": self.listing()[1:],
            "not a regular file of the dataset": self.listing() + [{"path": "ghost", "size": 1}],
            "size differs": [dict(r, size=r["size"] + 1) if r["path"] == "a.bin" else r for r in self.listing()],
        }
        for message, files in cases.items():
            with self.assertRaisesRegex(Exception, message):
                self.register(files=files)
            self.assertEqual(self.svc.find(["name = data"]), [])
        wrong = [dict(r, sha256=sha(b"ABC")) if r["path"] == "a.bin" else r for r in self.listing()]
        with self.assertRaisesRegex(Exception, "differs from the file list"):
            self.register(files=wrong, measure=True)
        with self.assertRaisesRegex(ValueError, "unknown field"):
            self.register(files=[dict(self.listing()[0], mode="provided")])


if __name__ == "__main__":
    unittest.main()
