# 从 v0.2.1 升级

!!! danger "在第一次打开新版之前完成备份"
    安装器、CLI、Web 服务和 Python 的 `DSFService()` 都可能打开可写库并触发自动迁移。新版无法验证旧的 Merkle 哈希。需要确认升级前内容未变时，请先用旧版完整校验。

## 1. 记录现状

用旧版 `dsf show-config` 确认库路径。列出要保留的 ID、实际数据挂载点和依赖顺序。名称含斜杠、空格或非 ASCII 字符的旧记录，需要事先规划[合法的新 ID](registry.md)和对应依赖。新版迁移会告警并保留原值，不自动改名。

停止服务和所有写入者，逐个备份私有及全局数据库。可以使用 SQLite 的在线备份接口。下面示例适用于默认私有库，需已安装 `sqlite3` 命令行工具，并在安全目录执行。

```bash
umask 077
db="${XDG_DATA_HOME:-$HOME/.local/share}/dataspringflow/dsf.db"
test -f "$db" && sqlite3 -readonly "$db" ".backup 'dsf-before-v030.db'"
sqlite3 -readonly dsf-before-v030.db 'PRAGMA integrity_check;'
```

预期完整性检查输出 `ok`。另外保存配置、说明文件和旧版 `merkle/` 快照目录。使用 WAL 的库不能只复制运行中的主数据库文件。数据库备份不会备份数据集本身。

## 2. 升级结构

全局库先由有写权限的维护者运行 `dsf migrate --global`，再让普通用户连接。每个用户运行 `dsf migrate` 检查私有库。命令会输出打开前后的版本。以 v1 测试库为例，首次执行和再次执行分别得到以下结果。

```text
Schema v1 -> v6
Schema v6 -> v6
```

旧库若没有写过 `user_version`，起点可为 v0。迁移按顺序完成，失败会回滚整个事务。只读旧库要求管理员升级，程序遇到过新的结构版本会拒绝打开。

| 结构版本 | 引入的内容 |
| --- | --- |
| v1 | 旧登记表 |
| v2 | 文件行、Merkle 版本与统计，移除快照路径列 |
| v3 | 时间、脚本来源和扩展字段 |
| v4 | 最近校验结果 |
| v5 | 独立依赖表和反向索引，移除旧依赖 JSON 列 |
| v6 | 占用者和起始时间 |

## 3. 逐个重建基线

路径、说明、依赖和原有登记仍保留。旧条目会显示 `merkle_version = 1`。验证和清单读取会提示 `NeedsRehash`。确认当前文件内容可信后，按上游到下游的顺序逐个更新。以下 ID 请替换为实际登记。

```bash
dsf query raw@v1 --level meta-only
dsf update raw@v1
dsf update clean@v1
dsf query clean@v1 --level deep --show-diff --json
```

全局条目在相应命令末尾加 `--global`。即使传入 `--quick`，旧格式首次更新也要全量读盘。这一步会把**当下的文件**确认为新基线。检查 `merkle_version = 2`、文件数量、字节总数及深度校验结果。确认后再决定是否手动清理旧快照。

## 4. 必要时回退

停止新版程序，另存升级后新增的登记和对应数据。在没有进程访问的情况下恢复配套的旧库备份、配置、说明、快照以及旧程序，避免混用新版 WAL 或共享内存附属文件。复核样例 ID 和旧版校验结果。不要手动调低 `user_version`，它不能还原已删除的列。

旧全局配置若缺少 `groups.auditor` 会沿用管理组。要切换到关闭审计，还需单独处理[既有 ACL](permissions.md)。
