# 更新 DSF 程序

!!! warning "首次使用"
    已发布的 v0.3.1 没有自更新命令，需要先手工安装带发布公钥的新版本。未配置可信公钥的开发构建可检查版本，安装更新时会拒绝执行。`dsf update ID` 仍用于重建数据集基线。

## 检查和安装

```bash
dsf self-update --check
dsf self-update
dsf self-update --version v0.5.10
```

默认查看 GitHub 最新正式版，检查时有新版返回 10，已是最新返回 0。指定精确版本可选择预发布版，不能降级。仅支持 Linux x86-64 安装器的标准位置。个人安装使用 `~/.local/bin/dsf`。全局安装由管理员运行 `sudo /usr/local/bin/dsf self-update`。其他渠道安装请用相应包管理器更新。

更新前会显示版本和目标路径。`--yes` 跳过确认。出现占用标记、续跑记录或同一程序的其他进程时，先结束相关操作或安排维护窗口。`--force` 只忽略这些活动提示，无法跳过验签、版本和结构检查。全局更新只能检查当前可见的注册中心和进程，请协调其他用户停止写入。

## 离线和内部镜像

将同一次发布的三个附件复制到目标机的同一目录。

```bash
dsf self-update --from dsf_installer_manylinux_2_28_x86_64.sh \
  --sums SHA256SUMS --sig SHA256SUMS.minisig
```

更新器先用编译时固定的公钥验证清单及签名中绑定的版本，再检查安装器的 SHA-256。离线模式不访问网络。安装前会保留同目录下的 `dsf.prev`。安装器失败或新程序版本不符会自动恢复原程序。

在线更新使用 HTTPS，支持 `HTTPS_PROXY`。内部镜像可以在对应安装的 `config.yaml` 增加以下配置。

```yaml
update:
  base_url: https://mirror.example.org/dsf/releases
```

镜像的 `latest` 需要重定向到以 `v版本号` 结尾的页面，可用 `X-Release-Date` 提供发布日期。附件位于 `download/v版本号/`。私有 CA 可用 `SSL_CERT_FILE` 指向 PEM 证书。其余 DSF 命令不会检查线上版本。

## 数据库与虚拟环境

自更新传递 `--no-init`，不会打开可写注册中心。此时先按输出提示逐个更新 Python 环境。从 v0.4.1 起可直接[安装到当前虚拟环境](start.md#venv-install)，uv 项目使用 `dsf venv-install --uv`。全局安装在 `/var/lib/dataspringflow/py` 放置 wheel，并记录 `/var/lib/dataspringflow/VERSION`。挂载了全局库的 `pydsf` 发现版本不同时会发出一次 `DsfVersionWarning`，可用 `warnings.simplefilter("error", DsfVersionWarning)` 将其变为异常。数据库高于客户端支持的结构时仍然拒绝访问。

`dsf self-update --rollback` 只恢复程序，不恢复数据库和虚拟环境。首次打开旧版可写库时会先生成 `dsf.db.bak-v旧结构号` 再迁移。若结构已超出旧程序支持范围，回退会被拒绝。恢复备份会丢失备份后的修改，请先另存当前库并阅读[升级与备份](upgrade.md)。

## 发布维护者

打包脚本默认从 `scripts/release.pub` 读取正式公钥。测试构建可通过 `DSF_UPDATE_PUBLIC_KEY` 指定其他公钥，不能将这种构建发布为正式版本。`DSF_SIGNING_KEY` 指向源码目录之外的私钥文件，不要在终端输出私钥内容。安装 minisign 或兼容的 rsign 后运行 `./scripts/release.sh`，成功时生成安装器、`SHA256SUMS`、`SHA256SUMS.minisig` 三个文件，签名的可信注释为 `dsf v版本号`。安装器内含手册，由脚本在容器里构建，其中的链接都留在本机。只想试装时用 `--unsigned`，不需要私钥，也不生成签名，不能用于发布。仅在标签已推送且准备正式发布时使用 `--publish`。未启用 `self-update` 特性的 CLI 仍保留命令并提示功能不可用。

开发者可使用 Python 3.11+、rsign、openssl、strip 及已缓存的 Cargo 依赖运行 `python3 scripts/check_self_update.py`。它会临时生成测试密钥和两个测试版本，使用本机 HTTPS 镜像验证更新流程。
