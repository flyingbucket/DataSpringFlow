"""Query and profile contracts against disposable private and shared registries."""

import json
import sqlite3
from pathlib import Path

from datetime import date, datetime, timedelta, timezone

from test_views import RegistryCase

from pydsf import CheckError, col, count, date_trunc, lit, to_timestamp
from pydsf import query as q


class Queries(RegistryCase):
    def ids(self, *conditions):
        rows = self.s.datasets().filter(*conditions).select("id").check().collect()
        return sorted(r["id"] for r in rows)

    def test_filter(self):
        self.register(
            "second", {"start": "2026-05-01", "end": "2026-06-30", "n": [7, 10]}
        )
        start = to_timestamp("extra.start")
        self.assertEqual(
            self.ids(start >= date(2026, 5, 1), col("extra.n").contains(10)),
            ["second@v1"],
        )
        self.assertEqual(self.ids(col("extra.query.schema").contains("b")), ["first@v1"])
        self.assertEqual(
            self.ids(col("name").starts_with("fir") | col("extra.n").is_null()),
            ["first@v1"],
        )
        self.assertEqual(self.ids(~(col("extra.site") == "north")), [])
        self.assertEqual(self.ids(col("extra.site").is_in({"north", 3})), ["first@v1"])
        # A key nobody has set is a missing value, not a mistake.
        self.assertEqual(self.ids(col("extra.typo") == 0), [])
        rows = json.loads(self.cli("list", "--prefix", "sec", "--json"))
        self.assertEqual([m["id"] for m in rows], ["second@v1"])
        with self.assertRaisesRegex(ValueError, "cannot compare text with number"):
            self.ids(col("name") < 9)
        with self.assertRaisesRegex(ValueError, "available: id"):
            self.s.datasets().select("id").filter(col("name") == "first").collect()

    def test_python_values_become_constants(self):
        """Arguments are evaluated by Python; what reaches the query is the result."""
        day = date(2026, 4, 30)
        east = timezone(timedelta(hours=8))
        prefix = "fir"
        cases = [
            (to_timestamp("extra.end") > day + timedelta(days=1), []),
            (to_timestamp("extra.end") >= day + timedelta(days=1), ["first@v1"]),
            # Midnight on 1 May in UTC+8 is still 30 April in UTC.
            (to_timestamp("extra.end") > datetime(2026, 5, 1, tzinfo=east), ["first@v1"]),
            (col("name") == prefix + "st", ["first@v1"]),
            (col("total_bytes") == 6 // 2, ["first@v1"]),
            (col("total_bytes") == 3.0, ["first@v1"]),
            (col("total_bytes") < 2.5, []),
            (col("total_bytes").is_in(range(5)), ["first@v1"]),
            (col("total_bytes").is_in(x for x in (3, 4)), ["first@v1"]),
            (lit(True) & (col("name") == "first"), ["first@v1"]),
            (col("name") == "' OR 1=1 --", []),
        ]
        for condition, expected in cases:
            self.assertEqual(self.ids(condition), expected, condition)
        # 2**53 + 1 is kept exactly.
        self.s.set_extra("first@v1", {"big": 2**53 + 1})
        self.assertEqual(self.ids(col("extra.big") == 2**53 + 1), ["first@v1"])
        self.assertEqual(self.ids(col("extra.big") == 2**53), [])
        name = col("name")
        mistakes = [
            (TypeError, "is_null", lambda: name == None),  # noqa: E711
            (TypeError, "list", lambda: name == ["first"]),
            (TypeError, "Decimal", lambda: name == __import__("decimal").Decimal(1)),
            (TypeError, "function", lambda: name == (lambda row: row)),
            (TypeError, "function", lambda: self.s.datasets().filter(lambda row: True)),
            (ValueError, "时区", lambda: name == datetime(2026, 5, 1)),
            (ValueError, "NaN", lambda: name == float("nan")),
            (ValueError, "64", lambda: name == 2**63),
            (TypeError, "&", lambda: (name == "a") and (name == "b")),
            (TypeError, "&", lambda: not (name == "a")),
            (TypeError, "&", lambda: 1 < col("total_bytes") < 5),
            (TypeError, "is_in", lambda: name.is_in("first")),
            (ValueError, "year", lambda: date_trunc("week", "created_at")),
            (TypeError, "聚合", lambda: self.s.datasets().agg(n=name)),
            (TypeError, "命名", lambda: self.s.datasets().select(name == "a")),
        ]
        for kind, message, make in mistakes:
            with self.assertRaisesRegex(kind, message):
                make()
        # A failing Python expression fails before any query exists.
        with self.assertRaises(ZeroDivisionError):
            self.s.datasets().filter(col("total_bytes") > 1 / 0)
        self.assertEqual(
            self.s.datasets().filter(name == "first").plan()["steps"],
            [{"filter": {"eq": [{"col": "name"}, {"lit": "first"}]}}],
        )
        self.assertTrue(issubclass(CheckError, Exception))

    def test_files(self):
        self.file.write_bytes(b"abc")
        files = self.s.files()
        (single,) = files.filter(col("dataset.name") == "first").collect()
        self.assertEqual(
            (single["path"], single["size"], single["entry_type"], single["dataset.id"]),
            (str(self.file), 3, "file", "first@v1"),
        )
        folder = self.root / "data"
        folder.mkdir()
        (folder / "a").write_bytes(b"abc")
        (folder / "b").write_bytes(b"xy")
        (folder / "link").symlink_to(folder / "a")
        self.s.register("multi", "v1", str(folder), str(self.root), sha256=True)
        key = "multi@v1"
        before = self.s.query_meta(key)[0].metadata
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
        multi = files.filter(col("dataset.name") == "multi")
        matching = multi.filter(
            to_timestamp("extra.date") >= date(2026, 10, 1),
            col("size").is_in([3, 4]),
            col("extra.n") > 9,
            ~col("sha256").is_null(),
        ).select("path", "rel_path", "sha256", "extra", id=col("dataset.id"))
        (hit,) = matching.check().collect()
        self.assertEqual(
            (hit["path"], hit["rel_path"], hit["id"]), (str(folder / "a"), "a", key)
        )
        self.assertEqual(hit["extra"]["nested"], {"b": 2})
        self.assertEqual(len(hit["sha256"]), 64)
        regular = files.filter(col("entry_type") == "file")
        self.assertEqual(
            regular.agg(n=count(), bytes=q.sum("size")).check().collect(),
            [{"n": 3, "bytes": 8}],
        )
        kinds = files.group_by("entry_type").agg(n=count()).check().collect()
        self.assertEqual(
            sorted(kinds, key=str),
            [{"entry_type": "file", "n": 3}, {"entry_type": "symlink", "n": 1}],
        )
        days = multi.group_by(day=date_trunc("day", "extra.date")).agg(files=count())
        self.assertEqual(
            sorted(days.check().collect(), key=str),
            [{"day": "2026-10-05", "files": 1}, {"day": None, "files": 2}],
        )
        with self.assertRaises(ValueError):
            self.s.set_file_extra(
                key,
                [{"path": "a", "extra": {"n": 0}}, {"path": "bad", "extra": {}}],
                merge=True,
            )
        self.assertEqual(matching.collect(), [hit])
        self.cli("set-file-extra", key, "--from", manifest)
        self.assertEqual(matching.collect(), [])
        (replaced,) = multi.filter(col("rel_path") == "a").select("extra").collect()
        self.assertNotIn("n", replaced["extra"])
        after = self.s.query_meta(key)[0].metadata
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
            self.assertFalse(self.s.datasets().filter(col("name") == "checked").collect())
            # No description is left behind for the refused registration.
            self.assertFalse(list((self.root / "descriptions").glob("checked@*")))
        self.s.register(
            "checked", "v1", str(self.file), str(self.root), extra=self.valid
        )
        key = "checked@v1"
        with self.assertRaisesRegex(ValueError, "level"):
            self.s.set_extra(key, {"level": "c"})
        self.assertEqual(self.s.query_meta(key)[0].metadata.extra, self.valid)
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
        self.assertEqual(len(self.s.files("global").collect()), 1)
        self.assertEqual(len(self.s.files("private").collect()), 1)
        with self.assertRaisesRegex(ValueError, "scope"):
            self.s.files("everything")

    def test_v9_backup(self):
        self.s.view_create("grouped", self.s.datasets().group_by("tag").agg(n=count()))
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
        for path, version in [(self.private, 12), (str(self.private) + ".bak-v9", 9)]:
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
        a.write_text("name: by-tag\nplan:\n  source: datasets\n  steps:\n  - group_by:\n      keys: {tag: {col: tag}}\n      agg: {n: count}\n")
        (views / "b.json").write_text(
            json.dumps({"name": "by-name", "plan": self.s.datasets().group_by("name").agg(n=count()).plan()})
        )
        (views / "ignored.txt").write_text("unrelated")
        create = ("view", "create", "--from", views)
        self.assertEqual(outcomes(*create), ["created", "created"])
        self.assertEqual(outcomes(*create), ["skipped", "skipped"])
        a.write_text("name: by-tag\nplan:\n  source: datasets\n  steps:\n  - group_by:\n      keys: {owner: {col: owner}}\n      agg: {n: count}\n")
        self.assertEqual(outcomes(*create, code=1), ["failed", "skipped"])
        self.assertEqual(outcomes(*create, "--overwrite"), ["created", "skipped"])
        self.assertEqual(self.s.view_list()[1]["keys"], ["owner"])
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
