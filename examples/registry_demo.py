"""Run with python -i registry_demo.py. Requires DataSpringFlow 0.3.0."""

import json
import os
import tempfile
from pathlib import Path
from unittest.mock import patch

from pydsf import BackendAddr, BusyStatus, DSFService, DatasetStatus

__all__ = ["BackendAddr", "BusyStatus", "DSFService", "DatasetStatus", "Demo"]


class Demo:
    """Own the temporary registry and files for one documentation example."""

    def __init__(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="dsf-example-")
        self.root = Path(self._tmp.name)
        self.db = self.root / "registry.db"
        self.raw = self.root / "raw"
        self.clean = self.root / "clean"
        self.script = self.root / "prepare.py"
        self.script.write_text("# copy day.csv to train.csv\n", encoding="utf-8")

        # JSON is valid YAML. Do not connect to a workstation's global registry.
        config = self.root / "config" / "dataspringflow" / "config.yaml"
        config.parent.mkdir(parents=True)
        config.write_text(
            json.dumps(
                {
                    "backend": {
                        "private_sqlite_cfg": {"db_path": str(self.db)},
                        "global_repos": [],
                    }
                }
            ),
            encoding="utf-8",
        )
        self.config_home = str(config.parent.parent)
        with patch.dict(os.environ, XDG_CONFIG_HOME=self.config_home):
            self.svc = DSFService()

        for folder, name in [(self.raw, "day.csv"), (self.clean, "train.csv")]:
            folder.mkdir()
            path = folder / name
            path.write_bytes(b"id,qty\n1,2\n")
            # Use a fixed, old timestamp so Quick can reuse the hash immediately.
            os.utime(path, (1704067200, 1704067200))

        self.svc.register(
            "raw",
            "v1",
            str(self.raw),
            str(self.script),
            extra={"source": "lab", "batch": 7},
        )
        self.svc.register(
            "clean",
            "v1",
            str(self.clean),
            str(self.script),
            dependencies=["raw@v1"],
            deps_check="none",
        )

    def close(self):
        self._tmp.cleanup()


if __name__ == "__main__":
    demo = Demo()
    svc, raw, clean = demo.svc, demo.raw, demo.clean
    print(sorted(row.metadata.id() for row in svc.list_all_metadata()))
    print(svc.query_meta("raw@v1")[0].metadata.total_bytes)
    print(svc.compare("raw@v1", "clean@v1")["shared"][0]["b"])
