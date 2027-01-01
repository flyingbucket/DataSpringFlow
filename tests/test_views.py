"""No view operation may require the registered data to remain online."""

import grp
import json
import os
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from pydsf import DSFService, col, count, date_range
from pydsf import query as q

CLI = Path(
    os.environ.get(
        "DSF_TEST_CLI", Path(__file__).resolve().parents[1] / "rust/target/debug/dsf"
    )
)


class RegistryCase(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.config = self.root / "dataspringflow/config.yaml"
        self.config.parent.mkdir()
        self.global_cfg = self.root / "global.yaml"
        self.private = self.root / "private.db"
        self.shared = self.root / "shared.db"
        self.env = dict(os.environ, XDG_CONFIG_HOME=tmp.name)
        self.config.write_text(
            json.dumps(
                {
                    "backend": {
                        "private_sqlite_cfg": {"db_path": str(self.private)},
                        "global_repos": [
                            {"type": "sqlite", "config_path": str(self.global_cfg)}
                        ],
                    }
                }
            )
        )
        self.admin(grp.getgrgid(os.getegid()).gr_name)
        with patch.dict(os.environ, self.env):
            self.s = DSFService()
        self.file = self.root / "payload"
        self.data = {
            "source": "lab",
            "site": "north",
            "query": {"schema": ["a", "a", "b"]},
            "start": "2026-02-28",
            "end": "2026-05-01",
        }
        self.register("first", self.data)

    def admin(self, group):
        self.global_cfg.write_text(
            json.dumps(
                {
                    "groups": {"admin": group, "auditor": None},
                    "backend": {
                        "private_sqlite_cfg": {"db_path": str(self.shared)},
                        "global_repos": [],
                    },
                }
            )
        )

    def register(self, name, extra):
        self.file.write_bytes(b"abc")
        self.s.register(name, "v1", str(self.file), str(self.root), extra=extra)
        self.file.unlink()

    def by_month(self, *conditions):
        """One row per dataset, schema and month it covers."""
        rows = self.s.datasets()
        if conditions:
            rows = rows.filter(*conditions)
        return (
            rows.with_columns(schema=col("extra.query.schema"))
            .explode("schema")
            .with_columns(month=date_range("extra.start", "extra.end", "month"))
            .explode("month")
        )

    def series(self, *conditions):
        return (
            self.by_month(*conditions)
            .group_by(site=col("extra.site"), schema=col("schema"), month=col("month"))
            .agg(n=count(), bytes=q.sum("total_bytes"))
        )

    def cli(self, *args, code=0):
        if not CLI.is_file():
            self.skipTest("build the CLI or set DSF_TEST_CLI")
        p = subprocess.run(
            [CLI, *args],
            env=self.env,
            text=True,
            capture_output=True,
            timeout=15,
            check=False,
        )
        self.assertEqual(p.returncode, code, p.stdout + p.stderr)
        self.stderr = p.stderr
        return p.stdout


class Views(RegistryCase):
    def test_dynamic_members_and_counts(self):
        self.register("ignored", {"source": "unrelated"})
        self.register("no_schema", {"source": "lab", "site": "north"})
        rule = (
            col("extra.source") == "lab",
            col("tag").starts_with("v"),
            ~col("extra.site").is_null(),
        )
        report = self.s.view_create("series", self.series(*rule), description="lab")
        self.assertEqual(report["missing"], {"site": 0, "schema": 1, "month": 1})
        self.assertEqual(report["dataset_count"], 2)
        self.register("second", dict(self.data, start="2026-04-01"))
        tree = self.s.view_show("series", depth=3, members=True)
        self.assertEqual(
            (tree["dataset_count"], tree["file_count"], tree["total_bytes"]), (3, 3, 9)
        )
        self.assertTrue(tree["never_verified"])
        self.assertEqual(tree["statuses"]["unverified"], 3)
        site = tree["groups"]["north"]
        self.assertEqual(site["dataset_count"], 3)
        self.assertEqual(set(site["groups"]), {"a", "b", "(未设置)"})
        months = site["groups"]["a"]["groups"]
        self.assertEqual(list(months), ["2026-02", "2026-03", "2026-04"])
        april = self.s.view_show("series", at="north/a/2026-04", members=True)
        self.assertEqual(months["2026-04"], april)
        self.assertEqual(april["members"], ["first@v1", "second@v1"])
        # The panel counts a dataset once per group. The query adds every row:
        # schema "a" is listed twice on each dataset.
        self.assertEqual((april["dataset_count"], april["total_bytes"]), (2, 6))
        result = {
            (r["schema"], r["month"]): (r["n"], r["bytes"])
            for r in self.s.view("series").check().collect()
        }
        self.assertEqual(result["a", "2026-04"], (4, 12))
        self.assertEqual(result[None, None], (1, 3))
        once = (
            self.by_month(*rule)
            .select("id", "schema", "month", "total_bytes")
            .unique()
            .check()
            .group_by("schema", "month")
            .agg(n=count(), bytes=q.sum("total_bytes"))
            .filter(col("month") == "2026-04", col("schema") == "a")
        )
        self.assertEqual(
            once.check().collect(),
            [{"schema": "a", "month": "2026-04", "n": 2, "bytes": 6}],
        )
        files = self.s.view_files("series", at="north/a/2026-04")
        self.assertEqual(files["total"], 2)
        self.assertEqual(
            [f["dataset_id"] for f in files["files"]], ["first@v1", "second@v1"]
        )
        (saved,) = self.s.view_list()
        self.assertEqual(saved["keys"], ["site", "schema", "month"])
        self.assertEqual(saved["description"], "lab")
        self.assertNotIn("check", str(saved["plan"]))
        with self.assertRaises(FileExistsError):
            self.s.view_create("series", self.s.datasets())
        with self.assertRaisesRegex(ValueError, "unknown column"):
            self.s.view_create(
                "series", self.s.datasets().filter(col("nope") == 1), overwrite=True
            )
        self.s.view_delete("series")
        self.assertEqual(self.s.view_list(), [])

    def test_cli_roundtrip(self):
        # The levels are deliberately not in alphabetical order.
        query = (
            self.s.datasets()
            .filter(col("extra.other").is_null())
            .group_by(status=col("status"), name=col("name"))
            .agg(n=count(), bytes=q.sum("total_bytes"))
        )
        first = self.root / "view.json"
        first.write_text(json.dumps({"name": "mine", "plan": query.plan()}))
        created = self.cli("view", "create", "--file", first)
        self.assertEqual(created.splitlines()[0], "mine: 1 datasets")
        expected = self.cli("view", "show", "mine", "--json")
        path = self.root / "view.yaml"
        path.write_text(self.cli("view", "export", "mine"))
        self.cli("view", "delete", "mine")
        self.cli("view", "create", "--file", path)
        self.assertEqual(self.cli("view", "show", "mine", "--json"), expected)
        (saved,) = self.s.view_list()
        self.assertEqual((saved["source"], saved["keys"]), ("private", ["status", "name"]))
        self.assertEqual(saved["plan"], query.plan())
        self.assertEqual(
            json.loads(
                self.cli(
                    "view", "show", "mine", "--json", "--at", "unverified/first", "--members"
                )
            )["members"],
            ["first@v1"],
        )
        rows = [{"status": "unverified", "name": "first", "n": 1, "bytes": 3}]
        self.assertEqual(query.collect(), rows)
        self.assertEqual(json.loads(self.cli("collect", "--view", "mine", "--json")), rows)
        plan = self.root / "plan.yaml"
        plan.write_text("source: files\nsteps:\n- select: {size: {col: size}, id: {col: dataset.id}}\n- check\n")
        self.assertEqual(self.cli("collect", plan), "size\tid\n3\tfirst@v1\n")
        self.assertEqual(
            json.loads(self.cli("view", "files", "mine", "--json"))[0]["path"], str(self.file)
        )
        plan.write_text("source: datasets\nsteps:\n- filter: {col: nope}\n")
        self.cli("collect", plan, code=1)
        self.assertIn('step 1 (filter): unknown column "nope"', self.stderr)

    def test_global_scope_and_shadowing(self):
        self.file.write_bytes(b"123456")
        for name in ("first", "shared"):
            self.cli(
                "register",
                "--global",
                "--name",
                name,
                "--tag",
                "v1",
                "--path",
                self.file,
                "--script-path",
                self.root,
            )
        self.file.unlink()
        owners = self.s.datasets().group_by("owner").agg(n=count())

        def make(scope, code=0):
            path = self.root / "owners.json"
            path.write_text(
                json.dumps({"name": "owners", "plan": dict(owners.plan(), scope=scope)})
            )
            self.cli("view", "create", "--file", path, "--global", code=code)

        make("all", code=1)
        make("private", code=1)
        self.admin("dsf-unassigned-group")
        make("global", code=1)
        self.admin(grp.getgrgid(os.getegid()).gr_name)
        make("global")
        self.s.view_create("owners", self.s.datasets().group_by("tag").agg(n=count()))
        self.assertEqual(
            [v["source"] for v in self.s.view_list()], ["private", "global"]
        )
        # The private registration of first hides the global one.
        self.assertEqual(self.s.view_show("owners")["total_bytes"], 9)
        total = q.sum("total_bytes")
        self.assertEqual(self.s.datasets().agg(b=total).check().collect(), [{"b": 9}])
        self.assertEqual(
            self.s.datasets("global").agg(b=total).check().collect(), [{"b": 12}]
        )
        self.assertEqual(
            sorted(
                (r["registry"], r["id"])
                for r in self.s.files()
                .select(registry=col("dataset.registry"), id=col("dataset.id"))
                .collect()
            ),
            [("global", "shared@v1"), ("private", "first@v1")],
        )
        self.admin("dsf-unassigned-group")
        self.cli("view", "delete", "owners", "--global", code=1)
        self.s.view_delete("owners")
        self.assertEqual(self.s.view_show("owners")["total_bytes"], 12)

    def test_v8_backup_preserves_registration(self):
        with sqlite3.connect(self.private) as db:
            db.execute("alter table files drop column digest_source")
            db.execute("alter table files drop column digest_origin")
            db.execute("drop table profile_rules")
            db.execute("drop table profiles")
            db.execute("drop table views")
            db.execute("pragma user_version=8")
            before = db.execute("select * from datasets").fetchall()
        db.close()
        self.cli("migrate")
        backup = Path(str(self.private) + ".bak-v8")
        self.assertTrue(backup.is_file())
        for dbpath, version in ((backup, 8), (self.private, 12)):
            with sqlite3.connect(dbpath) as conn:
                self.assertEqual(
                    conn.execute("pragma user_version").fetchone(), (version,)
                )
                self.assertEqual(
                    conn.execute("select * from datasets").fetchall(), before
                )
                self.assertEqual(
                    conn.execute("pragma integrity_check").fetchone(), ("ok",)
                )
            conn.close()
        stamp = backup.stat().st_mtime_ns
        self.cli("migrate")
        self.assertEqual(backup.stat().st_mtime_ns, stamp)

    @unittest.skipUnless(
        os.environ.get("DSF_VIEW_BENCH") == "1", "opt-in metadata timing"
    )
    def test_three_levels_on_15000_offline_registrations(self):
        import time

        db = sqlite3.connect(self.private)
        self.addCleanup(db.close)
        with db:
            db.execute("""
                WITH RECURSIVE seq(n) AS (
                    SELECT 2 UNION ALL SELECT n + 1 FROM seq WHERE n < 15000
                )
                INSERT INTO datasets(id, name, tag, hash, path, description_path,
                    script_path, owner, merkle_version, file_count, total_bytes, extra_json)
                SELECT 'job.'||n||'@v1', 'job.'||n, tag, hash, path, description_path,
                    script_path, owner, merkle_version, file_count, total_bytes, extra_json
                FROM datasets CROSS JOIN seq WHERE id='first@v1'
            """)
        self.s.view_create("monthly", self.series())
        start = time.perf_counter()
        tree = self.s.view_show("monthly", depth=3)
        elapsed = time.perf_counter() - start
        self.assertEqual(tree["dataset_count"], 15000)
        self.assertLess(elapsed, 1.0)
        start = time.perf_counter()
        rows = self.s.view("monthly").collect()
        self.assertEqual(sum(r["n"] for r in rows), 15000 * 9)
        self.assertLess(time.perf_counter() - start, 1.0)
