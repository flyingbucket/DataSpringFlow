"""Query text is parsed without Python; it must mean what pydsf means by it.

`dsf collect --expr TEXT --plan` prints the plan the Rust parser builds. Here the
same text is run by Python with the real pydsf operators, and the two plans must
be equal. The parser accepts less than Python does, never something different.
"""

import datetime as datetime_module
import json
import os
import re
import subprocess
import unittest
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

import pydsf
from pydsf import query as q
from pydsf.query import Query

ROOT = Path(__file__).resolve().parents[1]
CLI = Path(os.environ.get("DSF_TEST_CLI", ROOT / "rust/target/debug/dsf"))


class Service:
    """Stands in for DSFService: a query only records steps until collect()."""

    def datasets(self, scope="all"):
        return Query(self, "datasets", scope)

    def files(self, scope="all"):
        return Query(self, "files", scope)


def names(module_style=False):
    found = {name: getattr(q, name) for name in (
        "col", "lit", "count", "count_distinct", "to_timestamp", "date_trunc", "date_range")}
    found.update(svc=Service(), q=q, date=date, timedelta=timedelta, timezone=timezone)
    # `from datetime import datetime` and `import datetime` give the name two
    # meanings in Python; the parser accepts the spellings of both.
    found["datetime"] = datetime_module if module_style else datetime
    found["__builtins__"] = {}
    return found


def by_python(text, module_style=False):
    """The plan pydsf builds: assignment lines are executed, the last one evaluated."""
    *context, last = [line for line in statements(text) if line.strip()]
    scope = names(module_style)
    exec("\n".join(context), scope)  # noqa: S102 - fixed test corpus
    query = eval(last.removesuffix(".collect()"), scope)  # noqa: S307
    return query.plan()


def statements(text):
    """Split on line breaks outside brackets, joining lines that continue with a dot."""
    out, depth, current = [], 0, ""
    for line in text.split("\n"):
        if depth == 0 and current and not line.lstrip().startswith("."):
            out.append(current)
            current = ""
        current += ("\n" if current else "") + line
        depth += sum(line.count(c) for c in "([") - sum(line.count(c) for c in ")]")
    return out + [current]


def by_parser(text):
    return subprocess.run([str(CLI), "collect", "--expr", text, "--plan"], capture_output=True, text=True)


AGREE = [
    'svc.datasets()',
    'svc.files("global").collect()',
    'svc.datasets(scope="private")',
    'svc.datasets().filter(col("extra.source") == "lab", col("extra.batch") >= 5)',
    'svc.datasets().filter((col("tag") == "a") | (col("tag") == "b") & ~col("owner").is_null())',
    'svc.datasets().filter((col("tag") == "a") & (col("tag") == "b") & (col("name") != col("owner")))',
    'svc.datasets().filter(((col("tag") == "a") | (col("tag") == "b")) & col("owner").is_null())',
    'svc.datasets().filter(5 < col("file_count"), 5 >= col("file_count"), "v1" == col("tag"), 0 != col("total_bytes"))',
    'svc.datasets().filter(col("extra.k").is_in([7, "x", True, 1.5]), col("extra.k").is_in(("a", "b")))',
    'svc.datasets().filter(col("name").starts_with("raw"), col("extra.tags").contains("a"), col("extra.n").contains(2))',
    'svc.datasets().filter(to_timestamp("extra.start") >= lit(0), to_timestamp(col("extra.end")) < 10)',
    'svc.datasets().filter(q.col("tag") == \'it\\\'s "quoted"\\n\\t\\u00e9\\x41\')',
    'svc.datasets().filter(col("tag") == "中文 and spaces")',
    'svc.datasets().with_columns(month=date_trunc("month", "created_at"), n=1, t="x", f=2.5, b=False)',
    'svc.datasets().with_columns(m=date_range("extra.start", col("extra.end"), "day")).explode("m").unique()',
    'svc.datasets().select("id", col("owner"), size=col("total_bytes"))',
    'svc.datasets().group_by("owner", m=date_trunc("year", "created_at")).agg(n=count(), d=count_distinct("id"), '
    's=q.sum("total_bytes"), lo=q.min(col("total_bytes")), hi=col("total_bytes").max(), c=q.count())',
    'svc.datasets().group_by(col("owner")).agg()',
    'svc.datasets().agg(n=count(), d=col("owner").count_distinct(), s=col("total_bytes").sum(), lo=col("name").min())',
    'svc.files().filter(col("dataset.name") == "raw", col("size") > 0).group_by("dataset.owner").agg(b=q.sum("size"))',
    # Constants.
    'svc.datasets().filter(col("extra.v") == 2 + 3 * 4 - 1, col("extra.v") == (2 + 3) * -4, col("extra.v") == +7)',
    'svc.datasets().filter(col("extra.v") == 7 / 2, col("extra.v") == 4 / 2, col("extra.v") == 1_000 * 2.5)',
    'svc.datasets().filter(col("extra.v") == 1e3 + .5, col("extra.v") == -2.5e-3, col("extra.v") == 3. - 1)',
    'svc.datasets().filter(col("extra.v") == "ra" + \'w\', col("extra.v") == 9223372036854775807)',
    'svc.datasets().filter(col("extra.v") == -9223372036854775808)',
    'svc.datasets().filter(col("created_at") >= date(2026, 1, 1), col("created_at") < date(year=2026, month=12, day=31))',
    'svc.datasets().filter(col("created_at") >= date(2024, 2, 29) + timedelta(days=366))',
    'svc.datasets().filter(col("created_at") >= date(2026, 3, 1) - timedelta(days=1))',
    'svc.datasets().filter(col("created_at") >= date(2026, 1, 1) + timedelta(hours=47))',
    'svc.datasets().filter(col("created_at") >= date(2026, 1, 1) - timedelta(hours=1))',
    'svc.datasets().filter(col("created_at") >= date(2026, 1, 1) + timedelta(hours=-1))',
    'svc.datasets().filter(col("created_at") >= date(2026, 1, 1) - timedelta(hours=-1))',
    'svc.datasets().filter(col("created_at") >= timedelta(days=-3, seconds=5) + date(2026, 1, 1))',
    'svc.datasets().filter(col("created_at") >= datetime(2026, 1, 1, tzinfo=timezone.utc))',
    'svc.datasets().filter(col("created_at") >= datetime(2026, 1, 1, 8, 30, 15, 999999, timezone(timedelta(hours=8))))',
    'svc.datasets().filter(col("created_at") >= datetime(1969, 12, 31, 23, 59, 59, 500000, tzinfo=timezone.utc))',
    'svc.datasets().filter(col("created_at") >= datetime(2026, 1, 1, tzinfo=timezone(-timedelta(hours=5, minutes=30))))',
    'svc.datasets().filter(col("created_at") >= datetime(2026, 1, 1, tzinfo=timezone.utc) - 2 * timedelta(weeks=1, minutes=-1))',
    'svc.datasets().filter(col("created_at") >= datetime(2026, 1, 1, tzinfo=timezone.utc) + timedelta(1, 2, 3, 4, 5, 6, 7))',
    'svc.datasets().filter(col("created_at") >= datetime(2026, 1, 1, tzinfo=timezone.utc) + (timedelta(days=1) - timedelta(milliseconds=1)) * 3)',
    # Names assigned first, comments, a chain over several lines.
    'first = date(2026, 1, 1)\nweek = timedelta(7)\nlab = svc.datasets().filter(col("extra.source") == "lab")\n\n'
    '# newest\nlab.filter(col("created_at") >= first + week).select("id").collect()',
    '(\n    svc.datasets()\n    .filter(col("name") == "raw")  # one\n    .unique()\n)',
    'by = svc.datasets().group_by("owner")\nby.agg(n=count())',
]
MODULE_STYLE = [
    'svc.datasets().filter(col("created_at") >= datetime.date(2026, 1, 1))',
    'svc.datasets().filter(col("created_at") >= datetime.datetime(2026, 1, 1, 8, '
    'tzinfo=datetime.timezone(datetime.timedelta(hours=8))) + datetime.timedelta(days=1))',
    'svc.datasets().filter(col("created_at") >= datetime.datetime(2026, 1, 1, tzinfo=datetime.timezone.utc))',
]
# Python evaluates these and pydsf accepts the value; the parser refuses them.
ONLY_IN_PYTHON = [
    'svc.datasets().filter(col("owner") == "ALICE".lower())',
    'svc.datasets().filter(col("extra.v") == round(2.5 + 0.1))',
    'svc.datasets().filter(col("extra.v").is_in([n * 2 for n in (1, 2)]))',
    'svc.datasets().filter(col("extra.v") == 2 ** 10)',
    'svc.datasets().filter(col("extra.v") == 7 // 2)',
    'svc.datasets().filter(col("extra.v") == "ab" * 2)',
    'svc.datasets().filter(col("created_at") >= date(2026, 1, 1) + timedelta(days=1.5))',
    'svc.datasets().filter(col("created_at") >= date.fromisoformat("2026-01-01"))',
    'svc.datasets().filter(col("extra.v") == (1 if True else 2))',
]
# Neither accepts these.
REFUSED_BY_BOTH = [
    'svc.datasets().filter(col("a") == 1 & col("b") == 2)',
    'svc.datasets().filter(1 < col("a") < 5)',
    'svc.datasets().filter(col("a") == None)',
    'svc.datasets().filter(col("a") == [1, 2])',
    'svc.datasets().filter(col("a") + 1 == 2)',
    'svc.datasets().filter(col("a") == 9223372036854775808)',
    'svc.datasets().filter(col("a") >= datetime(2026, 1, 1))',
    'svc.datasets().filter(col("a") >= date(2026, 2, 30))',
    'svc.datasets().filter(col("a") == 1 / 0)',
    'svc.datasets().filter(col("a") == timedelta(days=1))',
    'svc.datasets().filter(True & col("a").is_null())',
    'svc.datasets().filter(1 == 2)',
    'svc.datasets().filter()',
    'svc.datasets().select()',
    'svc.datasets().select("id", id=col("name"))',
    'svc.datasets().agg(n=col("x"))',
    'svc.datasets().explode(col("x"))',
    'svc.datasets().with_columns(m=date_trunc("week", "created_at"))',
    'svc.datasets().filter(col("tag").is_in("ab"))',
    'svc.datasets().filter(col("tag").starts_with(1))',
]


@unittest.skipUnless(CLI.is_file(), "build dsf or set DSF_TEST_CLI")
class QueryText(unittest.TestCase):
    def assert_same(self, text, module_style=False):
        parsed = by_parser(text)
        self.assertEqual(parsed.returncode, 0, f"{text}\n{parsed.stderr}")
        self.assertEqual(json.loads(parsed.stdout), json.loads(json.dumps(by_python(text, module_style))), text)

    def test_the_parser_builds_the_plan_pydsf_builds(self):
        for text in AGREE:
            with self.subTest(text=text):
                self.assert_same(text)
        for text in MODULE_STYLE:
            with self.subTest(text=text):
                self.assert_same(text, module_style=True)

    def test_the_examples_of_the_manual_parse_to_the_same_plans(self):
        source = (ROOT / "docs/query.md").read_text()
        lines = re.findall(r"^(?:>>>|\.\.\.) ?(.*)$", source, re.M)
        context, compared, debugging = [], 0, 0
        for statement in statements("\n".join(lines)):
            if statement.startswith(("from ", "import ")) or "svc.set_" in statement:
                continue
            if re.match(r"\w+ = ", statement):
                context.append(statement)
            elif ".check()" in statement:
                # Debugging in Python only: it reads whole tables into memory.
                self.assertNotEqual(by_parser("\n".join([*context, statement])).returncode, 0, statement)
                debugging += 1
            elif re.match(r"(svc|\w+)\.\w+\(", statement) and statement.endswith(".collect()"):
                self.assert_same("\n".join([*context, statement]))
                compared += 1
        # The manual wraps two results in Python expressions; those are not query text.
        self.assertEqual((compared, debugging, len(context)), (5, 1, 5))

    def test_what_python_alone_can_evaluate_is_refused_not_misread(self):
        scope = dict(names(), round=round)
        for text in ONLY_IN_PYTHON:
            with self.subTest(text=text):
                eval(text, scope).plan()  # noqa: S307 - pydsf accepts it
                parsed = by_parser(text)
                self.assertNotEqual(parsed.returncode, 0, text)
                self.assertRegex(parsed.stderr, r"line 1, column \d+: ")

    def test_what_pydsf_refuses_is_refused(self):
        for text in REFUSED_BY_BOTH:
            with self.subTest(text=text):
                with self.assertRaises((TypeError, ValueError, ZeroDivisionError, OverflowError)):
                    eval(text, names()).plan()  # noqa: S307
                self.assertNotEqual(by_parser(text).returncode, 0, text)


if __name__ == "__main__":
    unittest.main()
