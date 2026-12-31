# 筛选登记和文件

!!! warning "开发版功能"
    下列命令和 Python 方法需要同一份源码构建的 CLI 和 wheel。已发布的 v0.4.1 尚未包含这些接口。打开旧库前请先读[升级说明](upgrade.md)。

## 先选登记，再选文件

假设已有 `raw@v1`，其中 `extra.source` 为 `lab`，`extra.batch` 为数字 7。先看哪些登记符合条件，再缩小到对应清单中非空的 CSV 文件。

```bash
dsf list --prefix raw --where 'extra.source = lab' --where 'extra.batch >= 5' --json
dsf files --where 'name = raw' --where 'tag = v1' \
  --file-where 'rel_path = day.csv' --file-where 'size > 0' --json
```

普通 `list` 和 `files` 默认查私有库，`--global` 查全局库。`list --json` 的每项包含 `extra`。普通列表的条件键在所选范围内没有值时，标准错误会给出提示，JSON 仍可直接解析。`list --group-by` 和[视图](views.md)保留原来的分组和来源规则。

`files` 只读命中登记的清单，返回普通文件，跳过目录和符号链接。`--where` 是数据集条件，`--file-where` 是文件条件。必须提供至少一个数据集条件，或者用 `--all` 明确选择整个库。路径和摘要来自登记快照，查询不要求磁盘文件在线，也不代替 `verify`。

## 条件写法

每个条件单独写一次，全部满足才命中。命令行中建议用单引号包住整个条件，含空格或逗号的值可写成 JSON 双引号字符串。

| 示例 | 说明 |
| --- | --- |
| `name ^= raw`、`tag != v0` | 前缀、字符串不等。`=` 比较字符串表示 |
| `extra.batch exists`、`extra.end missing` | 判断能否取到标量或数组中的标量 |
| `extra.batch in (7, 8, "next run")` | 任意一个值相等即命中 |
| `extra.start >= 2026-10-01` | 支持 `<`、`<=`、`>`、`>=` |
| `overlaps(extra.start, extra.end, 2026-10-01, 2026-11-01)` | 两段区间均左闭右开，端点相接、空区间均不命中 |

比较和区间会先尝试时间，再尝试数值。时间支持 ISO 8601 和整数 Unix 秒，日期按 UTC 零点解释。不能按这两种方式比较时，会报告条件和实际取值。缺值不参与普通比较。数组中任一元素匹配即可，原有 `!=` 仍要求所有元素都不同。数据集字段、日期函数和嵌套键见[表达式表](views.md)。

文件条件可以使用 `rel_path`、`size`（字节）、`mtime`（Unix 整秒）、`sha256`（实测值）和文件附加键，例如 `date`。重名时用 `extra.size` 指定附加字段，带点的顶层键可写成 `extra."a.b"`。单文件登记的相对路径为 `.`。

## 合并和查询示例

```bash
printf '%s\n' '{"path":"day.csv","extra":{"date":"2026-10-05"}}' > annotations.jsonl
dsf set-file-extra raw@v1 --from annotations.jsonl --merge
dsf files --where 'name = raw' --file-where 'date >= 2026-10-01'
```

`--merge` 只覆盖给出的顶层键，嵌套对象整体替换，JSON 的 `null` 是一个值。省略该选项时替换指定文件的整个附加对象。批次中任意路径不存在或写入后违反[规范](profiles.md)，整批回滚。清单中未列出的文件、根哈希和最近校验结果保持不变。

在[Python 示例环境](examples/index.md)中运行以下代码。

```pycon
>>> rows = svc.find(["extra.source = lab", "extra.batch >= 5"], prefix="raw")
>>> [row.metadata.id() for row in rows]
['raw@v1']
>>> svc.set_file_extra("raw@v1", [{"path": "day.csv", "extra": {"rows": 1}}])
>>> svc.set_file_extra("raw@v1", [{"path": "day.csv", "extra": {"date": "2026-10-05"}}], merge=True)
>>> hits = svc.find_files(["name = raw"], ["date >= 2026-10-01", "size > 0"])
>>> [(f.dataset_id, f.path.name, f.size, f.extra["rows"]) for f in hits]
[('raw@v1', 'day.csv', 11, 1)]
```

新写入的日期可以命中查询，原来的行数仍是 1。`find` 和 `find_files` 默认 `scope="all"`，保留两个库的同名登记。`FileHit` 不含来源，若同一 ID 在两个库中都有记录，建议分开传 `scope="private"` 和 `scope="global"`。显式传 `svc.find_files([])` 会读取全部可见清单。
