# DataSpringFlow

[用户手册](https://flyingbucket.github.io/DataSpringFlow/) · [元数据 Schema](https://flyingbucket.github.io/DataSpringFlow/schema/) · [权限模型](https://flyingbucket.github.io/DataSpringFlow/permissions/) · [Python API](https://flyingbucket.github.io/DataSpringFlow/api/) · [可运行示例](https://flyingbucket.github.io/DataSpringFlow/examples/)

DataSpringFlow 是一款面向深度学习研究场景的**轻量级、非侵入式**数据集元数据管理工具。

我们将原始数据集比作泉眼 (Spring)，将数据集的派生演进比作水流 (Flow)。本项目对单个数据集构建**merkle哈希树**进行一致性校验，并将数据集之间错综复杂的依赖和派生关系抽象为**有向无环图**(DAG)，DataSpringFlow 帮助您在多阶段数据处理流程中稳定管理数据集的版本与依赖。

---

## v0.5.7 新功能

v0.5.8 修复 v0.5.7 里条件行取候选值时会挡住查询的问题，其余内容相同。

v0.5.9 让工作台在大注册中心上快起来：页面资源可以被浏览器长期缓存，注册中心只在被写过之后才重新读取，工作台页面一次请求就带齐详情。功能没有变化。

v0.5.10 让 dsf 自己的耗时操作出现在活动面板上：登记和更新基线期间标为 `registering`，完整校验期间标为 `verifying`，结束时自动解除。Schema 升到 v12，所有环境里的 CLI 和 `pydsf` 要一起升级，参阅[升级与备份](docs/upgrade.md)。

- **不用 Python 也能写查询**：`dsf collect --expr 'svc.datasets().filter(col("extra.source") == "lab").group_by("owner").agg(n=count())'` 直接执行[用算子写的查询文本](docs/query.md#expr)。文本由 `dsf` 解析成同一种查询，不会执行其中的代码；能写的是算子、字面量、常量运算和日期，其余写法请在 Python 里运行。
- **工作台的查询页**：`/query` 的查询框接受同样的文本，上方可以用条件行拼出查询，结果显示前 200 行。
- **搜索框联想**：输入时在下方列出数据集 ID、附加字段的键和取值、相近的拼写。
- 从 v0.5.6 升级无需迁移，参阅[升级与备份](docs/upgrade.md)。

## v0.5.5 新功能

v0.5.6 修复 v0.5.5 里工作台页面脚本不运行的问题（搜索、**Show more** 和主题切换不起作用），其余内容相同。

- **按说明和附加字段搜索**：工作台的搜索框除了名称和所有者，还查说明文件和附加字段。多个词都要命中，顺序不限，不分大小写；写 `venue:XNAS` 这样的 `键:值` 只匹配附加字段里的那一项。照原样查不到时，四个字母以上的英文词允许一两处拼写错误。
- **占用标记和活动面板**：被占用的数据集在概览和侧栏带一个按操作种类着色的标记，悬停可见占用者和开始时间。`/activity` 列出正在进行的读取、创建、修改和删除，每几秒刷新一次，占用超过 12 小时的会标出，导航栏显示当前数量。
- **其他包的手册**：数据目录的 `docs.d/<名字>/` 在 `/docs/x/<名字>/` 下提供，`/docs/x/` 列出已安装的。升级 `dsf` 不会动 `docs.d/`。
- 从 v0.5.4 升级无需迁移，Schema 仍是 v11，参阅[升级与备份](docs/upgrade.md)。

## v0.5.4 新功能

- **手册随服务提供**：`dsf serve` 在 `/docs/` 下提供用户手册、Python API 和 Rust API 参考，导航栏有 **Docs** 入口。内容随安装包放在数据目录的 `docs/` 下，与运行中的版本一致，页面不向外部网站发请求。`dsf serve --docs DIR` 可改用另一个 `mkdocs build` 的输出目录。
- **大注册中心下的工作台**（v0.5.3）：概览和工作台的数据集列表每次只显示 60 个，搜索和筛选交给服务端，页面大小不再随登记数量增长。
- **按视图分组的依赖图**（v0.5.3）：在 `/graph` 选一个已保存的[视图](docs/views.md)，每个节点是该视图的一个分组，连线是两组成员之间直接依赖的条数；双击分组进入下一层，最后一层显示数据集本身。一张图最多 300 个节点。
- **查询算子**（v0.5.2）：`svc.datasets()` 和 `svc.files()` 用链式[算子查询登记与文件](docs/query.md)，命令行对应 `dsf collect`。查询可以保存为[视图](docs/views.md)。
- **按文件清单登记**（v0.5.1）：`dsf register --files` 采用清单里已有的 SHA-256，[不重读文件](docs/manifests.md#file-list)。

**兼容性提醒**　从 v0.5.0 升级时，首次打开可写库会备份并迁移到 Schema v11，v0.5.0 及更早的版本无法打开升级后的库。`dsf list --where`、`dsf files`、`svc.find` 等旧查询写法已删除，v0.5.0 保存的视图需要重新创建。对应写法见[升级与备份](docs/upgrade.md)。

## v0.5.0 新功能

文件附加字段可用 `--merge` 合并。`dsf profile` 支持[版本化 JSON Schema、前缀规则和说明模板](docs/profiles.md)，规范与视图都可从目录导入。

**兼容性提醒**　v0.5.0 首次打开可写库会备份并迁移到 Schema v10。v0.4.1 无法打开升级后的库。请同步升级共享库的 CLI 和 Python 环境，参阅[升级与备份](docs/upgrade.md)。

## v0.4.1 新功能

- [Views 工作台](docs/views.md#web-views) 以卡片汇总各视图的容量、成员和校验情况。点击卡片直接搜索成员，或按分组逐步缩小范围。
- [虚拟环境安装](docs/start.md#venv-install) 支持 `dsf venv-install` 和 `dsf venv-install --uv`。前者使用 pip，后者执行 `uv add` 并更新项目依赖。
- [程序自更新](docs/self-update.md) 通过 `dsf self-update --check` 检查版本，`dsf self-update` 核对签名和 SHA-256 后安装。首次使用仍需手工安装带可信公钥的版本。发布者使用仓库外的签名密钥。
- 从 v0.4.0 升级无需迁移，仍使用 Schema v9。首次打开旧版可写库时，先用 SQLite 备份再迁移。自动备份只保留最近一份。共享库请协调升级，已发布的 v0.3.1 无法打开 v9。

## 项目简介

### 功能特性

在各类研究任务中，原始数据集往往会经过多次加工，形成多个派生版本（如清洗版、特化版或与其他数据集混合、筛选所得的新数据集）。这些数据集之间天然存在"从上游派生到下游"的依赖关系。

DataSpringFlow 把这种关系显式建模为 **DAG（有向无环图）**，并围绕 DAG 提供以下核心能力：

1. **元数据统一注册**：使用 `name@tag` 唯一标识数据集，支持注册、查询、列出、删除元数据
2. **依赖关系追踪**：在注册时声明 `dependencies`，自动构建数据集间的派生关系图
3. **哈希一致性校验**：
   - 自身校验（`verify_self`）：校验单个数据集内容是否与登记状态一致
   - 深度校验（`verify_deep`）：沿依赖链深度校验整个子图的健康状态
4. **引用检查**：检查某数据集是否被其他数据集引用，防止误删
5. **Merkle 树支撑**：用于一致性校验结果的底层数据结构
6. **多后端架构**：支持用户私有后端和全局公有后端的堆叠视图
7. **Web UI 界面**：提供可视化的数据集浏览、详情查看和依赖拓扑图展示

### 技术特点

- **Rust + Python 混合架构**：核心逻辑用 Rust 实现，通过 PyO3 暴露 Python 接口,零python依赖，不会污染您的虚拟环境。
- **SQLite 后端**：轻量级数据库存储，无常驻进程，不额外占用服务器资源。
- **BLAKE3 哈希**：高性能加密哈希算法用于数据一致性校验
- **HTMX + vis-network 前端**：现代轻量级 Web 技术栈，无需复杂前端框架
- **跨后端查询**：支持同时查询私有和全局后端的数据集信息

---

## 从 v0.3.x 升级

运行安装器前，请[备份各注册中心](docs/upgrade.md)。v0.5.10 首次打开可写库会自动备份并从 Schema v6–v11 升级至 v12，已有 Merkle v2 基线无需重算。请统一升级访问同一数据库的客户端。脚本中需要实际校验时，改用 `dsf verify ID` 并检查退出码。

## 从 v0.2.1 升级前必读

**首次打开可写注册中心会自动升级数据库。新版无法核对旧哈希。** 这里的打开包括启动工作台和创建 Python 的 `DSFService` 实例。

1. 若需要证明现有数据未发生变化，先用旧版做一次完整校验。停止其他写入和服务，用 SQLite 备份功能备份每个库，同时保留配置、说明文件和旧快照。使用 WAL 时，只复制运行中的主数据库文件可能丢失已提交的数据。
2. 安装新版后运行 `dsf migrate` 查看私有库升级前后的版本。全局库由有写权限的人先运行 `dsf migrate --global`。迁移在同一个事务中完成，失败时回滚。只读旧库会给出升级提示，高于支持版本的库会被拒绝。
3. 原登记的路径、依赖、所有者和说明路径保持不变。旧登记标记为 Merkle v1，历史时间等未知字段为空。遇到 `NeedsRehash`，按上游到下游的顺序对每个旧登记执行一次 `dsf update name@tag`，全局库加 `--global`。**这一步以当前磁盘内容建立新基线**，无法用来判断升级前是否发生过损坏。
4. 用 `dsf query name@tag --level deep` 复核。新版不再读取或自动删除 `~/.local/share/dataspringflow/merkle/*.merkle.bin`，确认不需要回退后可手动清理。若需回退，停止新版进程，恢复备份的数据库、配置及旧快照，配套使用旧程序。回退前另存升级后的新增登记。

**脚本兼容性**。名称和标签各允许 1–128 个 ASCII 字母、数字、点、下划线或连字符，不能以点开头。`migrate` 会列出不符合规则的旧 ID，保留原值。请在升级前核对这些 ID 并为它们规划合法的新登记。重复注册默认报错，显式 `--overwrite` 或 `overwrite=True` 才能替换空闲登记。只更新内容基线用 `update`。

## 安装方式

### 系统要求

- Python: `>=3.9`
- Linux/Unix 系统（依赖 XDG 目录规范）
- 启用读者组或审计时需要 Linux ACL 工具（`setfacl`、`getfacl`）

*若从源码安装则另需rust工具链*

### 安装预编译版本

预编译版本基于'quay.io/pypa/manylinux_2_28_x86_64'容器编译，支持glibc 2.28及以上的各类linux系统。

从 [v0.5.10 发布页](https://github.com/flyingbucket/DataSpringFlow/releases/tag/v0.5.10) 下载安装脚本、`SHA256SUMS` 和 `SHA256SUMS.minisig`。按[安装指南](docs/start.md)核对公钥与签名，再校验安装包并赋予执行权限。

```bash
sha256sum -c SHA256SUMS && chmod +x ./dsf_installer_manylinux_2_28_x86_64.sh
```

#### 以管理员身份全局安装

脚本默认创建或复用 DSFadmin 用户组。可以向脚本传入下文的组参数。全局注册中心位于 `/var/lib/dataspringflow/dsf.db`

```bash
sudo ./dsf_installer_manylinux_2_28_x86_64.sh

```

cli工具将被安装到`/usr/local/bin/dsf`,python包wheel被放在`/var/lib/dataspringflow/py/dataspringflow*.whl`

全局安装后，普通用户运行 `dsf init` 初始化私有注册中心并连接全局库。能否访问全局登记、管理员能否查看私有登记，取决于下文的读者组和审计组配置。

#### 以普通用户身份安装

脚本将自动为该用户创建私有注册中心`~/.local/share/dataspringflow/dsf.db`

```bash
./dsf_installer_manylinux_2_28_x86_64.sh
```

cli工具将被安装到`~/.local/bin/dsf`,python包wheel被放在`~/.local/share/dataspringflow/py/dataspringflow*.whl`

仅安装私有库时，用户自行管理登记。若之后安装全局库，可重新运行 `dsf init` 添加全局配置，已有登记保留。

### 在虚拟环境中安装 pydsf

使用 v0.4.1 或更高版本的 CLI，激活 Python 3.9+ 虚拟环境，再按项目管理方式选择一条命令。

```bash
source .venv/bin/activate
dsf venv-install        # 使用当前环境的 pip
dsf venv-install --uv   # 使用 uv add，同时登记到 pyproject.toml 和 uv.lock
```

两种方式都使用本地同版本 wheel，安装后检查 `import pydsf`。uv 项目会记录 wheel 路径，详见[安装说明](docs/start.md#venv-install)。

### 从源码安装

```bash
# 克隆仓库
git clone https://github.com/flyingbucket/DataSpringFlow.git
cd DataSpringFlow

# 安装 Python 包（自动构建 Rust 扩展）
pip install -e .

cd rust 
cargo build --release # 生成dsf cli工具
```

使用`sudo dsf init --global`初始化全局注册中心，使用`dsf init`注册用户私有注册中心。

### 初始化结果说明

- 配置文件位置：
  - 用户配置：`$XDG_CONFIG_HOME/dataspringflow/config.yaml`
  - 全局配置：`/etc/dataspringflow/config.yaml`
- 数据文件：
  - 全局注册中心数据库文件:`/var/lib/dataspringflow/dsf.db`
  - 用户私有注册中心数据库文件:`$XDG_DATA_HOME/dataspringflow/dsf.db`

---

## 注册中心权限

DSF 使用 Linux 组、文件权限和 ACL。注册中心保存完整文件清单，开放注册中心可能暴露文件名、哈希和路径。访问数据文件本身仍需单独的系统权限。

| 配置 | 作用 | 默认行为 |
| --- | --- | --- |
| `groups.admin` | 写入全局库 | `DSFadmin` |
| `groups.reader` | 读取全局库，包括说明文件和清单 | 空值允许本机所有用户读取 |
| `groups.auditor` | 允许跨用户查询私有登记的引用关系 | 新安装显式设为 `null`，旧配置缺少该键时沿用管理组 |

```bash
# 全局安装示例，限制读者且关闭审计
sudo dsf init --global --admin-group dsf-maintainers --reader-group research --no-audit
# 可选，明确启用独立的审计组
sudo dsf init --global --auditor-group dsf-auditors
# 修改 /etc/dataspringflow/config.yaml 后重新应用权限
sudo dsf init --global --reapply-permissions
# 普通用户连接全局库并应用当前审计策略
dsf init
dsf referrers raw_images@v1
```

- 已有组会直接复用。`dsf grant alice --role admin` 的角色默认是 `admin`，还可选 `reader` 或 `auditor`。只有 DSF 创建并记录在 `groups.managed` 的读者组和审计组才允许通过该命令修改成员。新组权限通常需重新登录才生效。
- 未限制读者时，目录和文件权限分别为 `2775` 和 `0664`。指定读者组后改为 `2770` 和 `0660`，设置读者 ACL 及默认继承规则。重设权限会重建全局数据目录下的 ACL，自定义规则应先备份。全局配置仍为 `0644`。无权读取全局库时会提示并继续使用私有库。
- 启用审计后，每位用户运行 `dsf init` 时会看到待应用的规则。审计组获得家目录相关路径的穿越权限和 DSF 数据目录的读取权限。共享只读访问使用 SQLite DELETE 日志模式，避免只读用户需要创建 WAL 附属文件。
- 关闭审计时，`dsf init` 不修改家目录 ACL。**关闭配置不会自动移除既有授权**。原用户可运行 `dsf revoke-audit`，或用 `dsf revoke-audit --group 旧审计组名` 指定之前使用的组。切换审计组时先撤销旧组授权。
- `referrers` 查询全局 ID 时，若未启用审计或调用者没有审计权限，结果仅包括全局库和调用者的私有库，并注明“未包含其他用户的私有登记”。跨用户审计只检查标准的 `~/.local/share/dataspringflow/dsf.db` 路径，无法发现其他用户自定义的存储位置。删除全局登记前请核对检查范围。

## 用户接口使用说明

### 1. Python API

#### 获取服务实例

增删改查及标记数据状态的方法均封装在`DSFService`类中，调用其初始化方法即可自动加载用户配置并实例化相应的服务。

```python
from pydsf import DSFService, BackendAddr, DatasetStatus, BusyStatus

# 创建服务实例（自动加载配置）
svc = DSFService()
```

#### 注册数据集

```python
# 注册一个"根数据集"（无依赖）
svc.register(
    name="raw_images",
    tag="v1",
    path="/data/raw_images_v1",
    script_path="/workspace/scripts/prepare_raw.py",
    owner_nickname="myteam",      # 可选：所有者昵称
    description_path=None,         # 可选：描述文件路径
    dependencies=[],               # 可选：依赖列表
    extra={"source": "camera", "batch": 3},
    jobs=2,
    target_backend=BackendAddr.private(),  # 可选：指定后端
)

# 注册一个派生数据集（依赖 raw_images@v1）
svc.register(
    name="train_split",
    tag="v1",
    path="/data/train_split_v1",
    script_path="/workspace/scripts/make_train_split.py",
    dependencies=["raw_images@v1"],
    target_backend=BackendAddr.private(),
)
```

#### 查询元数据

```python
# 查询单个数据集
metas = svc.query_meta("train_split@v1")
for scoped_meta in metas:
    backend_addr = scoped_meta.backend  # 后端地址
    meta = scoped_meta.metadata          # 元数据对象
    print(f"ID: {meta.id()}")
    print(f"Path: {meta.path}")
    print(f"Hash: {meta.hash}")
    print(f"Dependencies: {meta.dependencies}")
```

#### 一致性校验

```python
# 校验自身一致性
res_self = svc.verify_self("train_split@v1", show_diff=True)
print(f"Status: {res_self.status}")  # Healthy, Broken, BrokenDeps, Unverified

# 深度校验（包含所有依赖）
res_deep = svc.verify_deep("train_split@v1", show_diff=True)
print(f"Dataset Status: {res_deep.status}")
print(f"Dependency Statuses: {res_deep.dep_status}")
```

#### 增量校验和文件清单

```python
dataset = "train_split@v1"
def progress(event):
    print(event["completed_files"], event["total_files"],
          event["completed_bytes"], event["total_bytes"], event["bytes_read"])

result = svc.verify_self(dataset, mode="quick", jobs=2, show_diff=True, progress=progress)
print(result.mode, result.diff)
print(svc.query_dependency_graph(dataset))  # 只读登记，可传 verify="full" 触发校验
svc.set_extra(dataset, {"split": "train"})
files = [r for r in svc.list_files(dataset) if r.entry_type == "file"]
if files:
    print(files[0].rel_path, files[0].content_hash)
    svc.set_file_extra(dataset, [{"path": str(files[0].rel_path), "extra": {"rows": 42}}])
print(svc.compare("raw_images@v1", dataset)["only_b"])
```

`register`、`update_merkle`、`verify_self` 和 `verify_deep` 都支持 `jobs` 和 `progress`。回调按数据集报告进度，`completed_bytes` 包括复用的字节，`bytes_read` 仅计入实际读取。仅 `register` 使用 `deps_check` 控制上游校验强度，其余三个方法用 `mode` 选择校验模式。

#### 引用检查与删除

```python
# 检查是否被其他数据集引用
referrers, warning = svc.reference_report("raw_images@v1")
if warning:
    print(warning)
print(f"Referenced by: {referrers}")

# 删除元数据（不删除实际数据）
svc.delete_metadata("train_split@v1", force=False)  # force=True 强制删除
```

#### 列出所有数据集

```python
all_metas = svc.list_all_metadata()
for scoped_meta in all_metas:
    backend, meta = scoped_meta.backend, scoped_meta.metadata
    print(f"[{backend}] {meta.id()} -> {meta.path}")
```

#### 状态标记

```python
# 写入前标记，确认写入完成后再释放并更新基线
svc.mark_status("raw_images@v1", BusyStatus.Modifying)
# ... 写入文件 ...
svc.mark_status("raw_images@v1", BusyStatus.Free)
svc.update_merkle("raw_images@v1")
```

---

### 2. CLI 命令行工具

安装后可直接使用 `dsf` 命令：

#### 初始化配置

```bash
# 用户级初始化（默认）
dsf init

# 全局初始化（需要 root 权限）
sudo dsf init --global
```

#### 查看配置

```bash
dsf show-config
```

#### 授予管理员权限

```bash
dsf grant alice --role admin
```

#### 查询数据集状态

```bash
# 只查询元数据，不扫描数据目录
dsf query mnist@v1

# 默认完整校验自身
dsf verify mnist@v1

# 深度校验（包含依赖）
dsf verify multimodal@v1 --level deep --show-diff

# 查询全局注册表
dsf query imagenet@v1 --global
```

#### 注册数据集

```bash
dsf register \
    --name mnist_blurred \
    --tag v1.0 \
    --path /data/mnist_blurred \
    --script-path /scripts/blur.py \
    --deps mnist@v1.0 \
    --owner-nickname dev_team
```

v0.3.1 可给 `dsf register` 加 `--sha256`，或用 `svc.register(..., sha256=True)`。这会在读取普通文件计算 BLAKE3 时同步计算 SHA-256。用 `svc.list_files(id)` 的 `row.sha256` 或 CSV、JSONL 中的 `sha256` 核对供应商清单。默认关闭。详见[可运行示例](docs/manifests.md#sha256)。

**升级提醒**　v0.5.10 首次打开可写库会自动升级至 Schema v12，即使本次不启用 SHA-256。先[备份数据库并协调升级客户端](docs/upgrade.md)，v0.5.9 及更早的客户端无法打开 v12 库。

`--deps` 可以重复。`--deps-check` 接受下列选项。所有模式都检查依赖是否存在及是否成环，新登记自身会计算完整基线，重跑时可复用已完成文件的摘要。

| 模式 | 如何检查上游 |
| --- | --- |
| `full`（Python 默认） | 深度读取并校验全部内容 |
| `quick` | 深度校验，允许复用未变化文件的哈希 |
| `recorded`（CLI 默认） | 只接受直接依赖已保存的健康结果，从未校验时拒绝 |
| `none` | 只做依赖结构检查 |

登记时间 `created_at` 仅首次写入。覆盖和更新会写 `updated_at`。登记时计算脚本文件的 BLAKE3，脚本路径为目录时留空。`--script-commit` 由调用者指定。`--extra-file` 接受 JSON 对象，重复的 `--extra key=value` 以字符串覆盖同名键。

#### 批量登记、列出记录与改路径

```bash
dsf register --from datasets.jsonl --jobs 4 --retries 3
dsf list --prefix mnist --json
dsf relocate mnist@v1 --path /archive/mnist
```

每行 JSON 对象至少含 `name`、`tag`、`path` 和 `script_path`。登记时数据、脚本和说明路径会转为绝对路径。批量任务按行输出结果，默认跳过已有的空闲登记。中断后重跑可复用已完成的普通文件摘要。`list` 默认列出私有库，加 `--global` 可查全局库。`relocate` 适合数据已移动的情况，默认只比对清单和时间，跨盘复制改变时间后可用 `--check full` 核对内容。详见[批量登记示例](docs/cli.md#batch)。

#### 私有登记转入全局库

需要本机全局管理组成员资格和写权限。先演练，再转移。**默认删除私有登记**，数据和生成脚本留在原处。全局与私有出现同名同哈希时，重跑会直接清理私有登记，请先核对两份标注。

```bash
dsf promote clean@v1 raw@v1 --dry-run
dsf promote clean@v1 raw@v1 --json
dsf promote --all --dry-run
```

默认 `--check quick` 只查路径、类型、大小、修改时间。`--check none` 适合离线数据。`--keep` 会保留遮蔽全局登记的私有副本，后续默认更新和校验只作用于私有副本。详见[转移与失败恢复](docs/registry.md#promote)。

#### 更新哈希

```bash
# 重新计算并更新数据集哈希
dsf update mnist@v1

# 更新全局注册表中的数据集
dsf update mnist@v1 --global
```

#### 快速校验、差异和占用状态

```bash
dsf verify mnist@v1 --quick --jobs 2 --show-diff --json
dsf verify mnist@v1 --level deep --show-diff
dsf update mnist@v1 --quick
dsf unlock mnist@v1
```

- `query` 默认只看登记。`verify` 和 `update` 默认使用 Full。校验健康返回 0，自身损坏返回 2，依赖损坏返回 3，占用返回 4。Quick 只复用路径、类型、大小和纳秒修改时间均一致，且修改时间至少早于当前时间 2 秒的普通文件。未来时间和近期修改都会触发重读。**若内容改变但大小和修改时间被保留，Quick 可能仍报告 Healthy，Full 会检测到变化**。重要归档请定期完整校验。
- `update` 会替换基线，正常完成后记录 Healthy 及实际运行模式。旧登记第一次更新始终用 Full。校验会保存时间、模式和结果，占用短路不写入。只读用户校验全局数据时可获取结果，但无法保存，日志会提示。
- `--show-diff` 在自身内容不一致时列出新增、删除、类型变化以及修改前后的文件大小。每类显示总数和前 50 条，`--json` 返回完整报告。读取失败会报错并指明路径。
- `hash.max_parallel_files` 在 YAML 中配置，默认取可用 CPU 数与 8 的较小值。`--jobs N` 临时覆盖。每个并发读取的文件最多使用 16 MiB 缓冲区，扫描和清单另需与条目数成比例的内存。终端进度条及非终端每 30 秒的进度行写到标准错误。
- 元数据展示占用者 `用户@主机:进程号`、开始时间及持续时间。确认任务已经结束后可用 `unlock` 手动解除，`--yes` 跳过确认。占用不会自动超时。

#### 扩展字段、导出与内容比对

```bash
dsf set-extra mnist@v1 region=us source=lab
printf '%s\n' '{"path":"train.bin","extra":{"rows":420}}' > files.jsonl
dsf set-file-extra mnist@v1 --from files.jsonl
dsf export mnist@v1 --format csv -o files.csv
dsf export mnist@v1 --format jsonl -o files-export.jsonl
dsf compare mnist@v1 mnist_reorganized@v1 --json
```

`set-extra` 合并数据集键值，`set-file-extra` 默认按相对路径替换各行的扩展对象，v0.5.0 起可加 `--merge` 合并顶层键。任一路径不存在则整批回滚。两者都不重新计算哈希。使用 `--global` 指向全局登记。

`export` 导出普通文件和指向文件的符号链接。空目录参与根哈希但不会导出，仅凭清单无法重建根哈希。CSV 以 `# ` 加 JSON 元信息开头，JSONL 首行是 `_meta` 对象。元信息含 ID、根哈希、规则版本和导出时间。之后的文件记录包含路径、类型、字节数、UTC 修改时间、内容哈希及 `extra.*` 列。未指定 `-o` 时写入标准输出。

`compare` 只读两边的已登记清单，按文件内容分组，支持跨私有库和全局库。同 ID 优先私有库，可用 `dsf compare A global:A` 指定第二项来自全局库。`shared` 给出对应路径，`only_a` 和 `only_b` 列出单侧内容，`duplicates_a` 和 `duplicates_b` 列出重复路径组。存在单侧内容时返回非零退出码。改名、空目录和重复份数不影响内容集合是否相等。

#### 删除数据集

```bash
# 交互式删除
dsf delete mnist@v1

# 强制删除（忽略引用检查）
dsf delete mnist@v1 --force

# 非确认模式
dsf delete mnist@v1 --yes
```

#### 启动 Web UI

```bash
# 默认监听 127.0.0.1:8080
dsf serve

# 指定地址和端口
dsf serve --host 127.0.0.1 --port 3000

# 用指定目录里的手册代替安装的那份（mkdocs build 的输出目录）
dsf serve --docs site
```

---

### 3. Web UI 界面

启动 Web 服务后，访问 `http://localhost:8080` 即可使用图形界面。

#### 手册 `/docs/`

- 用户手册、Python API 和 Rust API 参考，与运行中的版本一致。安装包把它放在数据目录的 `docs/` 下：全局安装是 `/var/lib/dataspringflow/docs`，个人安装是 `~/.local/share/dataspringflow/docs`。
- 全局安装的 `dsf` 只读取全局目录里的手册；个人安装的先找个人目录，再找全局目录。
- 没有安装手册时，页面会说明如何补上。从源码运行时可用 `dsf serve --docs site` 指向 `mkdocs build` 的输出。
- 别的包的手册放在同一数据目录的 `docs.d/<名字>/` 下，在 `/docs/x/<名字>/` 下提供，`/docs/x/` 列出已安装的，导航栏的 **More docs** 通向它。升级 `dsf` 不会动 `docs.d/`。

#### 全局概览 `/`

- 统计数据集总数、根数据集数、派生数据集数和直接依赖数。无上游依赖的数据集归为根数据集。
- 卡片展示名称、版本、所有者、类型、上下游数量及占用标记。标记按读取、创建、修改、删除着色，悬停可见占用者和开始时间。可切换网格和列表视图。
- 按 `/` 聚焦搜索框，按名称、版本标签、所有者、说明文件或附加字段搜索，可同时筛选根数据集和派生数据集。多个词都要命中；`键:值` 只匹配附加字段里的那一项，键可以写全路径（`market.venue:XNAS`）或只写最后一段（`venue:XNAS`）。按名称或所有者命中的排在前面。照原样查不到时，四到七个字母的英文词允许错一处，八个及以上允许错两处。说明文件只查前 32 KiB。
- 输入时搜索框下方会列出正在输入的那个词的候选：包含它的数据集 ID（最多 6 个）、最后一段包含它的附加字段键（最多 4 个，带使用它的数据集数）；输入 `键:` 之后列出该键出现过的取值和数量（最多 10 个，每个键最多记 300 个不同的取值，含空格的取值不列）；这个词在哪里都没出现时给出相近的拼写。用 ↑ ↓ 和回车或鼠标选择，选中后替换正在输入的词并立即搜索，Esc 关闭列表。候选来自搜索用的同一份文本，最多滞后 30 秒。列表每次显示 60 个，点 **Show more** 取下一页，搜索和筛选在全部登记中进行。
- 按 `name@tag` 汇总当前可见的注册记录。同一 ID 在私有与全局后端都存在时，沿用工作台的私有优先规则。每对直接依赖只计一次。

#### 查询 `/query`

- 输入框接受用 [pydsf 算子](docs/query.md)写的查询文本，例如 `svc.datasets().filter(col("extra.source") == "lab").group_by("owner").agg(n=count())`，按 **Run** 或 Ctrl+Enter 执行。终端里的 `dsf collect --expr` 用的是同一套写法。
- 文本由服务端解析成查询后在只读快照上执行，不运行 Python。能写的是算子、字面量、常量之间的运算、`date`、带时区的 `datetime`、`timedelta` 和先赋值再使用的名字；函数调用、推导式、`import` 等会被拒绝，并指出所在的行和列。
- 结果显示前 200 行和总行数，`id` 列链接到工作台。同一时间只执行一条查询，运行超过 20 秒会被中止。
- 查询文本会写进地址栏，可以把链接发给别人；打开带查询的链接会直接执行。
- 结果里的时间列按浏览器所在时区显示成日期，鼠标悬停可见原始的 Unix 秒。列很多时表格横向滚动。
- 不想手写时用上方的 **Conditions**：每行选一个字段、一种比较方式和一个值，行之间可选“全部满足”或“任一满足”。字段候选是数据集的列和登记库里出现过的附加字段键（按使用它的数据集数排序），选定字段后值的输入框会列出该字段出现过的取值和数量。**Write query** 把这些条件写成查询文本放进查询框，条件行自己不执行查询。
  - 比较方式：is、is not、大于、至少、小于、至多、starts with、list contains（数组里有这个元素）、is one of（逗号分隔）、is empty、is not empty。
  - 值的写法：文本字段原样当作文本；数值字段必须是数字；时间字段写 `YYYY-MM-DD`；类型不固定的附加字段按写法判断，`10` 是数字，`"10"` 是文本。

#### 活动面板 `/activity`

- 每行是一个正被占用的数据集：操作种类、数据集、占用者、开始时间和所在后端，最近开始的排在前面。
- 调用方用 `mark_status` 标的占用和 dsf 自己标的都在这里：登记、更新基线时是 `registering`，完整校验时是 `verifying`。首次登记在算完摘要之前就会出现。
- 页面每 5 秒刷新一次，标签页不在前台时暂停。导航栏的数字是当前被占用的数据集数。
- 占用超过 12 小时的标为 **long held**：进程没有释放就退出时，标记会留在登记里，面板不会自动清除它。
- 面板读的是登记里的占用字段，不是连接列表：注册中心不记录谁连着它。

#### 全局依赖力图 `/graph`

- 每个圆点代表一个数据集，连接越多，圆点越大。颜色区分根数据集、派生数据集和缺失依赖。缺失依赖计入关系数，不计入注册数据集总数。
- 悬停时高亮直接关系，箭头从上游输入指向下游派生数据集。全图默认简写名称，同名多版本会保留版本号。放大或悬停可查看版本。
- 搜索或点击节点聚焦它和直接相邻的数据集，点击详情栏中的 ID 切换焦点。点击空白处或按 Esc 回到全图。可用 `/graph?id=name@tag` 直接定位节点。
- 拖动节点或画布、滚轮缩放，也可以用右下角的按钮缩放和适配画布。右上角的设置可调节标签密度、箭头常显、中心引力、斥力和连线长度。
- 一张图最多画 300 个节点。标题旁的选择框列出已保存的视图：选中一个后，每个节点是该视图的一个分组，括号里是数据集数，连线是两组成员之间直接依赖的条数，组内的依赖记在分组详情里。双击分组，或在详情栏点 **Open group**，进入下一层分组；最后一层显示数据集本身，通向图外数据集的依赖汇到 **Other datasets** 一个节点。标题下方的路径可以逐级返回。
- 数据集不超过 300 个时默认每个数据集一个节点。超过时默认按第一个视图分组；选 **Every dataset** 只画依赖最多的 300 个。
- 概览和力图只读取注册元数据，不扫描数据文件。占用状态与文件完整性校验结果是两个不同的指标。

#### 工作台 `/workspace?id=name@tag`

- 在侧栏搜索并选择数据集，查看元数据、文件路径、哈希、直接上游和下游引用。
- 工作台页面打开时就带着上次校验的状态、时间及模式，只读注册中心；同样的内容也可以用 `GET /api/dependencies?root_id=name@tag` 取得。点击 **Verify** 才会调用 `POST /api/verify?id=name@tag&mode=quick` 校验当前数据集及上游。仅使用 `dsf serve --allow-full-verify` 启动后可改选 Full。每个服务进程同时只接受一次校验，当前数据集发生变化时可查看差异。服务以启动者权限读取数据，建议仅对可信用户开放。
- 点击节点进入对应工作台，点击 **View in graph** 在全局力图中定位当前数据集。

- 默认使用深色主题，右上角可切换明暗并保存偏好。页面由 Askama 渲染，HTMX 局部加载详情，样式和脚本随 Rust 二进制打包，无需 Node.js 或外部 CDN。

##### 数据集描述

工作台的 **Dataset description** 面板会读取注册时指定的 `description_path`。未指定时，DSF 会在目标数据库同级的 `descriptions/` 下生成 Markdown 模板，实际位置可在 **Metadata → Description path** 查看。编辑文件后刷新工作台或重新选择数据集即可看到最新内容，无需重新注册。自定义路径在登记时转为绝对路径。删除登记时只会清理注册中心内未经修改的默认模板。

- 支持 UTF-8 编码的 `.md`、`.markdown`、`.mdown` 和 `.txt` 文件，按 Markdown 渲染标题、列表、引用、表格、代码块和链接。源文件上限为 512 KiB。空模板、文件缺失或读取失败时，面板会显示提示。
- 可写入 `![样本分布](images/distribution.png)` 等相对图片路径。本地图片须位于描述文件所在目录或其子目录，支持 PNG、JPEG、GIF 和 WebP，最多尝试 64 张，合计最多 4 MiB。不跟随描述文件本身或相对图片路径中的符号链接。
- 描述对能访问该工作台的用户可见。原始 HTML 按文本处理，危险链接会被过滤。HTTP(S) 图片由浏览器直接加载，离线环境请使用本地图片。

---

## 核心概念

### 数据集标识

使用 `name@tag` 格式唯一标识数据集：

- `name`：数据集名称（如 `mnist`, `imagenet_subset`）
- `tag`：版本标签（如 `v1`, `v1.0`, `2026-07`）

### 后端架构

- **私有后端**：每个用户独立的后端，位于用户家目录下
- **全局后端**：系统级共享后端，位于 `/var/lib/dataspringflow`
- **StackBackend**：将多个后端组合成虚拟单后端视图

远程后端暂未实现，调用会返回 `Unsupported`，Python 对应 `NotImplementedError`。

### 存储结构和 Merkle v2 规范

数据库版本由 `PRAGMA user_version` 记录。v1 是旧的登记表，v2 引入 `files`，v3 增加时间、脚本和扩展字段，v4 保存校验结果，v5 把依赖移到带反向索引的 `dataset_deps`，v6 记录占用者和开始时间，v7 增加逐文件 SHA-256 和数据集开关，v8 增加内容更新时间、目录链接标记和续跑表。登记、依赖和文件行在一个事务中提交。删除登记会级联删除它的文件和直接依赖行。时间字段使用 UTC Unix 秒，`content_updated_at` 和文件修改时间使用纳秒。

- 普通文件哈希为所有文件字节的 BLAKE3。符号链接跟随目标，取目标文件或子树的哈希。链接循环和无法读取的路径都会报错。
- 目录输入以字节串 `dsf-merkle-v2\0` 开头，末尾是一个零字节。对每个直接子节点按原始名称字节升序，依次追加 1 字节类型（文件 0、目录 1、符号链接 2）、8 字节小端无符号名称长度、名称原始字节和 32 字节子哈希，再对整个输入计算 BLAKE3。空目录只包含前缀。
- `files` 保存目录根之下的所有条目及原始相对路径字节，单文件根用 `.` 表示。`file_count` 和 `total_bytes` 统计普通文件及指向文件的符号链接。非 UTF-8 路径在文本报告中按原始字节显示为 `%XX`。
- 规范样例为一个仅含文件 `a` 的目录，文件内容为三个字节 `abc`，无换行。文件哈希为 `6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85`，目录根哈希为 `e969128b11bd23b7408f7694eda0f006fdabcfa4f665b022f18c581e7f157960`。

### 状态枚举

- `Healthy`：健康状态
- `Broken`：数据损坏或不一致
- `BrokenDeps`：依赖项有问题
- `Unverified`：未校验状态
- `BusyCreating/Reading/Modifying/Deleting/Registering/Verifying`：忙碌状态（占用中）

---

## 最佳实践

1. **一一对应**：元数据与磁盘实际数据一一对应，派生出新数据是注册新tag,修改数据集并用新版本覆盖旧版本时，删除旧版本的元数据。
2. **脚本追溯**：保持 `script_path` 可追溯，便于团队理解派生过程
3. **使用前校验**：在训练前执行 `verify_self` 或 `verify_deep` 确保数据一致性
4. **依赖声明**：注册时准确声明 `dependencies`，确保 DAG 完整性
5. **删除谨慎**：删除前先用 `check_is_referenced` 检查是否有下游依赖
6. **标记状态**：长时间使用某一数据集时利用mark_status标记对应状态，避免使用期间其他人修改该数据导致并发错误。

---

## 项目结构

```
DataSpringFlow/
├── rust/                    # Rust 核心代码
│   ├── dsf-core/           # 核心业务逻辑（后端、服务、DAG）
│   ├── dsf-py/             # Python 绑定（PyO3）
│   ├── dsf-cli/            # 命令行工具
│   ├── dsf-web/            # Web UI 服务
│   └── dsf-api/            # API 数据类型定义
├── src/pydsf/              # Python 包入口
├── examples/               # 使用示例
├── tests/                  # 测试用例
└── benchmarks/             # 性能基准测试
```

---

## 构建与验证文档

在仓库根目录激活 Python 虚拟环境（本次验证使用 3.14），安装与当前版本匹配的 DataSpringFlow wheel，并将同版本的 `dsf` 加入 PATH。也可使用 `maturin develop --release --locked` 构建本地 Python 包。生成 Rust 参考页需要 Rust 工具链。

```bash
python -m pip install -r requirements-docs.txt
python scripts/check_docs.py
cargo doc --manifest-path rust/Cargo.toml --workspace --no-deps --locked
mkdocs build --strict
```

检查脚本在临时注册中心执行快速入门、Markdown 会话及 `src/pydsf/pydsf.pyi` 中的 NumPy 风格示例，并核对输出。构建产物位于 `site/`，可运行 `mkdocs serve` 在本机预览，也可用 `dsf serve --docs site` 在工作台的 `/docs/` 下查看。要让手册里的链接全部留在本机，构建时设置 `DSF_DOCS_SITE_URL=` 和 `DSF_DOCS_RUSTDOC_URL=/docs/rustdoc/dsf_core/`。

## 许可证

本项目采用Apache 2.0许可证，详情参考仓库中的 `LICENSE` 文件。
