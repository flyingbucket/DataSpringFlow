# 校验与故障排查

一次检查有两个独立选择。**范围**决定是否检查上游，**模式**决定要不要重读所有文件内容。

| 目的 | Python | CLI |
| --- | --- | --- |
| 仅读历史结果 | `query_meta(id)` | `dsf query ID` |
| 完整检查自身 | `verify_self(id)` | `dsf verify ID` |
| 快速检查自身 | `verify_self(id, mode="quick")` | `dsf verify ID --quick` |
| 完整检查依赖树 | `verify_deep(id)` | `dsf verify ID --level deep` |
| 快速检查依赖树 | `verify_deep(id, mode="quick")` | `dsf verify ID --level deep --quick` |
| 接受新内容 | `update_merkle(id)` | `dsf update ID` |

`dsf query ID` 默认只查登记。为兼容旧脚本，未显式选择范围时加 `--quick` 或 `--show-diff` 仍会触发自身校验。`dsf verify ID` 与 Python 校验方法默认 Full，工作台默认只允许 Quick。不要用 `update` 排查疑似损坏，它会接受当前内容。

完整校验始终重新读取内容。登记和更新支持[重试与中断续跑](cli.md#batch)。校验或更新期间可以用 `set-extra` 和 `set-file-extra` 写标注，提交时会保留最新标注。

## Quick 会读哪些文件

Quick 仍需遍历目录并读取元数据。只有相对路径、普通文件类型、大小和纳秒修改时间均与清单一致，且修改时间距现在至少两秒时，才能复用摘要。新增、改名、近期修改、时间在未来的文件会被重读。符号链接条目本身不走普通文件缓存。

**保留时间戳的等长修改可能漏检**。异地复制、归档交接和关键训练前建议 Full。参见[可复现的漏检实验](examples/quick.md)。

### 并发度和进度

配置文件可写入以下片段。保留原来的 `backend` 段。

```yaml
hash:
  max_parallel_files: 2
```

默认值取可用 CPU 数与 8 的较小值。文件按大小降序分给累计字节数最少的读取线程，最终按路径排序。`--jobs N` 或 Python 的 `jobs=N` 适合临时降低 NAS 压力。每个并发读取的文件最多分配 16 MiB 读缓冲，目录扫描、清单和线程另占内存。深度校验每进入一个新数据集，计数重新开始。

在[示例环境](examples/index.md)中对同一份数据执行两种模式。

```pycon
>>> def measure(mode):
...     events = []
...     result = svc.verify_self("raw@v1", mode=mode, jobs=1,
...                              progress=events.append)
...     last = events[-1]
...     return result.mode, last["completed_bytes"], last["bytes_read"]
>>> measure("quick"), measure("full")
(('quick', 11, 0), ('full', 11, 11))
```

两次都处理了 11 字节，只有 Full 读取了全部内容。生产回调应只保留最新计数或按时间采样。CLI 将进度写入标准错误，非交互环境约每 30 秒输出一次，并报告起止进度。

## 读懂返回状态

| Python 结果 | 如何解释 | 下一步 |
| --- | --- | --- |
| `Healthy` | 本次检查范围与基线一致 | 确认范围和模式满足本次任务要求 |
| `Broken` | 目标自身不一致，即便上游也有异常 | 开启 `show_diff=True`，定位文件 |
| `BrokenDeps` | 自身匹配，至少一个上游未通过 | 查依赖图，逐一检查异常节点 |
| `Unverified` | 当前没有可用的历史结果 | 主动校验，旧登记先检查规则版本 |
| `Busy(...)` | 目标正在创建、修改或删除，本次跳过 | 核对占用者，不要用旧结果替代本次检查 |

`dep_status` 只列直接上游，`diff` 只描述目标自身。文件变化时请求 `--show-diff` 可见 `added`、`removed`、`modified`、`type_changed`，修改项包含路径与新旧字节数。人类可读输出每类最多 50 条，`--json` 返回完整内容。`verify` 校验通过返回 0，自身损坏返回 2，依赖损坏返回 3，占用返回 4，执行错误通常为 1。`--json` 不改变退出码。仅查询元数据成功不能证明磁盘内容健康。

## 异常和恢复

| 现象 | 优先检查 |
| --- | --- |
| `FileNotFoundError` | ID、后端、数据根是否存在，NAS 是否仍挂载在相同路径 |
| `PermissionError` 或 `OSError` | 父目录穿越权限、文件可读性、链接和扫描中途变动。修复后重验 |
| `FileExistsError` | ID 已登记。要保留旧版时换标签，谨慎使用覆盖 |
| `ValueError` | 命名、模式、依赖状态或扩展字段格式 |
| `RuntimeError` 包含 `NeedsRehash` | 按[升级指南](upgrade.md)建立新基线 |
| `RuntimeError` 包含登记变动或活动冲突 | 重新获取元数据，确认并发任务是否已经结束 |
| `NotImplementedError` | 当前仅支持本机私有和全局 SQLite 后端 |

数据无法读取时会抛出异常。历史 Healthy 可能仍显示在页面上，需核对校验时间。只读注册中心允许在原始文件可读的前提下验证，但无法保存本次结果。

## 占用不会自动过期 { #busy }

`mark_status` 是协作标记，不会拦截操作系统写入，也不提供独占锁。外部调度器应协调并发任务。一般写作业依次执行以下步骤。

1. 确认目标空闲并取得外部写入权，标记为 `Modifying` 或 `Creating`。
2. 完成写入并检查业务结果。失败时保留现场，避免在 `finally` 里无条件接受半成品。
3. 持有外部写入权期间，将标记恢复为 `Free`，然后执行 `update_merkle`。检查新基线后释放外部写入权。

占用分两类。`Reading` 和 `Verifying` 只读数据，允许校验和基线更新，但仍禁止覆盖登记。`Creating`、`Modifying`、`Deleting` 和 `Registering` 表示数据或基线正在变，会阻止基线更新，校验遇到这些状态返回占用，也不会保存新结果。

`Registering` 和 `Verifying` 由 dsf 自己标记，不需要调用方动手：

| 操作 | 期间的标记 | 说明 |
| --- | --- | --- |
| `register`，含覆盖登记 | `Registering` | 首次登记还没有基线，期间以占位记录出现，`hash` 为空 |
| `update_merkle` | `Registering` | |
| 完整校验 | `Verifying` | 快速校验不标记；对注册中心只有读权限时照常校验，不标记 |

操作结束时，不论成功还是失败，dsf 只解除自己标的那一个。数据集已经被别人占用时 dsf 不改那个标记：`Reading` 之下的校验和基线更新照常进行，面板上仍显示 `Reading`。一个数据集只有一个占用位，两个操作同时读它时只显示先到的那个。

`mark_status` 也接受这两个值。登记之后还要写文件附注或说明的上层工具，可以在 `register` 返回后标 `Registering`，写完再恢复 `Free`，这段时间里其他人不会更换基线。

遇到遗留标记，用 `dsf query ID` 查看 `busy_owner` 和 `busy_since`。联系占用者并核对主机、进程和文件完整性。确认任务已停止后运行 `dsf unlock ID`。解锁只清除标记，随后应先校验，再决定恢复旧数据还是接受变更。首次登记中途被杀留下的是占位记录。在同一台主机上重新登记时，dsf 发现留下它的进程已经不在，会直接接手并续跑；来自另一台主机的用 `dsf unlock ID` 整行删除，已经算过的摘要保留。
