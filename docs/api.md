# Python API 参考

`pip` 安装的发行包名是 `dataspringflow`，导入名是 `pydsf`。本参考基于 **v0.5.10**，新增[查询算子](reference/query.md)，取代 `find`、`find_files` 和 `group`。已有的 [SHA-256 选项](manifests.md#sha256) 继续可用。各方法依次列出调用签名、参数、返回值、可能的异常、注意事项和可复现的交互示例。

[准备示例环境](examples/index.md){ .md-button .md-button--primary }
[查看字段字典](schema.md){ .md-button }

## 按任务查找

| 任务 | 方法 | 关键返回值 |
| --- | --- | --- |
| 新建登记 | [register](reference/registry.md#pydsf.DSFService.register) | `None`，失败时抛异常 |
| 私有转全局 | [promote](reference/registry.md#pydsf.DSFService.promote) | 按依赖顺序返回逐项结果 |
| 按 ID 查找 | [query_meta](reference/registry.md#pydsf.DSFService.query_meta) | `list[ScopedMetaData]` |
| [按条件查询](query.md) | [datasets](reference/query.md#pydsf.DSFService.datasets) · [files](reference/query.md#pydsf.DSFService.files) | `Query`，`collect()` 返回 `list[dict]` |
| [保存和浏览视图](views.md) | [view_create](reference/registry.md#pydsf.DSFService.view_create) · [view_show](reference/registry.md#pydsf.DSFService.view_show) · [view_files](reference/registry.md#pydsf.DSFService.view_files) | 覆盖情况、分组树、文件页 |
| 枚举可见登记 | [list_all_metadata](reference/registry.md#pydsf.DSFService.list_all_metadata) | 带后端来源的列表 |
| 检查自身或上游 | [verify_self](reference/verify.md#pydsf.DSFService.verify_self) · [verify_deep](reference/verify.md#pydsf.DSFService.verify_deep) | `DataSetVerifyRes` |
| 确认一次预期变更 | [update_merkle](reference/verify.md#pydsf.DSFService.update_merkle) | `None`，写入新基线 |
| 查清单、核对文件 | [list_files](reference/files.md#pydsf.DSFService.list_files) · [compare](reference/files.md#pydsf.DSFService.compare) | `list[FileRow]` 或内容分组字典 |
| 写业务字段 | [set_extra](reference/files.md#pydsf.DSFService.set_extra) · [set_file_extra](reference/files.md#pydsf.DSFService.set_file_extra) | `None`，不重读内容 |
| 查上游 | [query_dependency_graph](reference/graph.md#pydsf.DSFService.query_dependency_graph) | 含节点和边的字典 |
| 查下游 | [reference_report](reference/graph.md#pydsf.DSFService.reference_report) · [check_is_referenced](reference/graph.md#pydsf.DSFService.check_is_referenced) | 引用及范围提示，或仅引用 |
| 管理占用 | [mark_status](reference/activity.md#pydsf.DSFService.mark_status) · [unlock](reference/activity.md#pydsf.DSFService.unlock) | `None` |
| 移除登记 | [delete_metadata](reference/activity.md#pydsf.DSFService.delete_metadata) | `None`，磁盘数据保留 |

::: pydsf.DSFService
    options:
      members: false

## 结果对象

- [MetaData 与 FileRow](reference/types.md#pydsf.MetaData) 分别对应数据集和文件层。
- [DataSetVerifyRes](reference/types.md#pydsf.DataSetVerifyRes) 描述一次校验，`DatasetStatus` 表示校验结果，`BusyStatus` 表示协作状态。
- [BackendAddr](reference/types.md#pydsf.BackendAddr) 选择后端，`ScopedMetaData` 和 `ScopedId` 用来保留查询来源。

## 调用约定

示例中的 `svc`、`raw`、`clean` 和 `demo` 由[临时环境](examples/index.md)提供。每个方法的示例独立运行。`>>>` 是交互提示符，`...` 表示续行，没有提示符的行是实际输出。

参数名与类型来自项目的 `pydsf.pyi`。`Optional` 表示可以传入 `None`。命令行中的 `--global` 对应 Python 写操作的 `target_backend=BackendAddr.local_global()`。选择地址和取得权限是两件事，详见[权限模型](permissions.md)。
