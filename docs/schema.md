# 元数据 Schema 与字段字典

**SQLite Schema v12 · Merkle v2 与 v3 · v0.5.10**

已发布的 v0.3.0 使用 Schema v6。v0.3.1 新增 SHA-256 字段、内容时间戳、链接目标类型和续跑记录。请先阅读[升级说明](upgrade.md)。

三个版本号分别管理表结构、内容摘要算法和软件发布。`PRAGMA user_version` 等于 12 的数据库里仍可存在 `merkle_version = 1` 的旧登记。遇到这种组合请看[升级指南](upgrade.md)。

## v12：登记中和校验中

v12 不增减列。`busy_status` 多了 `registering` 和 `verifying` 两个取值，由 dsf 在登记、更新基线和完整校验期间自己写入并清除；旧版本不认识它们，所以结构版本加一。首次登记在算摘要期间是一行占位记录：`hash` 为空字符串，`busy_status` 是 `registering`，没有文件行；登记完成时它被真正的登记替换，失败或 `dsf unlock` 时被删除；进程被杀留下的，由本机的下一次同名登记接手。触发器 `clear_checkpoints` 改为只在删除有基线的登记时清除续跑记录，删除占位记录不清除，被打断的登记重试时可以续跑。

## v11：文件摘要的来源

v11 只给 `files` 表增加 `digest_origin` 和 `digest_source` 两列，已有行保持 `NULL`，不改动其他表。它们只用于[按文件清单登记](manifests.md#file-list)的数据集。

## profiles 与 profile_rules

v10 新增两张表，不改动 v9 的已有表。`profiles` 用文本 `(name, version)` 作为联合主键。`schema_json` 保存 JSON Schema 和可选的说明模板，`owner` 是创建者，`created_at` 是 UTC Unix 秒。`profile_rules` 用文本 `prefix` 作为主键，`name` 是该前缀必须遵循的规范名称。规则不固定版本。

`datasets.extra_json` 中的顶层 `meta_schema` 保存 `名称/版本`。应用在写事务内检查最终对象，删除规范前检查引用数量。参见[附加字段规范](profiles.md)。

## views · 聚合视图定义

v9 只新增 `views` 表。`name` 为文本主键，`owner` 记录创建者，`created_at` 和 `updated_at` 使用 UTC Unix 秒。`definition` 保存 JSON 格式的[视图规则](views.md)，其中 `version` 表示规则语法版本，当前为 1。数据库不保存展开的成员树。

## 三张基线表如何关联

<div class="relations"><b>files<small>多个文件行</small></b><span aria-label="指向登记">→</span><b>datasets<small>一个 name@tag</small></b><span aria-label="由子登记指向">←</span><b>dataset_deps<small>多条直接依赖</small></b></div>

`files.dataset_id` 和 `dataset_deps.child_id` 都外键引用本库的 `datasets.id`。删除登记会级联删除这些行。`parent_id` 可以指向另一个注册中心，没有外键。一个下游可依赖多个上游，同一个上游也可被多个下游使用。

登记和更新会在一个 SQLite 事务中写入数据集、文件清单和依赖边。失败时事务回滚。磁盘上的实际数据、生成脚本和 Markdown 说明文件不属于这个事务。

## datasets · 登记表

Python 通过 `svc.query_meta(id)[0].metadata` 访问[MetaData](reference/types.md#pydsf.MetaData)。下表中的 `?` 表示 SQL 允许 `NULL`，在 Python 对应 `None`，另有转换时单独说明。

### 身份、位置与来源

| SQL 列 | SQLite 类型 | 含义与规则 |
| --- | --- | --- |
| `id` | TEXT，主键 | `name@tag`，Python 调用 `m.id()` |
| `name`、`tag` | TEXT | 联合唯一。具体字符限制见[登记规则](registry.md) |
| `path` | TEXT | 数据目录或单个文件的路径 |
| `description_path` | TEXT | 说明文件路径，数据库不保存 Markdown 正文 |
| `script_path` | TEXT | 生成脚本或脚本目录，在登记时必须存在 |
| `owner` | TEXT | 系统用户名，可附加 `$昵称`。不参与 ACL 鉴权 |
| `script_hash` | TEXT? | 登记时脚本文件的 BLAKE3 十六进制摘要，目录或旧记录可能为空 |
| `script_commit` | TEXT? | 调用者声明的提交号，不自动探测 |
| `extra_json` | TEXT | JSON 对象，默认为 `{}`，对应 `m.extra` |

### 哈希、统计与时间

| SQL 列 | SQLite 类型 | 含义与规则 |
| --- | --- | --- |
| `hash` | TEXT | 登记基线的 64 位十六进制根摘要。校验失败不会覆盖它 |
| `merkle_version` | INTEGER | 1 表示待重算。2 是默认规则，文件以 BLAKE3 参与根哈希。3 用于[按文件清单登记](manifests.md#file-list)的数据集，文件以 SHA-256 参与根哈希 |
| `sha256_enabled` | INTEGER | 0 关闭、1 开启。控制登记和更新基线时是否同步计算普通文件 SHA-256，原有记录默认 0 |
| `file_count` | INTEGER? | 普通文件与指向文件的符号链接总数，按路径计数。空目录为 0，未知为 NULL |
| `total_bytes` | INTEGER? | 与 `file_count` 同范围的逻辑字节数总和，不代表磁盘实际分配空间 |
| `created_at` | INTEGER? | 最初登记的 UTC Unix 秒，覆盖时保留，旧登记可能未知 |
| `content_updated_at` | INTEGER? | 基线或数据位置更新的 Unix 纳秒时间戳。标注写入不会改变它，校验和更新可与标注并行 |
| `updated_at` | INTEGER? | 登记、更新基线、迁移路径、覆盖、修改扩展字段时写入的 UTC Unix 秒 |

### 校验结果与活动

| SQL 列 | SQLite 类型 | 含义与规则 |
| --- | --- | --- |
| `last_verified_at` | INTEGER? | 上次保存校验结果或成功更新基线的 UTC Unix 秒 |
| `last_verify_status` | TEXT? | `healthy`、`broken` 或 `broken_deps`。尚未校验时为空 |
| `last_verify_mode` | TEXT? | `quick` 或 `full`，记录实际使用的模式 |
| `busy_status` | TEXT? | `reading`、`creating`、`modifying`、`deleting`、`registering`、`verifying`。空闲通常存 NULL，Python 映射为 `BusyStatus.Free` |
| `busy_owner` | TEXT? | 占用者，格式为 `用户名@主机:进程号` |
| `busy_since` | INTEGER? | 占用开始的 UTC Unix 秒。恢复 Free 时清空占用者和时间 |

登记成功后有 `hash`，但三个 `last_verify_*` 相关字段仍可能为空。只有最近一次结果会被保存。表中没有历史序列，也没有记录当时使用的是自身校验还是深度校验。需要审计轨迹时，请另外归档任务 ID、校验范围和返回结果。

## files · 逐条目清单

主键是 `(dataset_id, rel_path)`。表采用 `WITHOUT ROWID`。目录根自身不单独占一行，单文件登记的路径为 `.`。`list_files` 返回[FileRow](reference/types.md#pydsf.FileRow) 列表，包含子目录与符号链接。

| SQL 列 | SQLite 类型 | Python 映射 |
| --- | --- | --- |
| `dataset_id` | TEXT | 所属 ID，由 `list_files(id)` 的参数确定 |
| `rel_path` | BLOB | 原始 Unix 路径字节，`row.rel_path` 为 `pathlib.Path` |
| `entry_type` | INTEGER | 0 → `file`，1 → `dir`，2 → `symlink` |
| `size` | INTEGER | 字节数，目录为 0；符号链接使用目标信息 |
| `link_dir` | INTEGER | 1 表示指向目录的符号链接，其他条目为 0 |
| `mtime_ns` | INTEGER | UTC Unix **纳秒**。不要直接当成秒时间戳 |
| `content_hash` | BLOB | 参与根哈希的 32 字节摘要，Python 返回 64 位十六进制字符串。`merkle_version` 为 2 时是 BLAKE3，为 3 时是 SHA-256 |
| `sha256` | BLOB? | [普通文件的 SHA-256](manifests.md#sha256)，32 字节。`row.sha256` 为 64 个小写十六进制字符或 `None`。`merkle_version` 为 2 时不参与根哈希，为 3 时与 `content_hash` 相同 |
| `digest_origin` | TEXT? | `provided` 表示摘要由登记方给出且未读取内容，`measured` 表示由 DSF 读取计算或已通过完整校验。`merkle_version` 为 2 时为 `NULL` |
| `digest_source` | TEXT? | 登记方填写的摘要来源说明，原样保存 |
| `extra_json` | TEXT? | 文件扩展对象，缺省读为 `row.extra == {}` |

`COUNT(*)` 统计所有行，可能大于 `file_count`。只核对普通文件时需限制 `entry_type = 0`。子路径可以包含非 UTF-8 字节。文本报告对无法解码的路径以 `%XX` 显示每个字节；写回扩展信息优先直接使用 `FileRow.rel_path`。

## dataset_deps · 依赖边

| SQL 列 | 含义 | 对应示例 |
| --- | --- | --- |
| `child_id`，TEXT | 使用其他数据的派生集 | `clean@v1` |
| `parent_id`，TEXT | 被依赖的输入 | `raw@v1` |

复合主键 `(child_id, parent_id)` 防止同一条边重复。`idx_deps_parent` 支持反向查询。`MetaData.dependencies` 由这张表汇总，包含直接上游。依赖图 JSON 中的 `source` 对应 child，`target` 对应 parent。工作台的流向箭头则从输入指向派生集。

## hash_checkpoints · 中断续跑

登记或更新时，已经算完的普通文件按 `dataset_id`、根路径 `root` 和相对路径 `rel_path` 暂存。重跑时核对 `size`、`mtime_ns` 和 `ctime_ns`，匹配后可复用 `content_hash` 与可选的 `sha256`。需要 SHA-256 但没有相应摘要时会重读。完整校验不使用这些记录。

此表独立于已提交的基线。首次登记中断时可以有续跑记录而没有 `datasets` 行。提交成功或删除登记时清理对应记录。

## 只读检查实际数据库

在[临时环境](examples/index.md)中执行。连接显式使用 `mode=ro`，不会触发 DSF 的自动迁移。业务写入请使用服务 API。

```pycon
>>> import sqlite3
>>> db = sqlite3.connect(demo.db.as_uri() + "?mode=ro", uri=True)
>>> db.execute("PRAGMA user_version").fetchone()
(12,)
>>> db.execute("SELECT child_id, parent_id FROM dataset_deps").fetchall()
[('clean@v1', 'raw@v1')]
>>> sql = """
... SELECT d.id, d.file_count, COUNT(f.rel_path), COALESCE(SUM(f.size), 0)
... FROM datasets AS d LEFT JOIN files AS f
... ON d.id = f.dataset_id AND f.entry_type != 1 AND f.link_dir = 0
... GROUP BY d.id ORDER BY d.id
... """
>>> db.execute(sql).fetchall()
[('clean@v1', 1, 1, 11), ('raw@v1', 1, 1, 11)]
>>> db.close()
```

两行的第二列和第三列一致，表示登记计数和参与统计的文件行数相符。最后的 11 是字节数。此查询只说明库内记录一致；确认磁盘仍与基线一致还需[执行校验](verification.md)。

## Merkle v2 计算规则

1. 普通文件对所有原始字节计算 BLAKE3。文件改名不改变这一级摘要。
2. 符号链接跟随目标，取所指文件或目录子树的哈希。遇到断链、循环或读取错误会返回错误。
3. 目录以字节串 `dsf-merkle-v2\0` 开头，末尾为一个零字节。直接子项按原始名称字节升序排列。依次追加每个子项的 1 字节类型、8 字节小端无符号名称长度、名称字节和 32 字节子哈希，再对整体计算 BLAKE3。空目录只含前缀。
4. 根的摘要作为登记基线。大小、修改时间、扩展字段和独立的脚本信息不参与上述拼接。若脚本位于登记的目录树内，它也会作为普通文件参与计算。

[快速开始的固定样例](start.md)中，唯一文件名为 `a`，内容为 `abc`，无换行。

```text
文件  6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85
目录  e969128b11bd23b7408f7694eda0f006fdabcfa4f665b022f18c581e7f157960
```

需要独立复核文件时，用 `b3sum data/a` 对照第一行。目录根需要按上述编码规则计算。
