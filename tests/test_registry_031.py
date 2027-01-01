"""Small regression cases using only disposable registry files."""

import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from pydsf import BusyStatus, DSFService

CLI = Path(
    os.environ.get(
        "DSF_TEST_CLI", Path(__file__).resolve().parents[1] / "rust/target/debug/dsf"
    )
)


class RegistryTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.data = self.root / "data"
        self.data.mkdir()
        self.a = self.data / "a"
        self.a.write_bytes(b"abc")
        self.db = self.root / "registry.db"
        cfg = self.root / "dataspringflow/config.yaml"
        cfg.parent.mkdir()
        cfg.write_text(
            json.dumps(
                {
                    "backend": {
                        "private_sqlite_cfg": {"db_path": str(self.db)},
                        "global_repos": [],
                    }
                }
            )
        )
        self.env = dict(os.environ, XDG_CONFIG_HOME=str(self.root))
        with patch.dict(os.environ, self.env):
            self.svc = DSFService()
        self.args = ("raw", "v1", str(self.data), str(self.root))

    def cli(self, *args, code=0, cwd=None):
        if not CLI.is_file():
            self.skipTest("build dsf or set DSF_TEST_CLI")
        p = subprocess.run(
            [CLI, *args],
            env=self.env,
            cwd=cwd or self.root,
            text=True,
            capture_output=True,
            timeout=20,
        )
        self.assertEqual(p.returncode, code, p.stdout + p.stderr)
        return p.stdout

    def test_interrupted_registration(self):
        (self.data / "b").write_bytes(b"x")
        child = """
import os
from pydsf import DSFService
def stop(event):
    if event['completed_files'] == 1:
        os._exit(73)
DSFService().register('raw', 'v1', 'data', '.', jobs=1, sha256=True, progress=stop)
"""
        p = subprocess.run(
            [sys.executable, "-c", child], env=self.env, cwd=self.root, timeout=20
        )
        self.assertEqual(p.returncode, 73)
        self.assertFalse((self.root / "descriptions/raw@v1").with_suffix(".md").exists())
        conn = sqlite3.connect(self.db)
        self.addCleanup(conn.close)
        # What it showed while hashing stays, and the next attempt takes it over.
        self.assertEqual(
            conn.execute("select hash, busy_status from datasets").fetchall(),
            [("", "registering")],
        )
        self.assertEqual(
            conn.execute("select size from hash_checkpoints").fetchall(), [(3,)]
        )
        events = []
        self.svc.register(*self.args, jobs=1, sha256=True, progress=events.append)
        self.assertEqual(events[-1]["bytes_read"], 1)
        self.assertTrue(all(r.sha256 for r in self.svc.list_files("raw@v1")))
        self.assertEqual(
            conn.execute("select count(*) from hash_checkpoints").fetchone(), (0,)
        )
        self.svc.verify_self("raw@v1", progress=events.append)
        self.assertEqual(events[-1]["bytes_read"], 4)

    def test_annotations_survive_verification_and_refresh(self):
        self.svc.register(*self.args)
        for n, operation in enumerate((self.svc.verify_self, self.svc.update_merkle)):
            writes = []

            def annotate(event):
                if not writes and event["bytes_read"]:
                    self.svc.set_extra("raw@v1", {"step": n})
                    self.svc.set_file_extra(
                        "raw@v1", [{"path": "a", "extra": {"step": n}}]
                    )
                    writes.append(True)

            operation("raw@v1", progress=annotate)
            m = self.svc.query_meta("raw@v1")[0].metadata
            self.assertEqual(m.last_verify_status, "healthy")
            self.assertEqual(m.extra["step"], n)
            self.assertEqual(self.svc.list_files("raw@v1")[0].extra["step"], n)

    def test_exit_codes_and_recorded_default(self):
        self.cli(
            "register",
            "--name",
            "raw",
            "--tag",
            "v1",
            "--path",
            "data",
            "--script-path",
            ".",
        )
        args = (
            "register",
            "--name",
            "derived",
            "--tag",
            "v1",
            "--path",
            "copy",
            "--script-path",
            ".",
            "--deps",
            "raw@v1",
        )
        (self.root / "copy").write_bytes(b"derived")
        self.cli(*args, code=1)
        self.cli("verify", "raw@v1", cwd=self.data)
        self.cli(*args)
        self.a.write_bytes(b"xyz")
        m = json.loads(self.cli("query", "raw@v1", "--json"))[0]
        self.assertEqual(m["path"], str(self.data))
        self.assertEqual(m["last_verify_status"], "healthy")
        self.assertEqual(
            json.loads(self.cli("verify", "raw@v1", "--json", code=2))["status"],
            "broken",
        )
        self.cli("verify", "derived@v1", "--level", "deep", "--json", code=3)
        self.svc.mark_status("raw@v1", BusyStatus.Modifying)
        self.cli("verify", "raw@v1", "--json", code=4)

    def test_relocate_and_templates(self):
        self.svc.register(*self.args)
        self.svc.set_file_extra("raw@v1", [{"path": "a", "extra": {"n": 5}}])
        dest = self.data.rename(self.root / "moved")
        args = ("relocate", "raw@v1", "--path", dest)
        (dest / "a").chmod(0)
        self.cli(*args)
        (dest / "a").chmod(0o600)
        (dest / "a").write_bytes(b"bad!")
        self.cli(*args, code=1)
        (dest / "a").write_bytes(b"abc")
        os.utime(dest / "a", (50, 50))
        self.cli(*args, code=1)
        self.cli(*args, "--check", "full")
        row = self.svc.list_files("raw@v1")[0]
        self.assertEqual(row.extra, {"n": 5})
        self.assertEqual(row.mtime_ns, 50_000_000_000)
        self.cli("verify", "raw@v1")
        template = (self.root / "descriptions/raw@v1").with_suffix(".md")
        self.assertTrue(template.exists())
        self.cli("delete", "raw@v1", "--yes")
        self.assertFalse(template.exists())
        dest.rename(self.data)
        self.svc.register(*self.args)
        template.write_text("user notes")
        self.cli("delete", "raw@v1", "--yes")
        self.assertEqual(template.read_text(), "user notes")

    def test_batch_list_and_symlink_exports(self):
        (self.data / "alias").symlink_to(self.a)
        (self.data / "empty").mkdir()
        (self.data / "dirlink").symlink_to("empty")
        manifest = self.root / "manifest.jsonl"
        manifest.write_text(
            "\n".join(
                json.dumps(
                    dict(
                        name=f"part{i}",
                        tag="v1",
                        path="missing" if i == 1 else "data",
                        script_path=".",
                    )
                )
                for i in range(4)
            )
        )
        for expected in ("registered", "skipped"):
            lines = self.cli(
                "register", "--from", manifest, "--jobs", "2", code=1
            ).splitlines()
            self.assertEqual(
                [json.loads(s)["outcome"] for s in lines],
                [expected, "failed", expected, expected],
            )
        items = json.loads(self.cli("list", "--prefix", "part", "--json"))
        self.assertEqual(len(items), 3)
        self.assertEqual((items[0]["file_count"], items[0]["total_bytes"]), (2, 6))
        rows = self.cli("export", "part0@v1", "--format", "jsonl").splitlines()[1:]
        self.assertEqual([json.loads(row)["type"] for row in rows], ["file", "symlink"])
