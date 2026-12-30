# DataSpringFlow

DataSpringFlow 是一款面向深度学习研究场景的**轻量级、非侵入式**数据集元数据管理工具。

我们将原始数据集比作泉眼 (Spring)，将数据集的派生演进比作水流 (Flow)。本项目对单个数据集构建**merkle哈希树**进行一致性校验，并将数据集之间错综复杂的依赖和派生关系抽象为**有向无环图**(DAG)，DataSpringFlow 帮助您在多阶段数据处理流程中稳定管理数据集的版本与依赖。

---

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

## 安装方式

### 系统要求

- Python: `>=3.9`
- Linux/Unix 系统（依赖 XDG 目录规范）
- acl权限控制工具（setfalc,getfacl）

*若从源码安装则另需rust工具链*

### 安装预编译版本

预编译版本基于'quay.io/pypa/manylinux_2_28_x86_64'容器编译，支持glibc 2.28及以上的各类linux系统。

安装脚本可从release界面下载，脚本内打包了所有依赖（类似于anaconda安装脚本），
赋予运行权限：

```bash
chmod +x ./dsf_installer_manylinux_2_28_x86_64.sh
```

#### 以管理员身份全局安装

脚本自动创建DSFadmin用户组并初始化全局公有注册中心`/var/lib/dataspringflow/dsf.db`

```bash
sudo ./dsf_installer_manylinux_2_28_x86_64.sh

```

cli工具将被安装到`/usr/bin/dsf`,python包wheel被放在`/var/lib/dataspringflow/py/dataspringflow*.whl`

全局安装后任何用户就可通过dsf命令初始化个人私有注册中心，此时用户会自动加入全局的多中心系统，可以读取全局注册中心的数据项，其个人注册的数据项对管理员可见。

```bash
dsf init
```

#### 以普通用户身份安装

脚本将自动为该用户创建私有注册中心`~/.local/share/dataspringflow/dsf.db`

```bash
./dsf_installer_manylinux_2_28_x86_64.sh
```

cli工具将被安装到`~/.local/bin/dsf`,python包wheel被放在`~/.local/share/dataspringflow/py/dataspringflow*.whl`

此时由于不存在全局公有注册中心，所有私人数据项均有当前用户自行管理，不存在DSFadmin管理员，其他普通用户对您的数据也不可见。如果后续全局安装了本系统，早先个人安装的用户可重新运行`dsf init`加入全局管理系统，原先的私人数据不会改变，加入后用户可读全局私有注册中心，
管理员可读此用户的私有中心数据项。

在任何python虚拟环境中可不联网使用pip从本地的wheel安装此python操作接口包。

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

## 权限模型说明

### 权限模型

本项目由于没有使用复杂的数据库如postgrep、mysql，而是使用了轻量化的嵌入式数据库sqlite,在数据库层面没有原生的用户模型和权限模型，故本项目沿用了linux用户和用户组权限模型，
并结合acl机制实现了读写权限的控制。

### 普通用户

普通用户对个人的私有注册中心有完全的读写权限，对全局注册中心有只读权限，对其他用户没有任何读写权限。

### DSFadmin用户组

此用户组内用户对其个人的私有注册中心以及全局数据文件夹`/var/lib/dataspringflow/`有读写权限，可以向全局公共注册中心注册公共数据的元数据;
对普通用户的私有注册中心有只读权限，可以查看系统内个用户都注册了那些数据集,从而计算出全局公共数据集是否被普通用户的私有数据依赖。

## 用户接口使用说明

### 1. Python API

#### 获取服务实例

增删改查及标记数据状态的方法均封装在`DSFService`类中，调用其初始化方法即可自动加载用户配置并实例化相应的服务。

```python
from pydsf import DSFService, BackendAddr, DatasetStatus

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

#### 引用检查与删除

```python
# 检查是否被其他数据集引用
referrers = svc.check_is_referenced("raw_images@v1")
print(f"Referenced by: {referrers}")

# 删除元数据（不删除实际数据）
svc.delete_metadata("train_split@v1", force=False)  # force=True 强制删除
```

#### 列出所有数据集

```python
all_metas = svc.list_all_metadata()
for scoped_meta in all_metas:
    backend, meta = scoped_meta
    print(f"[{backend}] {meta.id()} -> {meta.path}")
```

#### 状态标记

```python
# 标记数据集为创建中状态
svc.mark_status(
    id="new_dataset@v1",
    status=DatasetStatus.BusyCreating,
    target_backend=BackendAddr.private()
)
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
# 授予指定用户 DSFadmin 权限,<username>参数为空则默认使用$USER环境变量，即当前用户
dsf grant <username>
```

#### 查询数据集状态

```bash
# 查询元数据
dsf query mnist@v1

# 自我校验
dsf query mnist@v1 --level self-only

# 深度校验（包含依赖）
dsf query multimodal@v1 --level deep --show-diff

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

#### 更新哈希

```bash
# 重新计算并更新数据集哈希
dsf update mnist@v1

# 更新全局注册表中的数据集
dsf update mnist@v1 --global
```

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
# 默认监听 0.0.0.0:8080
dsf serve

# 指定地址和端口
dsf serve --host 127.0.0.1 --port 3000
```

---

### 3. Web UI 界面

启动 Web 服务后，访问 `http://localhost:8080` 即可使用图形界面。

#### 全局概览 `/`

- 统计数据集总数、根数据集数、派生数据集数和直接依赖数。无上游依赖的数据集归为根数据集。
- 卡片展示名称、版本、所有者、类型、上下游数量及占用状态。可切换网格和列表视图。
- 按 `/` 聚焦搜索框，按名称、版本标签或所有者搜索，可同时筛选根数据集和派生数据集。
- 按 `name@tag` 汇总当前可见的注册记录。同一 ID 在私有与全局后端都存在时，沿用工作台的私有优先规则。每对直接依赖只计一次。

#### 全局依赖力图 `/graph`

- 每个圆点代表一个数据集，连接越多，圆点越大。颜色区分根数据集、派生数据集和缺失依赖。缺失依赖计入关系数，不计入注册数据集总数。
- 悬停时高亮直接关系，箭头从上游输入指向下游派生数据集。全图默认简写名称，同名多版本会保留版本号。放大或悬停可查看版本。
- 搜索或点击节点聚焦它和直接相邻的数据集，点击详情栏中的 ID 切换焦点。点击空白处或按 Esc 回到全图。可用 `/graph?id=name@tag` 直接定位节点。
- 拖动节点或画布、滚轮缩放，也可以用右下角的按钮缩放和适配画布。右上角的设置可调节标签密度、箭头常显、中心引力、斥力和连线长度。
- 概览和力图只读取注册元数据，不扫描数据文件。占用状态与文件完整性校验结果是两个不同的指标。

#### 工作台 `/workspace?id=name@tag`

- 在侧栏搜索并选择数据集，查看元数据、文件路径、哈希、直接上游和下游引用。
- 工作台的分层拓扑图会调用既有校验接口，显示当前数据集和上游的校验结果。点击节点进入对应工作台，点击 **View in graph** 在全局力图中定位当前数据集。
- 默认使用深色主题，右上角可切换明暗并保存偏好。页面由 Askama 渲染，HTMX 局部加载详情，样式和脚本随 Rust 二进制打包，无需 Node.js 或外部 CDN。

##### 数据集描述

工作台的 **Dataset description** 面板会读取注册时指定的 `description_path`。未指定时，DSF 会生成一个 Markdown 模板，实际位置可在 **Metadata → Description path** 查看。编辑文件后刷新工作台或重新选择数据集即可看到最新内容，无需重新注册。自定义路径推荐使用绝对路径，相对路径按启动 `dsf serve` 的工作目录解析。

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

### 权限模型

- 普通用户：对自己的私有后端有完整权限，对全局后端只有读权限
- DSFadmin 组成员：对本机全局后端有读写权限，对远程全局后端只有读权限

### 状态枚举

- `Healthy`：健康状态
- `Broken`：数据损坏或不一致
- `BrokenDeps`：依赖项有问题
- `Unverified`：未校验状态
- `BusyCreating/Reading/Modifying/Deleting`：忙碌状态（占用中）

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

## 许可证

本项目采用Apache 2.0许可证，详情参考仓库中的 `LICENSE` 文件。
