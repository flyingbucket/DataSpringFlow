"""Query and profile contracts against disposable private and shared registries."""

import json
import sqlite3
from pathlib import Path

from test_views import RegistryCase

from pydsf import FileHit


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
        self.assertIn("--all", self.stderr)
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


class Profiles(RegistryCase):
    def setUp(self):
        super().setUp()
        self.schema = {
            "dataset": {
                "type": "object",
                "required": ["level"],
                "properties": {
                    "level": {"enum": ["a", "b"]},
                    "count": {"type": "integer"},
                },
            },
            "file": {
                "type": "object",
                "required": ["num"],
                "properties": {"num": {"type": "integer", "minimum": 1}},
            },
        }
        self.spec = self.root / "schema.json"
        self.spec.write_text(json.dumps(self.schema))
        self.add = ("profile", "add", "acme.data/1", "--schema", self.spec)
        self.cli(*self.add)
        self.valid = {"meta_schema": "acme.data/1", "level": "a"}
        self.file.write_bytes(b"abc")

    def test_reject_invalid_definitions(self):
        for schema in [
            {"dataset": {"required": "wrong"}},
            {"dataset": {"$ref": "file:///missing.json"}},
            {"description_template": "{{unclosed"},
        ]:
            self.spec.write_text(json.dumps(schema))
            self.cli("profile", "add", "broken/1", "--schema", self.spec, code=1)
        self.assertNotIn("broken", self.cli("profile", "list"))

    def test_atomic_validation(self):
        self.assertEqual(
            json.loads(self.cli("profile", "show", "acme.data/1")), self.schema
        )
        self.assertIn("acme.data/1", self.cli("profile", "list"))
        for extra, reason in [
            ({"meta_schema": "acme.data/1"}, "level"),
            (dict(self.valid, count="1"), "count"),
            (dict(self.valid, level="bad"), "level"),
            ({"meta_schema": "unknown/1"}, "unknown"),
        ]:
            with self.assertRaisesRegex(ValueError, reason):
                self.s.register(
                    "checked", "v1", str(self.file), str(self.root), extra=extra
                )
            self.assertFalse(self.s.find(["name = checked"]))
            # No description is left behind for the refused registration.
            self.assertFalse(list((self.root / "descriptions").glob("checked@*")))
        self.s.register(
            "checked", "v1", str(self.file), str(self.root), extra=self.valid
        )
        key = "checked@v1"
        with self.assertRaisesRegex(ValueError, "level"):
            self.s.set_extra(key, {"level": "c"})
        self.assertEqual(self.s.find(["name = checked"])[0].metadata.extra, self.valid)
        self.s.set_file_extra(key, [{"path": ".", "extra": {"num": 2, "other": 1}}])
        with self.assertRaisesRegex(ValueError, "num"):
            self.s.set_file_extra(key, [{"path": ".", "extra": {"num": 0}}], merge=True)
        with self.assertRaisesRegex(ValueError, "num"):
            self.s.set_file_extra(key, [{"path": ".", "extra": {}}])
        self.assertEqual(self.s.list_files(key)[0].extra, {"num": 2, "other": 1})
        self.s.update_merkle(key)
        self.assertEqual(self.s.list_files(key)[0].extra["num"], 2)
        self.cli("profile", "delete", "acme.data/1", code=1)
        self.assertIn("1 dataset", self.stderr)
        self.spec.write_text("{}")
        self.cli(*self.add, code=1)
        self.assertIn("immutable", self.stderr)
        self.cli("profile", "add", "acme.data/2", "--schema", self.spec)
        self.cli("profile", "delete", "acme.data/2")
        self.assertEqual(json.loads(self.cli("profile", "check", "--json")), [])

    def test_rules_and_batch(self):
        self.cli("profile", "require", "fi", "acme.data")
        with self.assertRaisesRegex(ValueError, "meta_schema"):
            self.s.update_merkle("first@v1")
        with self.assertRaisesRegex(ValueError, "meta_schema"):
            self.s.register("fine", "v1", str(self.file), str(self.root))
        before = self.cli("list", "--json")
        violations = json.loads(
            self.cli("profile", "check", "--prefix", "first", "--json")
        )
        self.assertEqual([v["id"] for v in violations], ["first@v1"])
        self.assertIn("meta_schema", violations[0]["reason"])
        self.assertEqual(before, self.cli("list", "--json"))
        manifest = self.root / "batch.jsonl"
        manifest.write_text(
            "".join(
                json.dumps(
                    {
                        "name": name,
                        "tag": "v1",
                        "path": str(self.file),
                        "script_path": str(self.root),
                        "extra": extra,
                    }
                )
                + "\n"
                for name, extra in [
                    ("fine", self.valid),
                    ("fish", dict(self.valid, level="invalid")),
                    ("plain", {}),
                ]
            )
        )
        res = [
            json.loads(line)
            for line in self.cli("register", "--from", manifest, code=1).splitlines()
        ]
        self.assertEqual(
            [r["outcome"] for r in res], ["registered", "failed", "registered"]
        )
        self.assertIn("level", res[1]["reason"])

    def test_profile_scope(self):
        args = (
            "register",
            "--global",
            "--name",
            "other",
            "--tag",
            "v1",
            "--path",
            self.file,
            "--script-path",
            self.root,
            "--extra",
            "level=a",
            "--extra",
            "meta_schema=acme.data/1",
        )
        self.cli(*args, code=1)
        self.assertIn("unknown profile", self.stderr)
        self.cli(*self.add, "--global")
        self.cli(*args)
        self.admin("dsf-unassigned-group")
        self.cli(*self.add, "--global", code=1)
        self.cli("profile", "require", "raw", "acme.data", "--global", code=1)
        self.assertEqual(
            json.loads(self.cli("profile", "check", "--global", "--json")), []
        )
        self.assertEqual(
            len(json.loads(self.cli("files", "--all", "--global", "--json"))), 1
        )
        self.assertEqual(len(self.s.find_files([], scope="global")), 1)
        self.assertEqual(len(self.s.find_files([], scope="private")), 1)

    def test_v9_backup(self):
        self.s.view_create("grouped", ["tag"])
        with sqlite3.connect(self.private) as db:
            db.executescript(
                "ALTER TABLE files DROP COLUMN digest_source;"
                "ALTER TABLE files DROP COLUMN digest_origin;"
                "DROP TABLE profile_rules; DROP TABLE profiles; PRAGMA user_version=9;"
            )

            def snapshot(db):
                # The file columns that exist in every version compared here.
                columns = ",".join(
                    row[1]
                    for row in db.execute("PRAGMA table_info(files)")
                    if not row[1].startswith("digest_")
                )
                return [
                    db.execute(f"SELECT {columns} FROM files").fetchall()
                    if table == "files"
                    else db.execute("SELECT * FROM " + table).fetchall()
                    for table in ("datasets", "files", "views", "dataset_deps")
                ]

            before = snapshot(db)
        db.close()
        self.cli("list")
        self.cli("migrate")
        for path, version in [(self.private, 11), (str(self.private) + ".bak-v9", 9)]:
            with sqlite3.connect(path) as db:
                self.assertEqual(
                    db.execute("PRAGMA user_version").fetchone(), (version,)
                )
                self.assertEqual(snapshot(db), before)
                self.assertEqual(
                    db.execute("PRAGMA integrity_check").fetchone(), ("ok",)
                )
            db.close()

    def test_bulk(self):
        def outcomes(*args, code=0):
            return [
                json.loads(line)["outcome"]
                for line in self.cli(*args, code=code).splitlines()
            ]

        views = self.root / "views"
        views.mkdir()
        a = views / "a.yaml"
        a.write_text("name: by-tag\ngroup_by: [tag]\n")
        (views / "b.json").write_text(
            json.dumps({"name": "by-name", "group_by": ["name"]})
        )
        (views / "ignored.txt").write_text("unrelated")
        create = ("view", "create", "--from", views, "--scope", "private")
        self.assertEqual(outcomes(*create), ["created", "created"])
        self.assertEqual(outcomes(*create), ["skipped", "skipped"])
        a.write_text("name: by-tag\ngroup_by: [owner]\n")
        self.assertEqual(outcomes(*create, code=1), ["failed", "skipped"])
        self.assertEqual(outcomes(*create, "--overwrite"), ["created", "skipped"])
        self.assertEqual(self.s.view_list()[1]["group_by"], ["owner"])
        self.assertEqual(
            outcomes("view", "create", "--from", views, "--global"),
            ["created", "created"],
        )
        profiles = self.root / "profiles"
        profiles.mkdir()
        (profiles / "a.yml").write_text(
            "name: lab\nversion: 1\ndataset:\n  required: [value]\n"
        )
        (profiles / "b.json").write_text(
            json.dumps({"id": "acme.data/1", "schema": self.schema})
        )
        bulk = ("profile", "add", "--from", profiles)
        self.assertEqual(outcomes(*bulk), ["created", "skipped"])
        self.assertEqual(outcomes(*bulk), ["skipped", "skipped"])
        (profiles / "a.yml").write_text("id: lab/1\nschema: {}\n")
        (profiles / "error.json").write_text("[")
        (profiles / "last.json").write_text(
            json.dumps({"id": "acme.data/2", "schema": self.schema})
        )
        self.assertEqual(
            outcomes(*bulk, code=1), ["failed", "skipped", "failed", "created"]
        )

    def test_descriptions(self):
        schema = dict(
            self.schema,
            description_template="# {{extra.level}} {{extra.loc.name}} {{extra.count}}",
        )
        self.spec.write_text(json.dumps(schema))
        self.cli("profile", "add", "acme.data/2", "--schema", self.spec)
        fields = dict(
            self.valid, meta_schema="acme.data/2", loc={"name": "lab"}, count=3
        )
        self.s.register("doc", "v1", str(self.file), str(self.root), extra=fields)
        path = Path(self.s.query_meta("doc@v1")[0].metadata.description_path)
        self.assertTrue(path.read_text().startswith("# a lab 3\n<!-- dsf-generated"))
        self.s.set_extra("doc@v1", {"level": "b"})
        regen = ("describe", "--regenerate", "doc@v1")
        self.assertIn("regenerated", self.cli(*regen))
        self.assertIn("# b lab 3", path.read_text())
        for edited in ("manual\n" + path.read_text(), "no marker"):
            path.write_text(edited)
            self.assertIn("skipped", self.cli(*regen))
            self.assertEqual(path.read_text(), edited)
        self.s.register(
            "custom",
            "v1",
            str(self.file),
            str(self.root),
            extra=fields,
            description_path=str(self.file),
        )
        self.assertIn("skipped", self.cli("describe", "--regenerate", "custom@v1"))
        self.assertEqual(self.file.read_bytes(), b"abc")
