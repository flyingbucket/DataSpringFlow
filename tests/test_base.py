"""Query and profile contracts against disposable private and shared registries."""

import json
from pathlib import Path

from pydsf import FileHit
from test_views import RegistryCase


class Queries(RegistryCase):
    def test_filter(self):
        self.register(
            "second", {"start": "2026-05-01", "end": "2026-06-30", "n": [7, 10]}
        )
        conditions = ["extra.start >= 2026-05-01", "extra.n > 9"]
        self.assertEqual(
            [r.metadata.id() for r in self.s.find(where=conditions)], ["second@v1"]
        )
        self.assertFalse(self.s.find(conditions, prefix="first"))
        overlap = "overlaps(extra.start, extra.end, 2026-04-01, 2026-05-01)"
        rows = json.loads(
            self.cli(
                "list",
                "--where",
                overlap,
                "--where",
                'extra.query.schema in (x, "b")',
                "--json",
            )
        )
        self.assertEqual([m["extra"] for m in rows], [self.data])
        self.assertEqual(self.s.group(["tag"], where=[overlap])["dataset_count"], 1)
        self.assertEqual(len(self.s.find(["extra.n <= 7"])), 1)
        self.assertFalse(self.s.find(["extra.n < 7"]))
        self.assertEqual(self.s.find(["extra.start <= 0"]), [])
        with self.assertRaisesRegex(ValueError, "databento.*extra.vendor"):
            self.s.find(["extra.vendor < 9"])
        with self.assertRaisesRegex(ValueError, "column.*extra.n"):
            self.s.find(["extra.n in (7,)"])
        self.assertEqual(
            json.loads(self.cli("list", "--where", "extra.typo = 0", "--json")), []
        )
        self.assertIn("这个键在 0 个数据集上有值", self.stderr)
        self.assertIn("extra.typo", self.stderr)

    def test_files(self):
        self.cli("files", code=2)
        self.assertIn("--where", self.stderr)
        self.file.write_bytes(b"abc")
        (single,) = self.s.find_files(["name = first"])
        self.assertIsInstance(single, FileHit)
        self.assertEqual(single.path, self.file)
        folder = self.root / "data"
        folder.mkdir()
        (folder / "a").write_bytes(b"abc")
        (folder / "b").write_bytes(b"xy")
        (folder / "link").symlink_to(folder / "a")
        self.s.register("multi", "v1", str(folder), str(self.root), sha256=True)
        key = "multi@v1"
        before = self.s.find(["name = multi"])[0].metadata
        self.s.set_file_extra(
            key, [{"path": "a", "extra": {"n": 10, "nested": {"a": 1}}}]
        )
        manifest = self.root / "changes"
        manifest.write_text(
            json.dumps(
                {"path": "a", "extra": {"date": "2026-10-05", "nested": {"b": 2}}}
            )
        )
        self.cli("set-file-extra", key, "--from", manifest, "--merge")
        filters = [
            "date >= 2026-10-01",
            "size in (3, 4)",
            "overlaps(size,n,9,11)",
            "sha256 exists",
        ]
        (hit,) = self.s.find_files(["name = multi"], filters)
        self.assertEqual(
            (hit.path, hit.rel_path, hit.dataset_id), (folder / "a", Path("a"), key)
        )
        self.assertTrue(hit.path.is_file())
        self.assertEqual(hit.extra["nested"], {"b": 2})
        self.assertEqual(len(hit.sha256), 64)
        self.assertEqual(len(self.s.find_files([])), 3)
        rows = json.loads(
            self.cli(
                "files",
                "--where",
                "name = multi",
                "--file-where",
                "date = 2026-10-05",
                "--json",
            )
        )
        self.assertEqual([r["path"] for r in rows], [str(hit.path)])
        with self.assertRaises(ValueError):
            self.s.set_file_extra(
                key,
                [{"path": "a", "extra": {"n": 0}}, {"path": "bad", "extra": {}}],
                merge=True,
            )
        self.assertEqual(
            self.s.find_files(["name = multi"], filters)[0].extra, hit.extra
        )
        self.cli("set-file-extra", key, "--from", manifest)
        self.assertNotIn("n", self.s.find_files(["name = multi"])[0].extra)
        after = self.s.find(["name = multi"])[0].metadata
        self.assertEqual(
            (before.hash, before.last_verify_status),
            (after.hash, after.last_verify_status),
        )
