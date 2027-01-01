# 查询算子

!!! note "从 v0.5.2 开始支持"
    请安装同版本的 CLI 和 Python 包。v0.5.0 的 `--where` 字符串条件、`find` 和 `find_files` 已删除，对应写法见[升级说明](upgrade.md)。

查询从 `svc.datasets()` 或 `svc.files()` 开始，后面接任意多个算子，最后调用 `collect()`。前者每行是一条登记，后者每行是一个登记过的文件。算子只记录步骤，`collect()` 时整条链编译成一条 SQL，由 SQLite 在注册中心里执行，只取回结果行。查询读的是登记时保存的元数据和文件清单，不访问数据目录，也不代替 `verify`。

以下示例都在[示例环境](examples/index.md)中运行。

```pycon
>>> from datetime import date
>>> from pydsf import col, count, date_range, date_trunc, to_timestamp
>>> from pydsf import query as q
>>> lab = svc.datasets().filter(col("extra.source") == "lab", col("extra.batch") >= 5)
>>> lab.select("id", "total_bytes").collect()
[{'id': 'raw@v1', 'total_bytes': 11}]
```

结果是字典的列表，行的顺序不固定。

## 可用的列

| 起点 | 列 |
| --- | --- |
| `svc.datasets()` | `id`、`name`、`tag`、`owner`、`path`、`description_path`、`script_path`、`script_commit`、`hash`、`file_count`、`total_bytes`、`created_at`、`updated_at`、`last_verified_at`、`status`、`registry`、`extra` |
| `svc.files()` | `rel_path`、`path`、`entry_type`、`size`、`mtime`、`content_hash`、`sha256`、`digest_origin`、`digest_source`、`extra`，以及所属登记的全部列，写作 `dataset.name`、`dataset.extra.source` |

时间列是 UTC 的 Unix 秒。`status` 是最近一次校验的结果，没有校验过时为 `unverified`。`registry` 是 `private` 或 `global`。`path` 在文件表里是文件的绝对路径。`entry_type` 是 `file` 或 `symlink`，目录不在文件表里。

附加字段用点分隔，例如 `extra.query.schema`。键里有点或空格时加双引号：`extra."a.b"`。键不存在时取到的是缺值，不报错。

两个起点都接受 `scope` 参数：默认的 `"all"` 合并两个库，同一个 ID 在两个库都有时只保留私有库的那条；`"private"` 和 `"global"` 只读一个库。

## 算子

| 算子 | 作用 |
| --- | --- |
| `filter(条件, …)` | 只保留条件成立的行，多个条件要同时成立 |
| `with_columns(名称=表达式, …)` | 增加列，或替换同名的列 |
| `select("列", …, 名称=表达式, …)` | 只保留给出的列 |
| `explode("列")` | 数组的每个元素各成一行。空数组和缺值保留一行，值为空；不是数组的值原样保留 |
| `unique()` | 去掉完全相同的行 |
| `group_by(键, …).agg(名称=聚合, …)` | 每组一行 |
| `agg(名称=聚合, …)` | 不分组，全部行聚合成一行 |
| `check()` | 在这一步[核对结果](#check) |

算子的顺序和次数没有限制，一条查询最多 64 步。每个算子返回新的查询，原来的查询不变，可以从同一个中间结果分出几条查询。

## 表达式

| 写法 | 结果 |
| --- | --- |
| `col("extra.batch")` | 一列 |
| `==`、`!=`、`<`、`<=`、`>`、`>=` | 比较。右边可以直接写 Python 值 |
| `&`、`\|`、`~` | 且、或、非。每个比较要加括号：`(a == 1) \| (b == 2)` |
| `.is_null()` | 没有值 |
| `.is_in([7, 8, "next"])` | 等于其中任意一个 |
| `.starts_with("raw")` | 文本以它开头 |
| `.contains("a")` | 数组里有这个元素 |
| `to_timestamp(列)` | ISO 8601 文本或 Unix 秒，统一成 UTC 的 Unix 秒 |
| `date_trunc("month", 列)` | 按 UTC 截到 `year`、`month` 或 `day`，得到 `2026`、`2026-10`、`2026-10-05` |
| `date_range(起, 止, "month")` | 从起到止（不含）覆盖的每个年、月或日，结果是数组。没有止时只取起所在的那一个 |
| `count()`、`count_distinct(列)` | 行数；不同的值的个数 |
| `q.sum(列)`、`q.min(列)`、`q.max(列)` | 聚合。这三个与 Python 内置函数同名，所以从 `pydsf.query` 取 |

比较的规则：

- 类型不同的值不相等。数字 `1` 和文本 `"1"` 不相等，`1` 和 `1.0` 相等。分组和 `unique()` 用同一套规则。
- 大小比较只在数字之间、文本之间进行。日期写成 ISO 8601 文本时可以直接按文本比较；格式不统一时先用 `to_timestamp`。
- 缺值参与的比较没有结果，`filter` 不保留这样的行。要选出缺值用 `is_null()`。
- `sum` 只加数字，`min` 和 `max` 只看数字和文本。一组里没有可用的值时结果为空。

写查询时就能确定的错误会在执行前报告，并指出是第几步，例如列不存在，或拿文本列和数字比较大小。

### Python 值

算子的参数是普通的 Python 表达式。Python 先把它算出来，算出的值作为常量写进查询。

```pycon
>>> first = date(2026, 1, 1)
>>> svc.datasets().filter(col("created_at") >= first, col("name") == "ra" + "w").select("id").collect()
[{'id': 'raw@v1'}]
```

支持 `str`、`int`、`float`、`bool`、`datetime.date` 和带时区的 `datetime.datetime`。日期按 UTC 零点换算成 Unix 秒。其他类型、不带时区的时间、`NaN` 和超出 64 位的整数会立即抛出异常，`None` 请改用 `is_null()`。表达式本身出错时（例如除以零），抛出的就是 Python 的异常。

不能传入逐行执行的 Python 函数。`and`、`or`、`not` 和连续比较 `1 < x < 5` 作用在表达式上会抛出 `TypeError`，请用 `&`、`|`、`~`。

## 聚合按行计算 { #rows }

聚合对当前的每一行各算一次，和 pandas、Spark 一样。一条登记展开成几行以后，它的字节数就会被加几次。需要按登记去重时，自己写 `unique()`。

```pycon
>>> svc.set_extra("raw@v1", {"start": "2026-03-31", "end": "2026-05-01"})
>>> months = (
...     svc.datasets()
...     .filter(col("name") == "raw")
...     .with_columns(month=date_range("extra.start", "extra.end", "month"))
...     .explode("month")
... )
>>> sorted(r["month"] for r in months.collect())
['2026-03', '2026-04']
>>> months.agg(bytes=q.sum("total_bytes")).collect()
[{'bytes': 22}]
>>> months.select("id", "total_bytes").unique().agg(bytes=q.sum("total_bytes")).collect()
[{'bytes': 11}]
```

结束时间恰好是五月一日零点，五月不计入。这条 11 字节的登记出现在三月和四月两行里，直接求和得到 22；先去重再求和得到 11。

## 查文件

```pycon
>>> svc.set_file_extra("raw@v1", [{"path": "day.csv", "extra": {"date": "2026-10-05"}}])
>>> recent = svc.files().filter(
...     col("dataset.name") == "raw", to_timestamp("extra.date") >= date(2026, 10, 1)
... )
>>> [(f["dataset.id"], f["rel_path"], f["size"]) for f in recent.collect()]
[('raw@v1', 'day.csv', 11)]
>>> dated = svc.files().filter(~col("extra.date").is_null())
>>> dated.group_by(day=date_trunc("day", "extra.date")).agg(files=count(), bytes=q.sum("size")).collect()
[{'day': '2026-10-05', 'files': 1, 'bytes': 11}]
```

单文件登记的相对路径是 `.`。很早以前登记、还没有保存文件清单的数据集不会出现在文件查询里，执行时日志会提示数量，对它们运行 `dsf update` 即可补上。

## 核对结果 { #check }

每个算子另有一份不经过 SQL 的实现：把整张表读进内存，用 Rust 逐行计算。`check()` 标记一个位置，`collect()` 时两种实现各算到这一步，比较全部的行。不一致时抛出 `pydsf.CheckError`，内容包括是第几步、两边的行数、几条只在一边出现的行，以及当时执行的 SQL。

```pycon
>>> months.check().agg(bytes=q.sum("total_bytes")).check().collect()
[{'bytes': 22}]
```

核对要读入整张表，只用于调试和测试。保存为[视图](views.md)时，`check()` 会被去掉。

## 命令行 { #cli }

查询也可以写成 YAML 或 JSON 文件，内容就是 `查询.plan()` 返回的字典。

```yaml
source: datasets
scope: all
steps:
- filter: {eq: [{col: extra.source}, {lit: lab}]}
- with_columns:
    month: {date_range: [{col: extra.start}, {col: extra.end}, month]}
- explode: month
- group_by:
    keys: {month: {col: month}}
    agg: {n: count, bytes: {sum: {col: total_bytes}}}
```

```bash
dsf collect by-month.yaml            # 制表符分隔，第一行是列名
dsf collect by-month.yaml --json
dsf collect --view by-month --json   # 执行已保存视图的查询
```

### 直接写查询文本 { #expr }

`--expr` 接受用上面的算子写成的查询文本，不需要 Python，也不需要先写成文件：

```bash
dsf collect --expr 'svc.datasets().filter(col("extra.source") == "lab").group_by("owner").agg(n=count())'
dsf collect --expr 'svc.files().filter(col("size") > 0)' --plan   # 只打印解析出的查询，不执行，也不打开注册中心
```

文本由 `dsf` 自己解析成和上面一样的查询，不会执行其中任何代码。因此它只认下面这些写法，其余的会报错并指出行和列：

| 能写 | 例子 |
| --- | --- |
| 本页的算子和表达式 | `svc.datasets("global")`、`filter`、`group_by(...).agg(...)`、`col`、`&`、`\|`、`~`、`is_in`、`q.sum` |
| 字面量和列表 | `"raw"`、`5`、`2.5`、`True`、`[7, 8, "next"]` |
| 常量之间的运算 | 数字的 `+ - * /`，字符串的 `+` |
| 日期和时间 | `date(2026, 1, 1)`、`datetime(2026, 1, 1, tzinfo=timezone.utc)`、`timedelta(days=30)`，以及它们之间的加减 |
| 先赋值再使用 | 第一行 `first = date(2026, 1, 1)`，后面的查询里写 `first` |

在 Python 里，算子的参数可以是任何表达式，只要算出的值是受支持的类型。这里不行：函数调用（`len(...)`、`"A".lower()`）、推导式、`import`、`check()` 和上表以外的运算都会被拒绝，这类查询请在 Python 里运行。被接受的写法与 Python 里的结果相同，这一点由测试逐条比对。

多行的链式调用可以直接换行，以 `.` 开头的行接在上一行后面。

[Web 工作台](cli.md)的 `/query` 页面接受同样的文本。

`source` 是 `datasets` 或 `files`，`scope` 可省略。步骤有 `filter`、`with_columns`、`select`、`explode`、`unique`、`group_by` 和 `check`。表达式的节点与上表同名：`col`、`lit`、`eq`、`ne`、`lt`、`le`、`gt`、`ge`、`and`、`or`、`not`、`is_null`、`is_in`、`starts_with`、`contains`、`to_timestamp`、`date_trunc`、`date_range`。聚合是 `count`、`count_distinct`、`sum`、`min`、`max`。列的顺序就是文件里键的顺序。最省事的办法是在 Python 里写好查询，再用 `json.dumps(查询.plan())` 导出。

`dsf list --prefix raw --json` 仍可按 ID 前缀列出登记。

## 合并文件附加字段 { #merge }

```bash
printf '%s\n' '{"path":"day.csv","extra":{"date":"2026-10-05"}}' > annotations.jsonl
dsf set-file-extra raw@v1 --from annotations.jsonl --merge
```

`--merge` 只覆盖给出的顶层键，嵌套对象整体替换，JSON 的 `null` 是一个值。省略该选项时替换指定文件的整个附加对象。批次中任意路径不存在或写入后违反[规范](profiles.md)，整批回滚。清单中未列出的文件、根哈希和最近校验结果保持不变。Python 对应 `set_file_extra(..., merge=True)`。
