"""Test dsf venv-install against an actual wheel using only disposable virtual environments."""

import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import venv
from pathlib import Path


def check(root, wheel):
    cli = Path(shutil.which("dsf")).resolve()
    version = subprocess.check_output([cli, "--version"], text=True).split()[1]
    store = root / "data/dataspringflow/py"
    store.mkdir(parents=True)
    shutil.copy(wheel, store)
    outdated = store / "dataspringflow-0.0.0-py3-none-any.whl"
    outdated.touch()
    project = root / "sample project"
    work = project / "src"
    work.mkdir(parents=True)
    manifest = project / "pyproject.toml"
    original = '[project]\nname="example"\nversion="0.1.0"\nrequires-python=">=3.9"\ndependencies=[]\n'
    manifest.write_text(original)
    env = dict(
        os.environ,
        XDG_DATA_HOME=str(root / "data"),
        XDG_CONFIG_HOME=str(root / "config"),
        UV_CACHE_DIR=str(root / "cache"),
        UV_OFFLINE="1",
    )
    env.pop("VIRTUAL_ENV", None)

    def install(*args, cwd=work, error=None):
        result = subprocess.run(
            [cli, "venv-install", *args],
            cwd=cwd,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        if error:
            assert result.returncode and error in result.stderr, result
        else:
            assert result.returncode == 0 and "Verified pydsf" in result.stdout, result

    install(error="Activate")
    install("--pip", "--uv", error="cannot be used with")
    env["VIRTUAL_ENV"] = str(root)
    install(error="not a Python virtual environment")

    pip_env = root / "pip env"
    venv.create(pip_env, with_pip=True, symlinks=True)
    env["VIRTUAL_ENV"] = str(pip_env)
    install("--wheel", outdated, error="Expected a dataspringflow-")
    install("--uv", cwd=root, error="pyproject.toml")
    install()
    install("--pip", "--wheel", wheel)
    assert manifest.read_text() == original and not (project / "uv.lock").exists()

    uv_env = root / "uv env"
    venv.create(uv_env, with_pip=False, symlinks=True)
    env["VIRTUAL_ENV"] = str(uv_env)
    env["UV_PROJECT_ENVIRONMENT"] = str(root / "wrong")
    install("--uv")
    install("--uv")
    data = tomllib.loads(manifest.read_text())
    assert data["project"]["dependencies"] == ["dataspringflow"]
    source = data["tool"]["uv"]["sources"]["dataspringflow"]["path"]
    assert (project / source).samefile(store / wheel.name)
    lock = tomllib.loads((project / "uv.lock").read_text())
    assert any(
        pkg["name"] == "dataspringflow" and pkg["version"] == version
        for pkg in lock["package"]
    )
    assert not (project / ".venv").exists() and not (root / "wrong").exists()
    assert not (store.parent / "dsf.db").exists()
    for target in [pip_env, uv_env]:
        subprocess.run(
            [
                target / "bin/python",
                "-I",
                "-c",
                "import pathlib, sys, pydsf; assert pathlib.Path(pydsf.__file__).is_relative_to(sys.prefix)",
            ],
            check=True,
        )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory), Path(sys.argv[1]).resolve(strict=True))
    print("Verified pip, uv add, lockfile, target selection and failure handling")
