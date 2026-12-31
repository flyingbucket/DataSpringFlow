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

from pydsf import DSFService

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
        self.keys = [
            "extra.dataset",
            "extra.query.schema",
            "months(extra.start, extra.end)",
        ]
        self.data = {
            "vendor": "databento",
            "dataset": "XNYS",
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
        self.register("ignored", {"vendor": "unrelated"})
        self.register("no_schema", {"vendor": "databento", "dataset": "XNYS"})
        rule = ["extra.vendor = databento", "tag ^= v", "extra.dataset exists"]
        report = self.s.view_create("series", self.keys, where=rule)
        self.assertEqual(report["missing"]["extra.query.schema"], 1)
        self.assertEqual(report["dataset_count"], 2)
        self.assertEqual(
            self.s.view_show("series", depth=3), self.s.group(self.keys, where=rule)
        )
        self.register("second", dict(self.data, start="2026-04-01"))
        tree = self.s.view_show("series", depth=3, members=True)
        self.assertEqual(
            (tree["dataset_count"], tree["file_count"], tree["total_bytes"]), (3, 3, 9)
        )
        self.assertTrue(tree["never_verified"])
        self.assertEqual(tree["statuses"]["unverified"], 3)
        market = tree["groups"]["XNYS"]
        self.assertEqual(market["dataset_count"], 3)
        self.assertEqual(set(market["groups"]), {"a", "b", "(未设置)"})
        months = market["groups"]["a"]["groups"]
        self.assertEqual(list(months), ["2026-02", "2026-03", "2026-04"])
        self.assertEqual(
            months["2026-04"],
            self.s.view_show("series", at="XNYS/a/2026-04", members=True),
        )
        self.assertEqual(months["2026-04"]["members"], ["first@v1", "second@v1"])
        with self.assertRaises(FileExistsError):
            self.s.view_create("series", ["tag"])
        with self.assertRaisesRegex(ValueError, "column"):
            self.s.view_create("series", ["unknown(tag)"], overwrite=True)
        self.s.view_delete("series")
        self.assertEqual(self.s.view_list(), [])

    def test_cli_roundtrip(self):
        flags = [
            "--group-by",
            "segment(name, 1)",
            "--group-by",
            "status",
            "--where",
            "extra.other missing",
        ]
        expected = self.cli("list", *flags, "--json")
        self.assertEqual(self.s.view_list(), [])
        self.cli("view", "create", "mine", *flags)
        path = self.root / "view.yaml"
        path.write_text(self.cli("view", "export", "mine"))
        self.cli("view", "delete", "mine")
        self.cli("view", "create", "--file", path)
        self.assertEqual(self.cli("view", "show", "mine", "--json"), expected)
        self.assertEqual(self.s.view_list()[0]["source"], "private")
        self.assertEqual(
            json.loads(
                self.cli(
                    "view",
                    "show",
                    "mine",
                    "--json",
                    "--at",
                    "first/unverified",
                    "--members",
                )
            )["members"],
            ["first@v1"],
        )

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
        make = ("view", "create", "owners", "--group-by", "owner", "--global")
        self.cli(*make, "--scope", "all", code=1)
        self.cli(*make, "--scope", "private", code=1)
        self.admin("dsf-unassigned-group")
        self.cli(*make, "--scope", "global", code=1)
        self.admin(grp.getgrgid(os.getegid()).gr_name)
        self.cli(*make, "--scope", "global")
        self.s.view_create("owners", ["tag"])
        self.assertEqual(
            [v["source"] for v in self.s.view_list()], ["private", "global"]
        )
        self.assertEqual(self.s.view_show("owners")["total_bytes"], 9)
        self.assertEqual(self.s.group(["tag"], scope="global")["total_bytes"], 12)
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
        for dbpath, version in ((backup, 8), (self.private, 11)):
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
        self.s.view_create("monthly", self.keys)
        start = time.perf_counter()
        tree = self.s.view_show("monthly", depth=3)
        elapsed = time.perf_counter() - start
        self.assertEqual(tree["dataset_count"], 15000)
        self.assertLess(elapsed, 1.0)
