"""惰性查询：链式算子在 `collect()` 时编译成一条 SQL，由 SQLite 执行。

从 `DSFService.datasets()` 或 `DSFService.files()` 开始。算子的参数是普通的 Python
值：表达式先由 Python 求值，结果作为常量写进查询。不支持逐行执行的 Python 函数。
"""

from __future__ import annotations

import builtins
import datetime as _dt
import math
from typing import Any, Iterable, Union

__all__ = [
    "Expr",
    "Query",
    "GroupBy",
    "col",
    "lit",
    "count",
    "count_distinct",
    "sum",
    "min",
    "max",
    "to_timestamp",
    "date_trunc",
    "date_range",
]

_SUPPORTED = "str, int, float, bool, datetime.date 和带时区的 datetime.datetime"
_UNITS = ("year", "month", "day")


def _literal(value: Any) -> Any:
    """把 Python 值变成查询里的常量，不支持的值立即报错。"""
    if value is None:
        raise TypeError("不能与 None 比较。判断缺值请用 is_null()")
    if isinstance(value, (bool, str)):
        return value
    if isinstance(value, int):
        if not -(2**63) <= value < 2**63:
            raise ValueError(f"整数 {value} 超出 64 位范围")
        return value
    if isinstance(value, float):
        if not math.isfinite(value):
            raise ValueError("不支持 NaN 和无穷大")
        return value
    if isinstance(value, _dt.datetime):
        if value.tzinfo is None or value.utcoffset() is None:
            raise ValueError("datetime 必须带时区，例如 tzinfo=datetime.timezone.utc")
        return math.floor(value.timestamp())
    if isinstance(value, _dt.date):
        midnight = _dt.datetime(
            value.year, value.month, value.day, tzinfo=_dt.timezone.utc
        )
        return int(midnight.timestamp())
    raise TypeError(f"不支持 {type(value).__name__} 类型的值。支持：{_SUPPORTED}")


class Expr:
    """一列、一个常量，或由它们组成的表达式。用 `col()`、`lit()` 和下面的函数构造。"""

    __slots__ = ("_node",)
    __hash__ = None  # == 返回表达式，因此不可哈希

    def __init__(self, node: Any):
        self._node = node

    def __repr__(self) -> str:
        return f"Expr({self._node!r})"

    def __bool__(self) -> bool:
        raise TypeError(
            "表达式没有真假值。组合条件请用 &、|、~（并给每个比较加括号），不要用 and、or、not"
        )

    def _compare(self, op: str, other: Any) -> "Expr":
        return Expr({op: [self._node, _expr(other)._node]})

    def __eq__(self, other: Any) -> "Expr":  # type: ignore[override]
        return self._compare("eq", other)

    def __ne__(self, other: Any) -> "Expr":  # type: ignore[override]
        return self._compare("ne", other)

    def __lt__(self, other: Any) -> "Expr":
        return self._compare("lt", other)

    def __le__(self, other: Any) -> "Expr":
        return self._compare("le", other)

    def __gt__(self, other: Any) -> "Expr":
        return self._compare("gt", other)

    def __ge__(self, other: Any) -> "Expr":
        return self._compare("ge", other)

    def __and__(self, other: "Expr") -> "Expr":
        return Expr({"and": [self._node, _condition(other)._node]})

    def __or__(self, other: "Expr") -> "Expr":
        return Expr({"or": [self._node, _condition(other)._node]})

    __rand__ = __and__
    __ror__ = __or__

    def __invert__(self) -> "Expr":
        return Expr({"not": self._node})

    def is_null(self) -> "Expr":
        """没有值：键不存在，或值为 JSON null。"""
        return Expr({"is_null": self._node})

    def is_in(self, values: Iterable[Any]) -> "Expr":
        """等于给出的任意一个值。"""
        if isinstance(values, (str, bytes)) or not isinstance(values, Iterable):
            raise TypeError("is_in 需要列表、元组或集合")
        return Expr({"is_in": [self._node, [_literal(v) for v in values]]})

    def starts_with(self, prefix: str) -> "Expr":
        """文本以 prefix 开头。"""
        if not isinstance(prefix, str):
            raise TypeError("starts_with 需要字符串")
        return Expr({"starts_with": [self._node, prefix]})

    def contains(self, value: Any) -> "Expr":
        """数组里有一个元素等于 value。"""
        return Expr({"contains": [self._node, _literal(value)]})

    def count_distinct(self) -> "Expr":
        return count_distinct(self)

    def sum(self) -> "Expr":
        return sum(self)

    def min(self) -> "Expr":
        return min(self)

    def max(self) -> "Expr":
        return max(self)


def _expr(value: Any) -> Expr:
    return value if isinstance(value, Expr) else Expr({"lit": _literal(value)})


def _column(value: Union[str, Expr]) -> Expr:
    """接受列名或表达式；字符串在这里表示列名。"""
    if isinstance(value, Expr):
        return value
    if isinstance(value, str):
        return col(value)
    raise TypeError(f"需要列名或表达式，得到 {type(value).__name__}")


def _condition(value: Any) -> Expr:
    if not isinstance(value, Expr):
        raise TypeError(f"需要条件表达式，得到 {type(value).__name__}")
    return value


def col(path: str) -> Expr:
    """按名称取一列。附加字段用点分隔，如 `extra.source`；键里有点时加引号，如 `extra."a.b"`。"""
    if not isinstance(path, str):
        raise TypeError("列名必须是字符串")
    return Expr({"col": path})


def lit(value: Any) -> Expr:
    """一个常量。比较时通常不需要：`col("tag") == "v1"` 会自动转换右边的值。"""
    return Expr({"lit": _literal(value)})


def count() -> Expr:
    """行数。"""
    return Expr("count")


def count_distinct(column: Union[str, Expr]) -> Expr:
    """不同的值的个数，缺值不计。"""
    return Expr({"count_distinct": _column(column)._node})


def sum(column: Union[str, Expr]) -> Expr:  # noqa: A001
    """数值之和。同一个数据集出现几行就加几次，需要时先 `unique()`。"""
    return Expr({"sum": _column(column)._node})


def min(column: Union[str, Expr]) -> Expr:  # noqa: A001
    """最小的数值或文本。"""
    return Expr({"min": _column(column)._node})


def max(column: Union[str, Expr]) -> Expr:  # noqa: A001
    """最大的数值或文本。"""
    return Expr({"max": _column(column)._node})


def to_timestamp(column: Union[str, Expr]) -> Expr:
    """把 ISO 8601 文本或 Unix 秒统一成 UTC 的 Unix 秒。"""
    return Expr({"to_timestamp": _column(column)._node})


def _unit(unit: str) -> str:
    if unit not in _UNITS:
        raise ValueError("单位必须是 year、month 或 day")
    return unit


def date_trunc(unit: str, column: Union[str, Expr]) -> Expr:
    """按 UTC 截取到年、月或日，得到 `2026`、`2026-10`、`2026-10-05` 这样的文本。"""
    return Expr({"date_trunc": [_unit(unit), _column(column)._node]})


def date_range(start: Union[str, Expr], end: Union[str, Expr], unit: str) -> Expr:
    """从 start 到 end（不含）覆盖的每个年、月或日，结果是数组，再交给 `explode()`。"""
    return Expr({"date_range": [_column(start)._node, _column(end)._node, _unit(unit)]})


def _named(columns: tuple, named: dict) -> dict:
    out: dict = {}
    for column in columns:
        if isinstance(column, str):
            out[column] = col(column)._node
        elif isinstance(column, Expr) and builtins.set(column._node) == {"col"}:
            out[column._node["col"]] = column._node
        else:
            raise TypeError("没有名称的表达式请用关键字参数命名，例如 month=…")
    for name, value in named.items():
        if name in out:
            raise ValueError(f"列 {name} 重复")
        out[name] = _expr(value)._node
    if not out:
        raise ValueError("至少需要一列")
    return out


class Query:
    """一条尚未执行的查询。每个算子返回新的查询，原查询不变。"""

    def __init__(self, service: Any, source: str, scope: str = "all", steps: tuple = ()):
        self._service = service
        self._source = source
        self._scope = scope
        self._steps = steps

    @classmethod
    def _from_plan(cls, service: Any, plan: dict) -> "Query":
        return cls(service, plan["source"], plan["scope"], tuple(plan["steps"]))

    def _then(self, step: Any) -> "Query":
        return Query(self._service, self._source, self._scope, (*self._steps, step))

    def __repr__(self) -> str:
        return f"Query({self.plan()!r})"

    def filter(self, *conditions: Expr) -> "Query":
        """只保留条件为真的行；多个条件要同时满足。缺值使条件不成立。"""
        if not conditions:
            raise ValueError("至少需要一个条件")
        nodes = [_condition(c)._node for c in conditions]
        return self._then({"filter": nodes[0] if len(nodes) == 1 else {"and": nodes}})

    def with_columns(self, **named: Any) -> "Query":
        """增加列，或替换同名的列。"""
        return self._then({"with_columns": _named((), named)})

    def select(self, *columns: Union[str, Expr], **named: Any) -> "Query":
        """只保留给出的列。"""
        return self._then({"select": _named(columns, named)})

    def explode(self, column: str) -> "Query":
        """数组的每个元素各成一行。空数组和缺值保留一行，值为 None。"""
        if not isinstance(column, str):
            raise TypeError("explode 需要列名")
        return self._then({"explode": column})

    def unique(self) -> "Query":
        """去掉完全相同的行。"""
        return self._then("unique")

    def group_by(self, *keys: Union[str, Expr], **named: Any) -> "GroupBy":
        """按键分组。本身不计算，接着调用 `agg()`。"""
        return GroupBy(self, _named(keys, named) if keys or named else {})

    def agg(self, **named: Expr) -> "Query":
        """不分组，对全部行聚合，得到一行。"""
        return GroupBy(self, {}).agg(**named)

    def check(self) -> "Query":
        """在这一步用不经 SQL 的内存实现重算一遍并比较，不一致时 `collect()` 抛 CheckError。

        要读入整张表，只用于调试和测试。"""
        return self._then("check")

    def plan(self) -> dict:
        """查询的可保存形式，可直接传给 `view_create`，或写成 YAML 交给 `dsf collect`。"""
        return {
            "source": self._source,
            "scope": self._scope,
            "steps": list(self._steps),
        }

    def collect(self) -> list:
        """执行查询，每行一个字典。行的顺序不固定。"""
        return self._service.collect(self.plan())


class GroupBy:
    """`group_by()` 的结果，只用来接 `agg()`。"""

    def __init__(self, query: Query, keys: dict):
        self._query = query
        self._keys = keys

    def agg(self, **named: Expr) -> Query:
        """每组一行：分组键，加上这里命名的聚合。"""
        aggregations = {}
        for name, value in named.items():
            node = value._node if isinstance(value, Expr) else None
            kind = node if node == "count" else next(iter(node or {}), None)
            if kind not in ("count", "count_distinct", "sum", "min", "max"):
                raise TypeError(
                    f"{name} 不是聚合。可用：count()、count_distinct()、sum()、min()、max()"
                )
            aggregations[name] = node
        if not self._keys and not aggregations:
            raise ValueError("至少需要一个分组键或聚合")
        return self._query._then({"group_by": {"keys": self._keys, "agg": aggregations}})
