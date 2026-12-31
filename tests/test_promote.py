"""Two disposable registries. No real group, system config or NAS is modified."""

import grp
import json
import os
import sqlite3
import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from pydsf import BusyStatus, DSFService, DatasetStatus

CLI = Path(
    os.environ.get(
        "DSF_TEST_CLI", Path(__file__).resolve().parents[1] / "rust/target/debug/dsf"
    )
)


class PromoteTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.data = self.root / "data"
        self.data.mkdir()
        self.file = self.data / "a"
        self.file.write_bytes(b"abc")
        self.script = self.root / "make.py"
        self.script.write_text("# prepare\n")
        self.private = self.root / "private/registry.db"
        self.shared = self.root / "shared/registry.db"
        self.config = self.root / "global.yaml"
        self.group = grp.getgrgid(os.getegid()).gr_name
        self.set_group(self.group)
        user = self.root / "dataspringflow/config.yaml"
        user.parent.mkdir()
        user.write_text(
            json.dumps(
                {
                    "backend": {
                        "private_sqlite_cfg": {"db_path": str(self.private)},
                        "global_repos": [
                            {"type": "sqlite", "config_path": str(self.config)}
                        ],
                    }
                }
            )
        )
        with patch.dict(os.environ, XDG_CONFIG_HOME=str(self.root)):
            self.svc = DSFService()

    def set_group(self, name):
        self.config.write_text(
            json.dumps(
                {
                    "groups": {"admin": name, "auditor": None},
                    "backend": {
                        "private_sqlite_cfg": {"db_path": str(self.shared)},
                        "global_repos": [],
                    },
                }
            )
        )

    def register(self, name, deps=(), **kw):
        self.svc.register(
            name,
            "v1",
            str(self.data),
            str(self.script),
            dependencies=list(deps),
            deps_check="none",
            sha256=True,
            extra={"batch": 42},
            script_commit="abcdef",
            **kw,
        )

    def sql(self, path, statement, args=()):
        conn = sqlite3.connect(path)
        try:
            with conn:
                return conn.execute(statement, args).fetchall()
        finally:
            conn.close()

    def ids(self, db):
        return [r[0] for r in self.sql(db, "SELECT id FROM datasets ORDER BY id")]

    def cli(self, *args, ok=True):
        result = subprocess.run(
            [CLI, *args],
            capture_output=True,
            text=True,
            env=dict(os.environ, XDG_CONFIG_HOME=str(self.root)),
        )
        self.assertEqual(result.returncode == 0, ok, result.stderr[:500])
        return result

    @unittest.skipUnless(CLI.is_file(), "build dsf or set DSF_TEST_CLI")
    def test_target_profile_checked_before_copy(self):
        schema = self.root / "profile.json"
        schema.write_text('{"dataset":{"required":["batch"]}}')
        add = ("profile", "add", "sample/1", "--schema", schema)
        self.cli(*add)
        self.register("data")
        self.svc.set_extra("data@v1", {"meta_schema": "sample/1"})
        for preview in [True, False]:
            result = self.svc.promote(["data@v1"], dry_run=preview)[0]
            self.assertEqual(result["outcome"], "rejected")
            self.assertIn("unknown profile", result["reason"])
            self.assertEqual(self.ids(self.private), ["data@v1"])
            self.assertEqual(self.ids(self.shared), [])
            self.assertFalse((self.shared.parent / "descriptions/data@v1.md").exists())
        self.cli(*add, "--global")
        self.assertEqual(self.svc.promote(["data@v1"])[0]["outcome"], "moved")

    def test_preserves_snapshot_and_never_opens_payload(self):
        self.register("source", owner_nickname="test")
        self.svc.set_file_extra("source@v1", [{"path": "a", "extra": {"rows": 3}}])
        self.svc.verify_self("source@v1")
        src = Path(self.svc.query_meta("source@v1")[0].metadata.description_path)
        src.write_bytes(b"# example\r\n")
        metadata = self.sql(self.private, "SELECT * FROM datasets")[0]
        expected = self.sql(self.private, "SELECT * FROM files")
        self.file.chmod(0)
        self.script.chmod(0)
        state = (self.private.read_bytes(), self.shared.read_bytes())
        preview = self.svc.promote(["source@v1"], dry_run=True)
        self.assertEqual(preview[0]["outcome"], "moved")
        self.assertFalse((self.shared.parent / "descriptions").exists())
        self.assertEqual(state, (self.private.read_bytes(), self.shared.read_bytes()))
        self.assertEqual(self.svc.promote(["source@v1"]), preview)
        self.assertEqual(self.ids(self.private), [])
        self.assertEqual(self.sql(self.shared, "SELECT * FROM files"), expected)
        copied = self.sql(self.shared, "SELECT * FROM datasets")[0]
        self.assertEqual(copied[:5] + copied[6:], metadata[:5] + metadata[6:])
        self.assertEqual(
            Path(copied[5]), self.shared.parent / "descriptions/source@v1.md"
        )
        self.assertEqual(Path(copied[5]).read_bytes(), src.read_bytes())
        self.file.chmod(0o600)
        self.assertEqual(
            self.svc.verify_self("source@v1").status, DatasetStatus.Healthy
        )
        self.assertEqual(
            self.svc.promote(["source@v1"])[0]["outcome"], "already_global"
        )

    def test_dependency_order_partial_failure_and_retry(self):
        self.register("a")
        self.register("b", ["a@v1"])
        self.register("c")
        self.assertIn("a@v1", self.svc.promote(["b@v1"])[0]["reason"])
        self.svc.mark_status("a@v1", BusyStatus.Reading)
        results = self.svc.promote(["b@v1", "a@v1", "c@v1"])
        self.assertEqual(
            {r["id"]: r["outcome"] for r in results},
            {"a@v1": "rejected", "b@v1": "rejected", "c@v1": "moved"},
        )
        self.assertEqual(self.ids(self.shared), ["c@v1"])
        self.svc.unlock("a@v1")
        ids = ["b@v1", "a@v1", "a@v1"]
        preview = self.svc.promote(ids, dry_run=True)
        self.assertEqual([r["id"] for r in preview], ["a@v1", "b@v1"])
        self.assertEqual(self.svc.promote(ids), preview)
        self.assertEqual(
            self.sql(self.shared, "SELECT * FROM dataset_deps"), [("b@v1", "a@v1")]
        )
        self.assertEqual(self.svc.verify_deep("b@v1").status, DatasetStatus.Healthy)

    def test_retries_after_either_commit_fails(self):
        self.register("a")
        self.register("b", ["a@v1"])
        self.sql(
            self.shared,
            "CREATE TRIGGER fail BEFORE INSERT ON files BEGIN SELECT RAISE(ABORT,'blocked'); END",
        )
        self.assertEqual(self.svc.promote(["a@v1"])[0]["outcome"], "rejected")
        self.assertEqual(self.ids(self.shared), [])
        self.sql(self.shared, "DROP TRIGGER fail")
        self.sql(
            self.private,
            "CREATE TRIGGER fail BEFORE DELETE ON datasets BEGIN SELECT RAISE(ABORT,'blocked'); END",
        )
        self.assertEqual(self.svc.promote(["a@v1"])[0]["outcome"], "rejected")
        self.assertEqual(self.ids(self.shared), ["a@v1"])
        self.assertEqual(self.ids(self.private), ["a@v1", "b@v1"])
        self.sql(self.private, "DROP TRIGGER fail")
        self.file.unlink()
        self.assertEqual(self.svc.promote(["a@v1"])[0]["outcome"], "already_global")
        self.assertEqual(self.ids(self.private), ["b@v1"])
        self.file.write_bytes(b"abc")
        self.assertEqual(self.svc.verify_deep("b@v1").status, DatasetStatus.Healthy)

    def test_keep_changed_content_and_conflict(self):
        self.register("a")
        self.file.write_bytes(b"changed")
        self.assertIn("quick", self.svc.promote(["a@v1"])[0]["reason"])
        with self.assertWarnsRegex(UserWarning, "遮蔽"):
            self.svc.promote(["a@v1"], keep=True, check="none")
        self.assertEqual(len(self.svc.query_meta("a@v1")), 2)
        self.svc.update_merkle("a@v1")
        self.assertIn("hash", self.svc.promote(["a@v1"])[0]["reason"])
        self.assertEqual(len(self.svc.query_meta("a@v1")), 2)
        with self.assertRaises(ValueError):
            self.svc.promote(["a@v1"], check="full")

    def test_permission_and_description_conflict(self):
        self.register("a")
        self.set_group("dsf-nonmember-test-group")
        with self.assertRaises(PermissionError):
            self.svc.promote(None)
        target = self.shared.parent / "descriptions/a@v1.md"
        self.assertFalse(target.parent.exists())
        self.set_group(self.group)
        target.parent.mkdir()
        target.write_text("do not replace")
        for preview in (True, False):
            self.assertIn(
                "description conflict",
                self.svc.promote(None, dry_run=preview)[0]["reason"],
            )
        self.assertEqual(target.read_text(), "do not replace")
        self.assertEqual(self.ids(self.shared), [])

    @unittest.skipUnless(CLI.is_file(), "build dsf or set DSF_TEST_CLI")
    def test_cli_manifest_and_json(self):
        self.register("a")
        self.register("b", ["a@v1"])
        self.cli("promote", ok=False)
        self.cli("promote", "--all", "a@v1", ok=False)
        self.cli("promote", "a@v1", "--check", "full", ok=False)
        before = self.cli("export", "a@v1", "--format", "jsonl").stdout.splitlines()
        dry = self.cli("promote", "--all", "--dry-run", "--json")
        self.assertEqual(self.ids(self.shared), [])
        self.assertFalse((self.shared.parent / "descriptions").exists())
        real = self.cli("promote", "b@v1", "a@v1", "--json")
        self.assertEqual(json.loads(real.stdout), json.loads(dry.stdout))
        self.assertEqual(self.ids(self.private), [])
        after = self.cli(
            "export", "a@v1", "--global", "--format", "jsonl"
        ).stdout.splitlines()
        self.assertEqual(before[1:], after[1:])
        self.register("c")
        partial = self.cli(
            "promote", "c@v1", "missing@v1", "--keep", "--json", ok=False
        )
        self.assertIn("遮蔽", partial.stderr)
        self.assertEqual(
            [r["outcome"] for r in json.loads(partial.stdout)], ["moved", "rejected"]
        )

    @unittest.skipUnless(
        os.environ.get("DSF_PROMOTE_BENCH") == "1", "10k registry benchmark"
    )
    def test_promote_10000_registrations(self):
        for i in range(19):
            (self.data / f"{i}.bin").write_bytes(b"data")
        self.register("seed")
        with sqlite3.connect(self.private) as db:
            db.execute("CREATE TEMP TABLE seed AS SELECT * FROM datasets")
            db.execute("CREATE TEMP TABLE manifest AS SELECT * FROM files")
            db.execute("DELETE FROM files")
            db.execute("DELETE FROM datasets")
            for i in range(10000):
                db.execute("UPDATE seed SET id=?, name=?", (f"d{i}@v1", f"d{i}"))
                db.execute("INSERT INTO datasets SELECT * FROM seed")
                db.execute("UPDATE manifest SET dataset_id=?", (f"d{i}@v1",))
                db.execute("INSERT INTO files SELECT * FROM manifest")
        db.close()
        for path in self.data.iterdir():
            path.chmod(0)
        start = time.monotonic()
        result = self.cli("promote", "--all", "--json")
        print(
            f"10k registrations, 200k file rows, quick: {time.monotonic() - start:.2f}s"
        )
        self.assertEqual(len(json.loads(result.stdout)), 10000)
        self.assertEqual(self.ids(self.private), [])
        self.assertEqual(
            self.sql(self.shared, "SELECT count(*) FROM files"), [(200000,)]
        )
