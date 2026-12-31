# 权限模型与配置

DSF 依靠 Linux 用户、组、目录权限和 POSIX ACL 控制访问。先区分三个问题：能否读取登记、能否写入登记、能否打开实际数据。拥有全局登记的读取权限，仍可能因为 NAS 挂载或文件权限而无法校验。

## 角色矩阵

下表假定已指定读者组、明确启用独立审计组，且每个人只属于列出的单个角色。多组成员的访问权可以叠加。系统 root 另有系统级权限。

| 身份 | 自己的私有库 | 全局登记与清单 | 其他用户的私有登记 |
| --- | --- | --- | --- |
| 普通用户 | 读写 | 无 | 无 |
| 读者 `reader` | 读写 | 只读 | 无 |
| 管理员 `admin` | 读写 | 读写 | 无 |
| 审计员 `auditor` | 读写 | 按读者或管理组资格决定 | 只读已授权目录 |

审计员若需检查全局数据集的跨用户引用，还要能读取该全局登记。`owner` 和 `owner_nickname` 是来源信息，不能充当访问控制。不指定读者组时，全局库对本机用户开放读取。登记中包含完整路径、哈希、脚本和业务字段，请勿把口令或令牌写入其中。

v0.5.0 的 `dsf files --global` 和 `dsf profile check --global` 只需要全局库读权限。管理全局[规范和前缀要求](profiles.md)、发布全局视图还会检查管理组身份。全局登记只使用同库的规范，个人库中同名的规范不会影响全局校验。

## 配置和数据存在哪里

| 范围 | 配置 | 默认数据库 |
| --- | --- | --- |
| 当前用户 | `~/.config/dataspringflow/config.yaml` | `~/.local/share/dataspringflow/dsf.db` |
| 全局 | `/etc/dataspringflow/config.yaml` | `/var/lib/dataspringflow/dsf.db` |

用户目录可由 `XDG_CONFIG_HOME` 和 `XDG_DATA_HOME` 覆盖。用 `dsf show-config` 查看实际配置和已挂载的库。默认说明文件位于目标数据库旁的 `descriptions/`。用户自选的说明文件位置和数据目录沿用各自的文件系统权限。

## 新建一个受限共享库

以下示例面向管理员。假设 `dsf-maintainers` 负责维护，`research` 是已有读者组，禁用跨用户审计。需具备 Linux ACL 支持和 `setfacl`、`getfacl` 工具。

```bash
sudo dsf init --global --admin-group dsf-maintainers --reader-group research --no-audit
sudo dsf grant alice --role admin
```

初始化会复用同名组，必要时创建不存在的组。`grant` 的默认角色是 `admin`，请明确写出所需角色。`reader` 和 `auditor` 只有在对应组由 DSF 创建并记录于 `groups.managed` 时才允许通过 `grant` 增加成员。已有外部组由其管理员维护。成员变更后通常要重新登录。

每位用户在自己的账号下执行以下命令。

```bash
dsf init
dsf show-config
id -Gn
```

关闭审计时，初始化输出包含以下两行。

```text
未启用审计，未修改家目录权限
Initialization finished successfully.
```

新私有目录按 `0700` 创建。未获全局读取权限的用户仍可操作私有库；显式指定 `--global` 会报告权限错误。

## 配置值如何解释

以下为全局 YAML 的 `groups` 片段。保留原文件的 `backend`、`hash` 和已有的 `managed` 记录。不要把外部维护的组手工加入 `managed`。

```yaml
groups:
  admin: dsf-maintainers
  reader: research
  auditor: null
```

| 配置项 | 省略或空值的含义 |
| --- | --- |
| `admin` | 省略时默认 `DSFadmin` |
| `reader` | 省略、空字符串或 `null` 允许所有本机用户读取全局库 |
| `auditor` | 显式 `null` 或空字符串关闭审计。缺少该键或缺少整个 `groups` 时兼容旧策略，使用管理组作为审计组 |

**新增全局安装默认显式关闭审计**。在旧安装上省略 `--no-audit` 不会自动撤销旧策略。调整全局配置后，先保留自定义 ACL 记录，再执行以下操作。

```bash
sudo dsf init --global --reapply-permissions
getfacl -p /var/lib/dataspringflow
getfacl -p /var/lib/dataspringflow/dsf.db
```

| 对象 | 未指定 reader | 指定 reader |
| --- | --- | --- |
| 全局目录与子目录 | `2775` | `2770`，读者 ACL 为 `r-x`，设置默认继承 |
| 数据库与普通文件 | `0664` | `0660`，读者 ACL 为 `r--` |
| 全局配置 | `0644` | `0644` |

重设会重建全局目录的命名 ACL 和默认 ACL。检查 `getfacl` 的 `mask` 和有效权限，尤其是新增说明文件。目录上的 setgid 让新条目继承管理组。共享只读访问使用 SQLite DELETE 日志模式，避免只读用户需要创建 WAL 辅助文件。

## 启用或撤销跨用户审计

1. 管理员明确选择独立审计组，例如 `sudo dsf init --global --auditor-group dsf-audit`。
2. 相关用户重新执行 `dsf init`。程序打印将应用的 ACL，在家目录及必要的中间目录授予穿越权限，在 DSF 数据目录授予递归读取和必要的目录穿越权限，并设置默认 ACL。
3. 关闭时由管理员执行 `sudo dsf init --global --no-audit`。**已有文件系统授权不会因此自动消失**。每位曾授权的用户还需运行 `dsf revoke-audit`；旧组无法自动确定时用 `dsf revoke-audit --group 旧组名`。换组时先撤销原组。

审计目录上的读取权限也可能覆盖该目录中存放的说明和其他文件。执行前请检查实际路径。撤销后用 `getfacl` 复核家目录和 DSF 目录的访问及默认规则。

## 空引用列表能否证明安全删除

`dsf referrers ID` 和 `svc.reference_report(ID)` 查询直接下游。查询全局登记时，审计关闭或调用者缺少审计资格会提示“未包含其他用户的私有登记”。部分用户库打不开时也会返回范围提示。跨用户审计优先读取对方的 `~/.config/dataspringflow/config.yaml`，按配置中的绝对路径查库。读取不到配置时回退到 `~/.local/share/dataspringflow/dsf.db`。审计员需要相应目录的穿越权限以及配置和库的读取权限。其他账号的 `XDG_CONFIG_HOME` 无法从外部推断。需要完整审计时请使用默认配置和数据目录。

以下代码在[示例环境](examples/index.md)中只读检查，不执行删除。

```pycon
>>> refs, warning = svc.reference_report("raw@v1")
>>> if warning:
...     print("需要核对审计范围", warning)
... elif refs:
...     print("仍有下游", sorted(item.id for item in refs))
... else:
...     print("已检查范围内未发现直接下游")
仍有下游 ['clean@v1']
```

当前只连接临时私有库，已发现一个下游，应先处理派生集的依赖。实际共享环境中，还要检查未覆盖的用户、占用状态和同名 ID。

## Web 服务边界

工作台通过**启动服务的系统账号**访问登记、说明和数据。能够访问该 HTTP 服务的用户可能看到该账号可见的信息，并能触发读取文件的校验请求。默认只监听 `127.0.0.1:8080`。绑定非回环地址会显示警告，对外服务前请另行设置身份验证和网络访问控制。每个服务进程同时只接受一次校验，繁忙时返回 HTTP 409。默认只允许 Quick，Full 请求会返回 HTTP 403。确实需要完整读取时，用 `dsf serve --allow-full-verify` 启动。
