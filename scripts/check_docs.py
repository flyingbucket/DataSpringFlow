"""Check NumPy docstring sessions and Markdown transcripts against the installed wheel."""

import ast
import doctest
import os
import re
import subprocess
import sys
from pathlib import Path

from pydsf import FileRow

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "docs/examples"))
import registry_demo  # noqa: E402


def sessions():
    stub = ROOT / "src/pydsf/pydsf.pyi"
    tree = ast.parse(stub.read_text(encoding="utf-8"))
    for cls in tree.body:
        if not isinstance(cls, ast.ClassDef):
            continue
        for obj in (cls, *cls.body):
            if isinstance(obj, (ast.ClassDef, ast.FunctionDef)):
                doc = ast.get_docstring(obj) or ""
                if ">>>" in doc:
                    yield f"{cls.name}.{obj.name}", stub, doc

    for page in sorted((ROOT / "docs").rglob("*.md")):
        snippets = re.findall(
            r"^```pycon\n(.*?)^```",
            page.read_text(encoding="utf-8"),
            re.MULTILINE | re.DOTALL,
        )
        if snippets:
            yield str(page.relative_to(ROOT)), page, "\n\n".join(snippets)


def check_transcripts():
    """Match stdout from the download and quick start in a disposable registry."""
    demo = registry_demo.Demo()
    try:

        def run(*args):
            return subprocess.check_output(
                args,
                cwd=demo.root,
                text=True,
                env=dict(os.environ, XDG_CONFIG_HOME=demo.config_home),
            ).strip()

        def check(page, language, actual):
            text = (ROOT / "docs" / page).read_text(encoding="utf-8")
            if f"```{language}\n{actual}\n```" not in text:
                raise AssertionError(f"Unexpected output for {page}: {actual!r}")

        check("examples/index.md", "text", run(sys.executable, registry_demo.__file__))
        start = (ROOT / "docs/start.md").read_text(encoding="utf-8")
        commands = re.search(
            r"```bash\n(mkdir dsf-quickstart .*?)\n```", start, re.DOTALL
        )
        code = re.search(r"```python\n(.*?)\n```", start, re.DOTALL)
        if not commands or not code:
            raise AssertionError("Quick-start snippets not found")
        check("start.md", "text", run("bash", "-ec", commands[1]))
        check("start.md", "text", run(sys.executable, "-c", code[1]))
        check(
            "cli.md",
            "json",
            run("dsf", "verify", "manual_demo@v1", "--show-diff", "--json"),
        )
    finally:
        demo.close()


def main():
    if not hasattr(FileRow, "sha256") or "--sha256" not in subprocess.check_output(
        ["dsf", "register", "--help"], text=True
    ):
        raise SystemExit(
            "Build both the CLI and Python wheel from this checkout before running the examples."
        )
    check_transcripts()
    print("Demo, registration, Python verification and CLI JSON match the docs")
    parser = doctest.DocTestParser()
    runner = doctest.DocTestRunner()
    for name, path, text in sessions():
        demo = registry_demo.Demo()
        try:
            env = dict(
                vars(registry_demo),
                demo=demo,
                svc=demo.svc,
                raw=demo.raw,
                clean=demo.clean,
            )
            test = parser.get_doctest(text, env, name, str(path), 0)
            runner.run(test)
        finally:
            demo.close()
    result = runner.summarize()
    print(f"{result.attempted} examples, {result.failed} failures")
    return int(result.failed > 0 or not result.attempted)


if __name__ == "__main__":
    sys.exit(main())
