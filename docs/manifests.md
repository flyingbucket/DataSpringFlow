# 文件清单与内容比对

登记时已保存逐文件摘要。源目录暂时离线时，仍能读取登记清单、导出文件信息和比对两个登记。要确认源文件**现在**是否一致，需要另行执行校验。

## 登记时同步计算 SHA-256 { #sha256 }

!!! note "从 v0.3.1 开始支持"
    v0.3.0 发布包不含这个选项。请使用[同版本的 CLI 与 Python 包](start.md)。首次打开现有库前请[备份并安排升级](upgrade.md)。

供应商通常按文件发布校验值。登记时加 `--sha256`，DSF 就会将每个普通文件的同一块数据同时交给 BLAKE3 和 SHA-256，增加计算量，无需为第二种算法再读文件。以下命令接着[快速开始](start.md)的目录执行，使用新标签。

```bash
dsf register --name manual_demo --tag v2 --path "$PWD/data" \
    --script-path "$PWD/prepare.sh" --sha256
dsf export manual_demo@v2 --format jsonl -o manifest.jsonl
```

清单的 `sha256` 是小写十六进制实测值。默认关闭，关闭时 CSV 和 JSONL 沿用原有列。用户填写的 `extra.sha256` 与实测值独立。目录和符号链接行不记录 SHA-256。

### 用 Python 核对供应商清单

在[临时环境](examples/index.md)中使用 `day.csv` 和一个已知校验值。实际使用时，从可信清单按相对路径取出预期值。

```pycon
>>> expected = {"day.csv": "7e4b29da6821d0313f04aed4be7ba26a6b37bd1082bb219550bd5c6076b7b75c"}
>>> events = []
>>> svc.register("vendor", "v1", str(raw), str(demo.script),
...              sha256=True, progress=events.append)
>>> meta = svc.query_meta("vendor@v1")[0].metadata
>>> meta.sha256_enabled, meta.total_bytes, events[-1]["bytes_read"]
(True, 11, 11)
>>> actual = {str(r.rel_path): r.sha256 for r in svc.list_files("vendor@v1")
...           if r.entry_type == "file"}
>>> actual == expected
True
>>> meta.hash == svc.query_meta("raw@v1")[0].metadata.hash
True
```

文件共 11 字节，本次登记读取了 11 字节。字典相等说明相对路径集合和每个摘要都与清单一致。最后一行说明增算 SHA-256 不改变 Merkle 根。登记本身不会自动读取供应商清单。若比对失败，应分别检查缺失路径、多出的路径和同路径内容差异。

`verify_self` 和 `verify_deep` 仍按 BLAKE3 基线校验，不会改写已保存的 SHA-256。`update_merkle` 沿用登记开关，Full 重算，Quick 对满足复用条件且已有两种摘要的普通文件一起复用。覆盖登记时需再次传入 `sha256=True` 以保留开启状态。

## 给文件补充业务字段

在[临时示例环境](examples/index.md)运行以下代码。

```pycon
>>> svc.set_extra("raw@v1", {"batch": 8})
>>> svc.query_meta("raw@v1")[0].metadata.extra
{'batch': 8, 'source': 'lab'}
>>> files = svc.list_files("raw@v1")
>>> svc.set_file_extra("raw@v1", [{"path": files[0].rel_path,
...                               "extra": {"rows": 1, "unit": "lots"}}])
>>> svc.list_files("raw@v1")[0].extra
{'rows': 1, 'unit': 'lots'}
```

数据集级字段按顶层键合并，`source` 被保留。文件级操作默认**替换指定行的整个扩展对象**，v0.5.0 支持[按顶层键合并](filters.md)（`merge=True` 或 `--merge`），同一个批次中有路径不存在就全部回滚。以下故意写入一条错误路径。

```pycon
>>> changes = [{"path": "day.csv", "extra": {"rows": 99}},
...            {"path": "missing.csv", "extra": {"rows": 0}}]
>>> try:
...     svc.set_file_extra("raw@v1", changes)
... except ValueError:
...     print("整批回滚")
整批回滚
>>> svc.list_files("raw@v1")[0].extra["rows"]
1
```

原行数仍为 1。修改键值不需要重新计算内容哈希。数据集的 `updated_at` 会更新，但时间精度是秒，连续写入可能显示相同的时间。

## 导出 CSV 与 JSONL

对已经在当前 CLI 注册中心登记的 `raw@v1`，可以按下面的方式导出。独立 Python 实验环境不会改变终端所使用的配置。

```bash
dsf export raw@v1 --format csv -o files.csv
dsf export raw@v1 --format jsonl -o files.jsonl
```

- 两种格式都导出普通文件和指向文件的符号链接，类型分别为 `file` 与 `symlink`，数据行数对应 `file_count`。目录和指向目录的链接不会单独导出，可从 `list_files` 读取。空目录也参与 Merkle 根计算，单凭导出清单无法重建根哈希。
- CSV 第一行是 `# ` 加 JSON 元信息，第二行是列名。JSONL 第一行是含 `_meta` 的对象。元信息包含 `dataset_id`、`root_hash`、`merkle_version` 和 `exported_at`。
- 数据行包含 `path`、`type`、`size`、`mtime`、`content_hash` 和展开的 `extra.*`。修改时间为 UTC ISO 8601 格式。JSONL 保留扩展值的 JSON 类型，更适合程序处理。

### 在同一个临时库里验证导出

此段需要 `dsf` 在 PATH 中。接着本页前面的 Python 会话执行，用 `env` 只为子进程指定示例库。

```pycon
>>> import csv, json, os, subprocess
>>> env = dict(os.environ, XDG_CONFIG_HOME=demo.config_home)
>>> def export(fmt):
...     return subprocess.check_output(
...         ["dsf", "export", "raw@v1", "--format", fmt],
...         text=True, env=env).splitlines()
>>> header, *lines = export("csv")
>>> row, = csv.DictReader(lines)
>>> json.loads(header[2:])["dataset_id"], row["path"], row["extra.rows"]
('raw@v1', 'day.csv', '1')
>>> info, record = map(json.loads, export("jsonl"))
>>> info["_meta"]["merkle_version"], record["mtime"], record["extra.rows"]
(2, '2024-01-01T00:00:00Z', 1)
```

CSV 中的 `'1'` 是字符串，JSONL 中的 `1` 是整数。这里的时间取自固定的文件修改时间，与导出时刻无关。脚本处理任意文件名时应把实际 CSV 文件流交给 `csv.DictReader`，以正确处理带换行符的字段。

### 批量写入格式

`dsf set-file-extra raw@v1 --from changes.jsonl` 的输入格式与导出格式不同。输入没有元信息行，每行必须提供相对路径和完整的 `extra` 对象。

```json
{"path":"day.csv","extra":{"rows":1,"unit":"lots"}}
```

## 怎么判定整理成功

`dsf compare A B --json` 比较两边的文件内容集合，包含指向文件的符号链接。若 `only_a` 或 `only_b` 非空，CLI 仍会输出报告并以非零状态退出。脚本还应区分可解析的差异报告与命令执行错误。Python 的 `svc.compare(a, b)` 正常返回字典。

| 键 | 含义 |
| --- | --- |
| `shared` | 共同内容，按哈希列出 `a` 和 `b` 的路径列表 |
| `only_a`、`only_b` | 只存在于一侧的内容，另一侧路径列表为空 |
| `duplicates_a`、`duplicates_b` | 每项是一组内容相同的路径 |

两边都没有单侧内容，说明内容集合相等。要检查重复副本是否缺失，还要看每组路径数量。空目录、目录层级和路径本身不参与集合比较。拆分或合并后的文件内容会变化，建议用依赖边与业务字段解释这种派生关系。参见[完整比对实验](examples/compare.md)。
