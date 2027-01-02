---
hide:
  - navigation
  - toc
---

<p class="eyebrow">v0.5.10　/　PYTHON 3.9+　/　LINUX</p>

# DataSpringFlow 用户手册

v0.5.7 起，查询可以[直接写成文本](query.md#expr)交给 `dsf collect --expr` 或工作台的查询页执行，不需要 Python；搜索框会联想正在输入的词。v0.5.6 修复 v0.5.5 里工作台页面脚本不运行的问题。v0.5.5 起 [Web 工作台](cli.md)可以按说明和附加字段搜索，列表上标出占用状态，新增活动面板，并在 `/docs/x/` 下提供其他包的手册。v0.5.4 起，`dsf serve` 在 `/docs/` 下提供本手册，与运行中的版本一致，不需要访问外部网站。v0.5.3 让 [Web 工作台](cli.md)在上万个数据集的注册中心里保持可用，依赖图可以按视图分组。

v0.5.2 用链式[查询算子](query.md)取代了字符串条件，[视图](views.md)保存的是一条查询。v0.5.0 新增[附加字段规范](profiles.md)，支持批量导入视图与规范，还可根据元数据自动生成说明。

你可以从[视图卡片](views.md#web-views)直接查找数据集，用 [`dsf venv-install`](start.md#venv-install) 安装 Python 包。

<p class="lead">训练前，怎么知道输入文件还是上一次用的那批？DataSpringFlow 为本地目录或文件建立可校验的登记，记录生成脚本、文件清单和上游依赖。数据保留在原来的位置。</p>

[快速开始](start.md){ .md-button .md-button--primary }
[Python API](api.md){ .md-button }
[元数据 Schema](schema.md){ .md-button }

!!! warning "旧版用户请先备份"
    v0.5.10 首次打开可写库会自动备份并迁移到 Schema v12，v0.5.9 及更早的版本无法打开升级后的库。请同步更新访问共享库的 CLI 和 Python 环境。请先读[升级指南](upgrade.md)。

## 从一次校验读懂结果

下面使用[可下载的示例环境](examples/index.md)。`clean@v1` 由 `raw@v1` 派生，训练前需要同时检查两份数据。

```pycon
>>> result = svc.verify_deep("clean@v1", show_diff=True)
>>> result.status, result.dep_status, result.mode
(Healthy, [Healthy], 'full')
```

第一个 `Healthy` 表示目标及本次检查的依赖都通过了。列表中的一项对应唯一的直接上游。`full` 表示重新读取了文件内容。若只修改上游，会得到 [BrokenDeps](examples/lineage.md)，即使训练集自身的文件完全没变。

## 按问题查阅

| 你想知道 | 阅读入口 |
| --- | --- |
| 如何登记一个新版本，哪些操作会替换基线？ | [登记、版本与依赖](registry.md) |
| 文件要不要重读？如何解释校验失败？ | [校验与故障排查](verification.md) · [Quick 漏检实验](examples/quick.md) |
| 文件哈希、表关系和修改时间用什么格式存储？ | [三张表与字段字典](schema.md) |
| 整理目录后怎么证明没有遗漏内容？ | [清单导出](manifests.md) · [改名和重复文件实验](examples/compare.md) |
| 什么人能读全局登记，管理员能看到我的私有库吗？ | [权限矩阵与 ACL 配置](permissions.md) |
| 如何在脚本、终端和浏览器中使用？ | [Python API 索引](api.md) · [CLI 与工作台](cli.md) |

[下载 v0.5.10](https://github.com/flyingbucket/DataSpringFlow/releases/tag/v0.5.10) · [版本源码](https://github.com/flyingbucket/DataSpringFlow/tree/v0.5.10) · [报告问题](https://github.com/flyingbucket/DataSpringFlow/issues)
