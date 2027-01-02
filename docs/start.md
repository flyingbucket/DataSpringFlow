# 安装与快速开始

完成本节后，你会在自己的私有库中登记一个三字节文件，读出哈希并完成一次全量校验。只想试用且不写入现有登记时，安装 Python 包后直接使用[临时实验环境](examples/index.md)。

!!! warning "从旧版本升级"
    安装器会初始化注册中心。已有登记时，请在运行安装器或创建 `DSFService` **之前**阅读[升级与备份](upgrade.md)。

## 可选方式 · 从源码构建

使用预编译包可直接跳至第 1 节。若要从源码构建，请在 [v0.5.10 源码](https://github.com/flyingbucket/DataSpringFlow/tree/v0.5.10)根目录执行。以下命令会把本地构建的 CLI 放到当前终端的 PATH 首位。

```bash
python3 -m venv .venv
source .venv/bin/activate
python -m pip install maturin
cargo build --manifest-path rust/Cargo.toml --locked --release --bin dsf
export PATH="$PWD/rust/target/release:$PATH"
maturin develop --locked --release
dsf register --help | grep -- --sha256
python -c 'from pydsf import FileRow; print(hasattr(FileRow, "sha256"))'
```

确认帮助中含有 `--sha256`，Python 输出 `True`。首次使用执行 `dsf init`，然后跳至第 2 节。

## 1. 安装 CLI 与 Python 包

预编译安装包面向 Linux x86-64、glibc 2.28 及以上环境，内含 Python 3.9+ ABI3 wheel。从 [v0.5.10 发布页](https://github.com/flyingbucket/DataSpringFlow/releases/tag/v0.5.10) 下载安装脚本、`SHA256SUMS` 和 `SHA256SUMS.minisig`。请通过可信渠道核对[发布公钥](https://github.com/flyingbucket/DataSpringFlow/blob/v0.5.10/scripts/release.pub)。安装 minisign 后，在同一目录用普通用户执行。

```bash
minisign -Vm SHA256SUMS -P RWQ8fPnNN37L9pKdvVSwaLOH3AsKovB5Qry3r5PCb9BtMLZryOiQtpVE && \
  sha256sum -c SHA256SUMS && \
  bash dsf_installer_manylinux_2_28_x86_64.sh
export PATH="$HOME/.local/bin:$PATH"
dsf --version
```

校验通过后再执行安装脚本。安装过程会输出多个步骤，以下是校验及版本检查的关键两行。

```text
dsf_installer_manylinux_2_28_x86_64.sh: OK
dsf 0.5.10
```

安装器已运行 `dsf init`。若管理员已经安装 CLI，普通用户先运行一次 `dsf init`。在受限环境中需先取得读者权限。

### 一键安装到虚拟环境 { #venv-install }

从 v0.4.1 起支持 `dsf venv-install`。源码构建时，请先在仓库根目录用 `maturin build --release --locked` 生成 wheel。发行包名是 `dataspringflow`，导入名是 `pydsf`。

激活一个 Python 3.9+ 虚拟环境，然后选用下列方式之一。未激活环境时命令会退出，不会尝试安装到系统 Python。安装过程中不会打开或迁移注册中心。

**使用 pip** 时，在已激活环境中执行以下命令。`dsf venv-install --pip` 与默认命令相同，均不改动项目依赖声明。

```bash
python3 -m venv .venv  # 已有环境时跳过这一步
source .venv/bin/activate
dsf venv-install
```

**使用 uv 项目** 时，在已有 `pyproject.toml` 的项目目录或其子目录执行以下命令。若还没有环境，先执行 `uv venv`。

```bash
source .venv/bin/activate
dsf venv-install --uv
```

该模式执行 `uv add`，将 `dataspringflow` 加入项目依赖，更新 `uv.lock`，并同步当前激活的环境。无需在该环境中安装 pip。uv 会按项目配置解析其他依赖，离线缓存不足时请先准备项目依赖。共享项目时要确保其他机器也能访问登记的 wheel 路径，可以将 wheel 放在项目的 `vendor/` 下，再用 `dsf venv-install --uv --wheel vendor/dataspringflow-0.5.10-*.whl` 指定它。

两种模式均离线查找与 `dsf --version` 匹配的 wheel。个人安装使用 `${XDG_DATA_HOME:-$HOME/.local/share}/dataspringflow/py`，全局安装使用 `/var/lib/dataspringflow/py`。同一目录存在多个匹配文件时请用 `--wheel PATH` 明确选择。完成时命令会用目标环境的解释器导入 `pydsf` 并核对发行包版本。

使用以下命令确认安装结果。

```bash
python -c 'import pydsf, importlib.metadata as m; print(m.version("dataspringflow"))'
```

```text
0.5.0
```

如果仍在使用 v0.4.0 的 CLI，可手动安装该版本的 wheel。个人安装目录是 `${XDG_DATA_HOME:-$HOME/.local/share}/dataspringflow/py`，全局安装使用 `/var/lib/dataspringflow/py`。

```bash
wheel_dir="${XDG_DATA_HOME:-$HOME/.local/share}/dataspringflow/py"
python -m pip install --no-index "$wheel_dir"/dataspringflow-0.4.0-*.whl
```

## 2. 登记一个最小目录

以下命令在新建目录里创建 `data/a` 和生成脚本。请在同一个终端继续。示例使用 `manual_demo@v1`，重复运行时应选择一个未使用的标签。

```bash
mkdir dsf-quickstart && cd dsf-quickstart
mkdir data
printf 'printf abc > data/a\n' > prepare.sh
sh prepare.sh
dsf register --name manual_demo --tag v1 \
    --path "$PWD/data" --script-path "$PWD/prepare.sh" \
    --extra stage=raw
```

标准输出如下，进度写入标准错误。

```text
Successfully registered dataset.
```

登记会读取文件、建立基线并在数据库旁创建默认的 Markdown 说明文件。它不会复制 `data/a` 或运行 `prepare.sh`。脚本放在数据目录外，可以避免编辑脚本时同时改变数据根哈希。

## 3. 查询基线

在同一个 Python 环境中运行以下完整代码。

```python
from pydsf import DSFService

svc = DSFService()
meta = svc.query_meta("manual_demo@v1")[0].metadata
print(meta.id(), meta.file_count, meta.total_bytes, meta.extra["stage"])
print(meta.hash)
print(meta.last_verify_status)
result = svc.verify_self(meta.id(), show_diff=True)
print(result.status, result.mode, result.diff)
```

**输出**

```text
manual_demo@v1 1 3 raw
e969128b11bd23b7408f7694eda0f006fdabcfa4f665b022f18c581e7f157960
None
Healthy full None
```

第一行确认登记了一个 3 字节文件。第二行是整个目录的摘要。文件名、文件字节、结尾换行都会影响这个结果。第三行表明登记时尚无独立校验记录。最后一行表示完整校验通过，无差异报告。再查询一次元数据，就能看到新保存的 `healthy`。

## 4. 查看结果或清理

```bash
dsf query manual_demo@v1 --level meta-only
dsf serve --host 127.0.0.1 --port 8080
```

在浏览器打开 `http://127.0.0.1:8080`，选择 `manual_demo@v1`。按 Ctrl+C 停止服务。若要撤销本次练习，可运行 `dsf delete manual_demo@v1`，检查提示中的路径再确认。数据文件会保留。注册中心内未经修改的自动说明模板会一并删除，编辑过的说明和外部文件会保留。

接下来可以[登记派生版本](registry.md)，或用[三个隔离实验](examples/index.md)练习排查变更。
