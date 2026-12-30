"""Never register test fixtures in the account's active DSF registry."""
import json
import os
import tempfile
from pathlib import Path
from unittest.mock import patch

from pydsf import DSFService


def isolated_service(cleanup):
    tmp = tempfile.TemporaryDirectory()
    cleanup(tmp.cleanup)
    root = Path(tmp.name)
    config = root / "dataspringflow" / "config.yaml"
    config.parent.mkdir()
    config.write_text(json.dumps({"backend": {
        "private_sqlite_cfg": {"db_path": str(root / "registry.db")},
        "global_repos": [],
    }}))
    with patch.dict(os.environ, XDG_CONFIG_HOME=str(root)):
        return DSFService()
