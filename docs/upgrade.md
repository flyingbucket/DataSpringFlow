# 升级与备份

## 从 v0.5.4 直接升级到 v0.5.10

v0.5.4 之后的公开发布是 v0.5.10，中间五个版本的改动都包含在内，下面几节逐一说明。先停止旧客户端和服务（包括 `dsf serve`）并备份每个库，再运行 `dsf self-update --version v0.5.10`，全局安装由管理员运行 `sudo /usr/local/bin/dsf self-update --version v0.5.10`。然后逐个更新 Python 环境，见[虚拟环境安装](start.md#venv-install)。

需要处理的只有一件事：首次打开可写库会迁移到 Schema v12，v0.5.9 及更早的版本打不开，所以访问同一个库的环境要一起升级。Python 接口和命令行的已有写法不变。

## 从 v0.5.9 升级到 v0.5.10

Schema 从 v11 升到 v12。新版本第一次以可写方式打开注册中心时自动迁移，并先在数据库旁生成 `.bak-v11` 备份。迁移只替换一个触发器，不改任何登记，很快完成。

**所有环境要一起升级。** v12 的注册中心 0.5.9 及更早的版本打不开，会提示结构版本过新。升级前停掉正在运行的 `dsf`（包括 `dsf serve`）和使用 `pydsf` 的作业，换上新的 CLI，再给每个 Python 环境换上新的包（`dsf venv-install` 或 `dsf venv-install --uv`）。

这一版的变化：

- **新增占用状态 `registering` 和 `verifying`**，Python 里是 `BusyStatus.Registering` 和 `BusyStatus.Verifying`。dsf 在登记、更新基线期间自己标 `registering`，在完整校验期间标 `verifying`，结束时解除，所以这些操作现在会出现在活动面板上。细节见[占用不会自动过期](verification.md#busy)。
- **首次登记期间数据集已经可见**：它是一行 `hash` 为空、状态为 `registering` 的占位记录，出现在列表、查询和 `pydsf` 的结果里。读取方应像对待 `creating` 一样跳过它。登记完成后它变成正常登记；登记失败时它被删除。
- **登记中途被杀**会留下这行占位记录。在同一台主机上重新登记即可：dsf 发现留下它的进程已经不在，会接手并从已算过的摘要续跑。占位记录来自另一台主机时无法判断进程是否还在，同名登记会提示占用，确认后运行 `dsf unlock ID` 再登记。0.5.9 及以前这种情况不留痕迹。
- `mark_status(id, BusyStatus.Free)` 作用在占位记录上时删除它。
- 只有读权限的账号做完整校验时不标记，行为和以前相同。
- **概览页的统计卡片可以点击**：Root datasets 和 Derived datasets 相当于在下方列表里选中对应类型，再点一次恢复全部；Dependencies 打开依赖图。Total datasets 不变。

## 从 v0.5.8 升级到 v0.5.9

Schema 仍是 v11，不迁移数据库，也不生成备份。换上新的 CLI 后重启 `dsf serve`。Python 接口没有变化，命令行没有变化。

这一版只改 Web 工作台的速度，页面上看到的内容不变。注册中心很大时，0.5.8 每换一个页面要等几秒：

- **页面资源可以长期缓存**：样式、脚本和图标改从 `/assets/<标记>/…` 提供，标记由全部资源的内容算出，浏览器取过一次就不再请求；资源变了标记也变。原来的 `/assets/…` 地址仍然可用，带 `ETag`，内容没变时回答 `304`。
- **注册中心只在被写过之后才重新读取**：服务进程保留上一次读到的全部登记，每个请求先问数据库有没有被写过（SQLite 的 `data_version`，任何进程的写入都算），没有就直接用。所以登记、校验、占用状态的变化仍然在下一个请求就能看到。
- **工作台页面一次请求带齐**：`/workspace?id=…` 的页面里已经有详情、下游引用、上次校验的依赖图和导航栏的占用数，不再逐个另外请求。在侧栏里换数据集仍然只换详情部分。

查询页改用 `GET /api/query?q=<查询文本>` 执行查询：查询只读注册中心，而只放行 `GET` 的网关会把 0.5.7 起使用的 `POST` 拒绝为 405。回答带 `Cache-Control: no-store`。`POST /api/query` 仍然可用，页面只在查询文本长到放不进地址（编码后超过约 6000 个字符）时才用它；这样的查询在只放行 `GET` 的入口上无法执行，页面会说明原因。`POST /api/verify` 不变：校验会写入结果并占用数据集，不能由一个链接触发。

接口的变化：`/ui/referrers` 和 `/api/activity` 不再提供，它们只供旧页面使用，内容已经并入页面；`/api/referrers`、`/api/dependencies`、`/ui/activity` 不变。升级时还开着的旧页面刷新一次即可。

## 从 v0.5.7 升级到 v0.5.8

Schema 仍是 v11，不迁移数据库，也不生成备份。换上新的 CLI 后重启 `dsf serve`。Python 接口没有变化。

v0.5.7 的查询页里，条件行为字段列出候选取值时占用了唯一的查询名额：选完字段马上点 **Run**，查询会被拒绝并提示“Another query is running”。这一版让候选取值走自己的接口和名额，不再影响查询。

## 从 v0.5.6 升级到 v0.5.7

Schema 仍是 v11，不迁移数据库，也不生成备份。换上新的 CLI 后重启 `dsf serve`。Python 接口没有变化。

- **查询文本**：`dsf collect --expr '查询文本'` 直接执行[用算子写的查询](query.md#expr)，`--plan` 只打印解析结果。文本由 `dsf` 自己解析，不运行 Python，所以只认算子、字面量、常量运算、`date`、带时区的 `datetime`、`timedelta` 和先赋值再使用的名字；其余写法会被拒绝并指出行和列。
- **工作台的查询页** `/query`：查询框接受同样的文本，结果显示前 200 行和总行数。同一时间只执行一条查询，运行超过 20 秒会被中止。上方的条件行可以按“字段、比较方式、值”拼出查询文本。
- **搜索框联想**：概览和工作台的搜索框会在下方列出正在输入的词的候选：包含它的数据集 ID、附加字段的键、`键:` 之后该键的取值和数量，查不到时给出相近的拼写。用方向键和回车或鼠标选择，Esc 关闭。
- 导航栏多了 **Query**，各入口的间距收紧了。

调试构建的 `dsf serve` 不内嵌页面资源，离开构建它的环境后页面没有样式和脚本；本机试用页面请用发布构建。

## 从 v0.5.5 升级到 v0.5.6

Schema 仍是 v11，不迁移数据库，也不生成备份。换上新的 CLI 后重启 `dsf serve`，Python 接口没有变化。

v0.5.5 的工作台页面脚本有一处重复声明，浏览器拒绝加载整个脚本：搜索框输入后列表不变，**Show more** 和主题切换也不起作用。这一版修复它，并在导航栏加了 **More docs** 入口，通向 `/docs/x/` 下其他包的手册（v0.5.5 里只能直接输入地址）。用过 v0.5.5 的请升级；浏览器若还显示旧行为，强制刷新一次页面。Python 包和命令行的其他部分在两个版本里相同。

## 从 v0.5.4 升级到 v0.5.5

Schema 仍是 v11，不迁移数据库，也不生成备份。换上新的 CLI 后重启 `dsf serve`，Python 接口没有变化。

这一版只改 Web 工作台：

- 搜索框除了名称和所有者，还查说明文件和附加字段；写 `键:值` 只匹配附加字段里的那一项。第一次搜索要读一遍全部说明文件，之后只重读改动过的。服务进程会多占内存来保存这些文本，占用量随说明文件的总量增长。
- 列表上的占用标记按操作种类着色，并带占用者和开始时间；导航栏多了 **Activity** 入口，列出正在占用数据集的操作。
- 别的包可以把自己的手册放到数据目录的 `docs.d/<名字>/` 下，在 `/docs/x/<名字>/` 打开。升级不会动这个目录。

## 从 v0.5.0 直接升级到 v0.5.4

v0.5.0 之后的公开发布是 v0.5.4，中间三个版本的改动都包含在内，下面几节逐一说明。先停止旧客户端和服务并备份每个库，再运行 `dsf self-update --version v0.5.4`，全局安装由管理员运行 `sudo /usr/local/bin/dsf self-update --version v0.5.4`。然后逐个更新 Python 环境，见[虚拟环境安装](start.md#venv-install)。

需要处理的有两件事：首次打开可写库会迁移到 Schema v11，v0.5.0 之后打不开；旧的查询写法已删除，已保存的视图要重新创建。

## 从 v0.5.3 升级到 v0.5.4

Schema 仍是 v11，不迁移数据库，也不生成备份。换上新的 CLI 后重启 `dsf serve`，Python 接口没有变化。

这一版让 `dsf serve` 在 `/docs/` 下提供用户手册和 API 参考，导航栏多了 **Docs** 入口。手册随安装包一起放到数据目录的 `docs/` 下：全局安装是 `/var/lib/dataspringflow/docs`，个人安装是 `~/.local/share/dataspringflow/docs`。安装包里没有手册时，`/docs/` 会说明如何补上，其余页面不受影响。

## 从 v0.5.2 升级到 v0.5.3

Schema 仍是 v11，不迁移数据库，也不生成备份。换上新的 CLI 后重启 `dsf serve` 即可，Python 接口没有变化。

这一版只改 Web 工作台，让它在上万个数据集的注册中心里仍然可用：概览和工作台的列表每次只取一页，搜索交给服务端；依赖图可以按一个已保存的视图把数据集合并成分组节点。

## 从 v0.5.1 升级到 v0.5.2

Schema 仍是 v11，不迁移数据库，也不生成备份。CLI、Web 服务和 Python 包需要一起换成 v0.5.2。

这一版用[查询算子](query.md)取代了字符串条件，旧写法已删除，没有兼容层：

| v0.5.1 | v0.5.2 |
| --- | --- |
| `dsf list --where …`、`svc.find([...])` | `svc.datasets().filter(...)`，命令行用 `dsf collect` |
| `dsf files --where … --file-where …`、`svc.find_files(...)` | `svc.files().filter(...)`，数据集的列写作 `dataset.名称` |
| `dsf list --group-by …`、`svc.group([...])` | `svc.datasets().group_by(...).agg(...)` |
| `dsf view create NAME --group-by … --where … --scope …` | `dsf view create --file F`，或 `svc.view_create(名称, 查询)` |
| `extra.a = x`、`^=`、`exists`、`missing`、`in (…)` | `col("extra.a") == "x"`、`.starts_with()`、`~….is_null()`、`.is_null()`、`.is_in([…])` |
| `months(X, Y)` 作分组键 | `with_columns(month=date_range(X, Y, "month")).explode("month")` |
| `year(X)`、`month(X)`、`day(X)` | `date_trunc("year" \| "month" \| "day", X)` |
| `overlaps(A, B, C, D)` | `(to_timestamp(A) < D) & (to_timestamp(B) > C)` |
| 数组字段自动按元素匹配 | `.contains(值)`，或先 `explode` |

有三处行为不同：

- **值有类型。** 数字 `7` 和文本 `"7"` 不再相等，比较大小不再自动猜测是时间还是数字。日期请统一写成 ISO 8601 文本，或用 `to_timestamp` 换算。
- **聚合不自动去重。** `sum` 按行相加，一条登记展开成几行就加几次，需要时写 `unique()`。视图面板上每一组的数据集数、文件数和字节数仍按登记去重，与以前一致。
- **文件查询包含符号链接。** 只要普通文件时加上 `col("entry_type") == "file"`。

v0.5.1 保存的视图无法读取：`view list` 会跳过它们并在日志里给出名称，`view show` 会提示重新创建。请用 `dsf view delete 名称` 删除后按新写法创建。

## 从 v0.5.0 升级到 v0.5.1

`files` 表增加 `digest_origin` 和 `digest_source` 两列，用于[按文件清单登记](manifests.md#file-list)。首次打开可写库会自动生成 `dsf.db.bak-v10` 并迁移，也可以主动执行 `dsf migrate`。已有登记、文件摘要、依赖、视图和规范不变，无需重算哈希，已有文件行的两列为空。

v0.5.0 无法打开 v11。共享库请协调所有读写者，CLI、Web 服务和 Python 包使用同一份新代码。回退方法与下一节相同，恢复的是 v10 备份。

## 从 v0.4.x 升级到 v0.5.0

**v0.5.0 将 Schema 从 v9 升级到 v10。** 先停止旧客户端和服务，对每个库单独备份。共享库应协调所有读写者，CLI、Web 服务和 Python 包需使用同一份新代码。使用官方个人安装包时运行 `dsf self-update --version v0.5.0`，全局安装由管理员运行 `sudo /usr/local/bin/dsf self-update --version v0.5.0`。自更新会跳过初始化。请在打开注册中心前，逐个激活 Python 环境并运行 `dsf venv-install` 或 `dsf venv-install --uv`。

首次打开可写库会自动生成同目录的 `dsf.db.bak-v9` 并迁移。也可以主动执行 `dsf migrate`，管理员对全局库执行 `dsf migrate --global`。重复执行输出 `Schema v10 -> v10`，不重建备份。只读用户需等待管理员完成升级。新增的两张[规范表](schema.md)初始为空，原有登记、文件摘要、依赖和视图不变，无需重算哈希。

若旧登记曾把 `meta_schema` 用作自定义键，升级后先运行 `dsf profile check --json`。补装引用的规范或修正声明后再更新这些登记。迁移本身不改写此键。

v0.4.1 无法打开 v10。回退前停止所有访问，用 SQLite 备份接口另存当前库，确认 v9 备份通过 `PRAGMA integrity_check`，再将备份恢复到独立路径，配套切换旧 CLI、Python 包与配置。单独恢复程序无法降级数据库。v9 备份不含升级后的写入，说明文件需另外备份。

## 从 v0.4.0 升级到 v0.4.1

两个版本均使用 Schema v9。已迁移的库无需运行 `dsf migrate`。原来的视图定义可以直接用新版卡片浏览。

使用官方个人安装器的用户可运行 `dsf self-update --version v0.4.1`。全局安装由管理员运行 `sudo /usr/local/bin/dsf self-update --version v0.4.1`。更新前请结束正在运行的任务和工作台，更新后重新启动 `dsf serve`。

每个 Python 项目需单独激活环境，执行 `dsf venv-install`，或在 uv 项目中执行 `dsf venv-install --uv`。前者只安装包，后者同时更新依赖与锁文件。详见[虚拟环境安装](start.md#venv-install)。

## 从 v0.3.1 升级到 v0.4.x

v0.3.1 使用 Schema v8。v0.4.x 首次打开旧版可写库时会先通过 SQLite 备份接口保存当前状态，再自动升级到 v9，已有登记和校验结果保留。备份位于数据库同目录，默认文件名为 `dsf.db.bak-v8`，只保留最近一份自动备份。备份失败会阻止升级。请另行保留长期备份并协调读写客户端升级。

默认安装器在全局安装时运行 `dsf init --global`，在个人安装时运行 `dsf init`，自动迁移对应的库。已完成初始化时无需再执行迁移。若使用 `--no-init`，可在安排好维护窗口后由管理员执行 `dsf migrate --global`，各用户执行 `dsf migrate`。已升级的库会输出 `Schema v9 -> v9`。

[自更新](self-update.md) 跳过初始化，允许先更新虚拟环境。v0.3.1 本身没有自更新命令。

## 从 v0.3.0 升级到 v0.3.1

先停止旧版写入，按下文方法用新的备份文件名保存数据库，再统一升级共享库的读写客户端。v0.3.1 首次打开可写的 v6 或 v7 库时会自动迁移到 v8。即使不启用 SHA-256 也会迁移。旧程序会拒绝打开 v8 库，只读账户需要等维护者完成升级。

`dsf migrate` 首次输出 `Schema v6 -> v8`，重复执行输出 `Schema v8 -> v8`。已有 Merkle v2 基线、校验结果和扩展字段保留，无需重读数据。原有登记默认关闭 SHA-256，文件摘要列为空。若要对旧数据补算，优先用新标签[登记并核对](manifests.md#sha256)。覆盖原登记会重建文件行和扩展字段。

旧登记的相对路径不会自动改写。先核对原工作目录，再用 [`relocate`](cli.md#relocate) 指向数据的绝对路径。升级自动化脚本时，请用 `dsf verify ID` 主动校验，并处理[新的退出码](verification.md)。

若需回退，停止新版服务，单独备份升级后新增的数据，恢复 v6 备份及配套配置，再启动旧版。备份之后的写入需另外处理。

## 从 v0.2.1 升级到 v0.3.1

!!! danger "在第一次打开新版之前完成备份"
    安装器、CLI、Web 服务和 Python 的 `DSFService()` 都可能打开可写库并触发自动迁移。新版无法验证旧的 Merkle 哈希。需要确认升级前内容未变时，请先用旧版完整校验。

### 1. 记录现状

用旧版 `dsf show-config` 确认库路径。列出要保留的 ID、实际数据挂载点和依赖顺序。名称含斜杠、空格或非 ASCII 字符的旧记录，需要事先规划[合法的新 ID](registry.md)和对应依赖。新版迁移会告警并保留原值，不自动改名。

停止服务和所有写入者，逐个备份私有及全局数据库。可以使用 SQLite 的在线备份接口。下面示例适用于默认私有库，需已安装 `sqlite3` 命令行工具，并在安全目录执行。

```bash
umask 077
db="${XDG_DATA_HOME:-$HOME/.local/share}/dataspringflow/dsf.db"
test -f "$db" && sqlite3 -readonly "$db" ".backup 'dsf-before-v031.db'"
sqlite3 -readonly dsf-before-v031.db 'PRAGMA integrity_check;'
```

预期完整性检查输出 `ok`。另外保存配置、说明文件和旧版 `merkle/` 快照目录。使用 WAL 的库不能只复制运行中的主数据库文件。数据库备份不会备份数据集本身。

### 2. 升级结构

全局库先由有写权限的维护者运行 `dsf migrate --global`，再让普通用户连接。每个用户运行 `dsf migrate` 检查私有库。命令会输出打开前后的版本。以 v1 测试库为例，首次执行和再次执行分别得到以下结果。

```text
Schema v1 -> v8
Schema v8 -> v8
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
| v7 | 逐文件实测 SHA-256 和数据集开关 |
| v8 | 内容更新时间、目录链接标记、哈希续跑记录及链接统计修正 |

### 3. 逐个重建基线

路径、说明、依赖和原有登记仍保留。旧条目会显示 `merkle_version = 1`。验证和清单读取会提示 `NeedsRehash`。确认当前文件内容可信后，按上游到下游的顺序逐个更新。以下 ID 请替换为实际登记。

```bash
dsf query raw@v1 --level meta-only
dsf update raw@v1
dsf update clean@v1
dsf verify clean@v1 --level deep --show-diff --json
```

全局条目在相应命令末尾加 `--global`。即使传入 `--quick`，旧格式首次更新也要全量读盘。这一步会把**当下的文件**确认为新基线。检查 `merkle_version = 2`、文件数量、字节总数及深度校验结果。确认后再决定是否手动清理旧快照。

### 4. 必要时回退

停止新版程序，另存升级后新增的登记和对应数据。在没有进程访问的情况下恢复配套的旧库备份、配置、说明、快照以及旧程序，避免混用新版 WAL 或共享内存附属文件。复核样例 ID 和旧版校验结果。不要手动调低 `user_version`，它不能还原已删除的列。

旧全局配置若缺少 `groups.auditor` 会沿用管理组。要切换到关闭审计，还需单独处理[既有 ACL](permissions.md)。
