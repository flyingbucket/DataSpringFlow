# 按元数据分组

!!! note "从 v0.4.0 开始支持"
    请先[安装 v0.5.0 的 CLI 和 Python 包](start.md)，打开可写库前先看[数据库升级说明](upgrade.md)。

视图保存筛选和分组规则。每次查看时都从注册中心读取最新元数据，不扫描数据目录。它没有内容哈希，不能作为依赖。删除视图只移除规则。

## 先试算，再保存

假设每个交付目录单独登记，登记时写入 `extra.vendor`、`extra.dataset`、`extra.schema`、`extra.start` 和 `extra.end`。可以先看来源，再按市场、数据格式和月份保存视图。

```bash
dsf list --group-by extra.vendor
dsf view create by-month --where 'extra.vendor = databento' \
  --group-by extra.dataset --group-by extra.schema \
  --group-by 'months(extra.start, extra.end)' --scope all
dsf view list --json
dsf view show by-month --depth 2
dsf view show by-month --at 'XNAS.ITCH/mbo/2026-04' --members --json
```

创建时会显示命中的数据集数和每个分组键的缺值数，便于发现登记遗漏。缺少的键归到 `(未设置)`。建议统一约定时间单位和键名，把交付类型、批次编号分别放进 `kind` 和 `job_id`。改正元数据后再查看即可。

`view show` 默认展开一层。`--json` 在没有指定深度时返回完整树。`--at` 以斜杠分层，值里的 `~` 写成 `~0`，`/` 写成 `~1`。`--members` 添加成员 ID 列表。每层统计数据集数、文件数、字节数、四种历史校验状态的计数、最早已知校验时间及最近登记时间。`never_verified` 表示存在从未校验的成员。时间戳是 UTC Unix 秒。

### 支持的表达式

| 写法 | 结果 |
| --- | --- |
| `name`、`tag`、`owner`、`path`、`status` | 固定字段，缺少校验结果时为 `unverified` |
| `created_at`、`updated_at`、`last_verified_at` | 时间戳，适合配合日期函数 |
| `extra.query.schema`、`extra."a.b"` | 读取嵌套字段，双引号可保留键里的点和空格 |
| `segment(name, 2)` | 名称按点切分，从 1 开始编号 |
| `year(X)`、`month(X)`、`day(X)` | 解析 ISO 8601 时间、日期或 Unix 秒，取 UTC 日历值 |
| `months(X, Y)` | 展开从 X 开始到 Y 之前的月份，缺少 Y 时只取起始月 |

v0.5.0 支持[不分组的查询](filters.md)、数值与时间比较、`in` 和 `overlaps`。可用 `dsf view create --from DIR` [批量导入](profiles.md)。

多次使用 `--where` 表示全部满足。支持字符串比较 `=`、`!=`、前缀 `^=`、`exists` 和 `missing`。包含空格的值用双引号。数组按元素展开，相等和前缀只需一个元素匹配，不等要求有值且所有元素均不同。普通比较遇到缺值不会命中。

同一成员可同时出现在多个组，父组按成员去重。每个视图最多 32 层，单次计算最多累计 200 万个成员与分组的对应关系。很大的多值视图可用 `--at` 和 `--depth` 分段查看。

## Python 示例

在[示例环境](examples/index.md)中运行。

```pycon
>>> svc.set_extra("raw@v1", {"start": "2026-03-31", "end": "2026-05-01"})
>>> report = svc.view_create("by-month", ["months(extra.start, extra.end)"], where=["extra.source = lab"])
>>> report["dataset_count"]
1
>>> tree = svc.view_show("by-month", members=True)
>>> list(tree["groups"])
['2026-03', '2026-04']
>>> tree["dataset_count"], tree["total_bytes"]
(1, 11)
>>> tree["groups"]["2026-04"]["members"]
['raw@v1']
```

结束时间恰好落在五月一日零点，五月不计入。这个 11 字节的登记出现在三月和四月，顶层仍只算一次。详细参数见 [Python API](reference/registry.md)。

## 分享与权限

默认保存到私有库。`scope` 决定选取哪些登记，`all` 合并两个库并优先使用同名私有登记。只看全局登记时选 `global`。全局视图只允许 `scope: global`，创建、覆盖或删除需要管理组成员身份和写权限。`view list` 会列出两个来源，`show` 和 `export` 默认私有优先，可用 `--global` 指定全局定义。

```bash
dsf view export by-month > by-month.yaml
# 共享前检查字段，将 YAML 中的 scope 改为 global
dsf view create --file by-month.yaml --global
dsf view delete by-month
```

同名覆盖需加 `--overwrite`。`promote` 不会复制视图。

## 在 Web 工作台浏览视图 { #web-views }

运行 `dsf serve` 后打开 `http://127.0.0.1:8080/views`。v0.4.1 将每个已保存视图显示为一张卡片，列出分组规则、数据集数、文件数、总容量和最近一次校验为健康的成员占比。可以按名称、所有者或分组字段搜索视图。页面只读，浏览不会触发重新校验。

1. 点击 `by-month` 卡片即可查看全部匹配成员。点击顶部的 **Datasets** 数量可直接跳到成员区。
2. 要缩小范围，依次点击分组卡片，例如 `XNAS.ITCH`、`mbo`、`2026-04`。统计和成员随选择更新。点击上方路径可返回任意一级，也可以复制当前网址保存筛选位置。
3. 在 **Search datasets** 输入名称或标签。点击成员卡片打开数据集工作台，查看登记、说明和依赖。条目较多时可搜索完整列表，或点击 **Show more** 分批显示。

接口为 `GET /api/views` 和 `GET /api/view?name=by-month&depth=1`，后者还支持 `at`、`global=true` 和 `members=true`。
