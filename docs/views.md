# 视图

!!! note "从 v0.4.0 开始支持"
    v0.5.2 起，视图保存的是一条[查询](query.md)。此前用 `--group-by` 和 `--where` 创建的视图需要重新创建，见[升级说明](upgrade.md)。

视图是起了名字的查询。它像一个虚拟的数据集：选中一批登记和文件，有总量、健康状况和成员列表。每次查看都读取注册中心里最新的元数据，不扫描数据目录。视图没有根哈希，不能作为依赖；删除视图只移除这条查询。

## 创建和查看

在[示例环境](examples/index.md)中运行。

```pycon
>>> from pydsf import col, count, date_range
>>> from pydsf import query as q
>>> svc.set_extra("raw@v1", {"start": "2026-03-31", "end": "2026-05-01"})
>>> by_month = (
...     svc.datasets()
...     .filter(col("extra.source") == "lab")
...     .with_columns(month=date_range("extra.start", "extra.end", "month"))
...     .explode("month")
...     .group_by("month")
...     .agg(n=count(), bytes=q.sum("total_bytes"))
... )
>>> report = svc.view_create("by-month", by_month, description="lab data by month")
>>> report["dataset_count"], report["missing"]
(1, {'month': 0})
>>> tree = svc.view_show("by-month", members=True)
>>> list(tree["groups"])
['2026-03', '2026-04']
>>> tree["dataset_count"], tree["total_bytes"]
(1, 11)
>>> tree["groups"]["2026-04"]["members"]
['raw@v1']
>>> [f["rel_path"] for f in svc.view_files("by-month", at="2026-04")["files"]]
['day.csv']
>>> sorted((r["month"], r["bytes"]) for r in svc.view("by-month").collect())
[('2026-03', 11), ('2026-04', 11)]
```

创建时返回选中的数据集数，以及每个分组键上没有值的数据集数，便于发现登记遗漏。没有值的归到 `(未设置)` 组，改正元数据后再查看即可。`svc.view(名称)` 取回保存的查询，可以直接执行，也可以接着写算子。

## 面板和查询结果

一个视图有两种读法，数字的含义不同。

**面板**回答“这个视图里有哪些数据”。`view_show`、`view_files` 和网页的主体都是面板。它取查询里第一个 `group_by` 之前的行，这些行所属的登记就是视图的成员；没有 `group_by` 时取全部的行。分组层级是这个 `group_by` 的键，按书写顺序排列。每一组的数据集数、文件数和字节数都按登记去重：上例的登记同时出现在三月和四月，两个月各算一次，顶层也只算一次，所以是 11 字节。

**查询结果**是 `svc.view(名称).collect()` 和 `dsf collect --view` 返回的行，[聚合按行计算](query.md#rows)，不做任何额外的去重。

每层的统计包括数据集数、文件数、字节数、四种校验状态的数量、最早的校验时间 `oldest_verified_at` 和最近的登记时间 `latest_created_at`。`never_verified` 表示有成员从未校验。时间是 UTC 的 Unix 秒。

从 `svc.files()` 开始的视图选中的是文件：文件数和字节数只算查询选中的那些文件，`view_files` 列出的也是它们。从 `svc.datasets()` 开始的视图列出成员登记的全部文件。

一次查看最多处理 200 万条成员与分组的对应关系。很大的视图可以用 `at` 和 `depth` 分段查看。

## 命令行

视图文件有 `name`、可选的 `description` 和 `plan`，`plan` 的写法见[查询的文件格式](query.md#cli)。

```yaml
name: by-month
description: lab data by month
plan:
  source: datasets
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
dsf view create --file by-month.yaml
dsf view list --json
dsf view show by-month --depth 2
dsf view show by-month --at '2026-04' --members --json
dsf view files by-month --at '2026-04'
dsf collect --view by-month --json
```

`view show` 默认展开一层，`--json` 在没有指定深度时返回完整的树。`--at` 以斜杠分层，值里的 `~` 写成 `~0`，`/` 写成 `~1`。`--members` 附上成员 ID。`view files` 每行输出一个绝对路径，`--json` 输出包含大小、SHA-256 和附加字段的记录。同名覆盖需加 `--overwrite`。`dsf view create --from DIR` 可以[批量导入](profiles.md)。

## 分享与权限

视图默认保存到私有库。查询的 `scope` 决定读哪些登记：`all` 合并两个库并优先使用同名的私有登记，`global` 只看全局登记。保存到全局库的视图必须是 `scope: global`，创建、覆盖或删除需要管理组成员身份和写权限。`view list` 会列出两个来源，`show`、`files`、`export` 默认私有优先，可用 `--global` 指定全局定义。

```bash
dsf view export by-month > by-month.yaml
# 共享前检查字段，在 plan 下写上 scope: global
dsf view create --file by-month.yaml --global
dsf view delete by-month
```

`promote` 不会复制视图。

## 在 Web 工作台浏览视图 { #web-views }

运行 `dsf serve` 后打开 `http://127.0.0.1:8080/views`。每个已保存的视图是一张卡片，列出分组键、数据集数、文件数、总容量和最近一次校验为健康的成员占比。可以按名称、所有者或分组键搜索。页面只读，浏览不会触发重新校验。

点开一个视图后，页面从上到下是：

1. **概览**：说明、数据集数、文件数、总容量、校验状态的分布、最早的校验时间和最近的登记时间。
2. **Datasets**：成员登记。可搜索，点击卡片打开该数据集的工作台。
3. **Files**：选中的文件，每次载入 100 个。搜索在注册中心里按“数据集 ID/相对路径”匹配，不受已载入数量的限制。
4. **Group by**：下一层的分组卡片。点击进入该组，上面三部分随之只显示这一组的数据。点击页面顶部的路径可返回任意一级，当前网址可以保存和分享。
5. **Query**：这个视图的每一步。带 `group_by` 的视图还在这里显示查询结果的前 200 行。

接口为 `GET /api/views`、`GET /api/view?name=by-month&depth=1`（另有 `at`、`global=true`、`members=true`）、`GET /api/view/files?name=by-month`（另有 `at`、`search`、`offset`、`global=true`）和 `GET /api/view/result?name=by-month`。
