"""Exercise signed updates on loopback only. Requires rsign, openssl and cached Cargo dependencies."""

import fcntl
import hashlib
import json
import os
import shutil
import sqlite3
import ssl
import subprocess
import tarfile
import tempfile
import threading
import tomllib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ASSET = "dsf_installer_manylinux_2_28_x86_64.sh"


def build(root, env, current, target):
    src = root / "rust"
    shutil.copytree(
        ROOT / "rust", src, ignore=shutil.ignore_patterns("target*", ".git")
    )
    for label, version in [("old", current), ("new", target)]:
        manifest = src / "Cargo.toml"
        manifest.write_text(
            manifest.read_text().replace(
                f'version = "{current}"', f'version = "{version}"', 1
            )
        )
        subprocess.run(
            ["cargo", "build", "--offline", "--bin", "dsf", "--quiet"],
            cwd=src,
            env=dict(env, CARGO_TARGET_DIR=str(src / "target")),
            check=True,
        )
        subprocess.run(
            ["strip", "-o", root / label, src / "target/debug/dsf"], check=True
        )


def exercise(root, current, target):
    home = root / "home"
    cli = home / ".local/bin/dsf"
    cli.parent.mkdir(parents=True)
    shutil.copy(root / "old", cli)
    registry = home / ".local/share/dataspringflow"
    (registry / "py").mkdir(parents=True)
    db = registry / "dsf.db"
    config = home / ".config/dataspringflow/config.yaml"
    config.parent.mkdir(parents=True)
    assets = root / "release"
    assets.mkdir()
    pkg = assets / ASSET
    sums = assets / "SHA256SUMS"
    tmp = root / "tmp"
    tmp.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.lower().endswith("_proxy")}
    env.update(
        HOME=str(home),
        XDG_CONFIG_HOME=str(home / ".config"),
        XDG_DATA_HOME=str(home / ".local/share"),
        TMPDIR=str(tmp),
        SSL_CERT_FILE=str(root / "cert"),
    )
    requests = []
    latest = current
    truncate = False

    class Mirror(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            requests.append(self.path)
            if self.path == "/mirror/latest":
                self.send_response(302)
                self.send_header("Location", f"/mirror/tag/v{latest}")
                self.end_headers()
                return
            if self.path == f"/mirror/tag/v{latest}":
                data = (
                    b'<relative-time datetime="2026-12-31T00:00:00Z"></relative-time>'
                )
            elif self.path.startswith(f"/mirror/download/v{target}/"):
                data = (assets / Path(self.path).name).read_bytes()
            else:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(
                data[:100] if truncate and self.path.endswith(".sh") else data
            )

    subprocess.run(
        [
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-keyout",
            root / "server.key",
            "-out",
            root / "cert",
        ],
        check=True,
        stderr=subprocess.DEVNULL,
    )
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(root / "cert", root / "server.key")
    server = ThreadingHTTPServer(("127.0.0.1", 0), Mirror)
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config.write_text(
        json.dumps(
            {
                "backend": {
                    "private_sqlite_cfg": {"db_path": str(db)},
                    "global_repos": [],
                },
                "update": {
                    "base_url": f"https://127.0.0.1:{server.server_port}/mirror"
                },
            }
        )
    )

    def call(*args, code=0):
        p = subprocess.run(
            [cli, *args],
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        assert p.returncode == code, (args, p.returncode, p.stdout, p.stderr)
        assert not list(tmp.iterdir()), list(tmp.iterdir())
        return p.stdout + p.stderr

    def sign():
        sums.write_text(
            hashlib.sha256(pkg.read_bytes()).hexdigest() + "  " + ASSET + "\n"
        )
        (assets / "SHA256SUMS.minisig").unlink(missing_ok=True)
        subprocess.run(
            [
                "rsign",
                "sign",
                "-s",
                root / "key",
                "-P",
                (root / "pub").read_text().splitlines()[1],
                "-t",
                "dsf v" + target,
                sums,
            ],
            check=True,
        )

    def check_version(version):
        assert call("--version").strip() == "dsf " + version

    try:
        check_version(current)
        assert "up to date" in call("self-update")
        latest = target
        assert "2026-12-31" in call("self-update", "--check", code=10)
        assert len(requests) == 4
        assert "Downgrade" in call("self-update", "--version", "0.0.1", code=1)
        with (cli.parent / ".dsf-update.lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            assert "another self-update" in call("self-update", "--check", code=1)
        call("migrate")
        payload = home / "payload"
        payload.write_text("sample")
        call(
            "register",
            "--name",
            "active",
            "--tag",
            "v1",
            "--path",
            payload,
            "--script-path",
            home,
        )
        conn = sqlite3.connect(db)
        with conn:
            conn.execute("DROP TABLE profile_rules")
            conn.execute("DROP TABLE profiles")
            conn.execute("DROP TABLE views")
            conn.execute("PRAGMA user_version=8")
            conn.execute(
                "INSERT INTO hash_checkpoints VALUES('interrupted',x'00',x'00',0,0,0,zeroblob(32),NULL)"
            )
        assert "checkpoints" in call(
            "self-update", "--version", target, "--yes", code=1
        )
        with conn:
            conn.execute("DELETE FROM hash_checkpoints")
            conn.execute(
                "UPDATE datasets SET busy_status='modifying',busy_owner='alice',busy_since=1"
            )
        busy = call("self-update", "--version", target, "--yes", code=1)
        assert "active@v1" in busy and "alice" in busy
        with conn:
            conn.execute(
                "UPDATE datasets SET busy_status=NULL,busy_owner=NULL,busy_since=NULL"
            )
        offline = ["self-update", "--from", pkg, "--sums", sums, "--yes"]
        pkg.write_text('mv "$HOME/.local/bin/dsf" "$HOME/bad"\nexit 2\n')
        sign()
        assert "restored" in call(*offline, code=1)
        check_version(current)
        assert len(requests) == 4
        pkg.write_text("exit 0\n")
        sign()
        assert "restored" in call(*offline, code=1)
        pkg.write_bytes(pkg.read_bytes() + b"#")
        assert "SHA-256 mismatch" in call(*offline, code=1)
        sums.write_text(
            hashlib.sha256(pkg.read_bytes()).hexdigest() + "  " + ASSET + "\n"
        )
        assert "signature" in call(*offline, code=1)
        check_version(current)
        assert len(requests) == 4
        # Use the production self-extracting script, with a tiny wheel fixture.
        wheel = root / f"dataspringflow-{target}-test.whl"
        wheel.write_bytes(b"wheel")
        with pkg.open("wb") as out:
            out.write((ROOT / "scripts/install_payload.sh").read_bytes())
            with tarfile.open(fileobj=out, mode="w:gz", compresslevel=1) as tar:
                tar.add(root / "new", arcname="dsf")
                tar.add(wheel, arcname=wheel.name)
        sign()
        truncate = True
        call("self-update", "--yes", code=1)
        check_version(current)
        truncate = False
        call("self-update", "--yes")
        check_version(target)
        assert (registry / "py" / wheel.name).read_bytes() == b"wheel"
        assert conn.execute("PRAGMA user_version").fetchone() == (8,)
        call("self-update", "--rollback", "--yes")
        check_version(current)
        network_count = len(requests)
        # The process remains live across an atomic replacement. Use port 0
        # so no other application or test instance shares the listener.
        with subprocess.Popen(
            [cli, "serve", "--port", "0"], env=env, stdout=subprocess.PIPE, text=True
        ) as running:
            try:
                assert "running on" in running.stdout.readline()
                assert f"PID {running.pid}" in call(*offline, code=1)
                call(*offline, "--force")
                assert running.poll() is None
            finally:
                running.terminate()
        assert len(requests) == network_count
        check_version(target)
        with conn:
            conn.execute("PRAGMA user_version=11")
        backup = Path(str(db) + ".bak-v8")
        assert backup.is_file()
        refusal = call("self-update", "--rollback", "--yes", "--force", code=1)
        assert str(backup) in refusal and "schema v11" in refusal, refusal
        check_version(target)
        conn.close()
        print(
            "PASS: HTTPS mirror, offline, lock, interrupted tasks, tampering, failed installation, no init, rollback"
        )
    finally:
        server.shutdown()
        server.server_close()


def main():
    if os.geteuid() == 0:
        raise SystemExit("Run as a regular user")
    current = tomllib.loads((ROOT / "rust/Cargo.toml").read_text())["workspace"][
        "package"
    ]["version"]
    major, minor, patch = current.split(".")
    target = f"{major}.{minor}.{int(patch) + 1}"
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        subprocess.run(
            [
                "rsign",
                "generate",
                "-E",
                "-W",
                "--unencrypted",
                "-p",
                root / "pub",
                "-s",
                root / "key",
            ],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        env = dict(
            os.environ, DSF_UPDATE_PUBLIC_KEY=(root / "pub").read_text().splitlines()[1]
        )
        build(root, env, current, target)
        exercise(root, current, target)


if __name__ == "__main__":
    main()
