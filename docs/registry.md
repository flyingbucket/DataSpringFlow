# 登记、版本与依赖

## 一个 ID 对应什么

`name@tag` 在**一个注册中心内**唯一。名称和标签各为 1–128 个字符，允许 ASCII 字母、数字、点、下划线、连字符，不能以点开头。`images.raw@2026-12` 合法，`team/images@v1`、`.tmp@v1`、`raw@v1@fix` 非法。标签由项目自己定义，DSF 不推断版本先后。

数据目录应能稳定重现。每天持续追加的大目录可以按已完成的批次拆分登记。路径按传入值存储，使用相对路径时，换一个工作目录就可能读到另一份数据。团队共用登记建议统一挂载点并传绝对路径。

| 发生的变化 | 建议操作 | 对基线的影响 |
| --- | --- | --- |
| 新批次、不同预处理策略、需要保留旧版 | 新路径和新标签，调用 `register` | 保留两份登记。旧目录也要保留 |
| 文件发生意外变化 | 先 `verify_self(show_diff=True)` | 保留旧基线，便于核查 |
| 接受了有意进行的原地修订 | 复核后运行 `update_merkle` | 以当前磁盘内容替换哈希和清单 |
| 路径、脚本或依赖需要整体重新登记 | 明确指定 `overwrite=True` | 重建登记与文件行，仅允许目标处于 Free |
| 只补充来源或业务统计 | `set_extra` 或 `set_file_extra` | 保留内容哈希 |

!!! warning "标签不冻结磁盘内容"
    如果两个版本共用同一个目录，之后修改其中的文件会同时影响两个版本的实地校验。DSF 保存摘要和元数据，恢复历史内容需要另行保留数据副本。

## 给派生集声明上游

以下示例使用[临时环境](examples/index.md)。先校验原始数据，再把演示目录登记为另一个版本。

```pycon
>>> svc.verify_self("raw@v1").status
Healthy
>>> svc.register("features", "v2", str(clean), str(demo.script),
...              dependencies=["raw@v1"], deps_check="recorded",
...              script_commit="3f9a1e2", extra={"split": "train"})
>>> m = svc.query_meta("features@v2")[0].metadata
>>> m.dependencies, m.script_commit, m.last_verify_status
(['raw@v1'], '3f9a1e2', None)
```

`recorded` 使用上游刚保存的结果。它不会再次读取上游文件。新派生集自身仍完整读取，并得到独立的基线。提交号是示例字符串，DSF 不会检查提交是否存在，也不运行脚本。

## 选择依赖检查级别

所有模式都会解析依赖并检查环。多个上游在 Python 中用列表，在命令行重复使用 `--deps`。依赖边只保存 ID，不固定后端或当时的上游哈希。

| `deps_check` / `--deps-check` | 检查内容 | 适用场景 |
| --- | --- | --- |
| `full`，默认 | 递归读取上游文件并校验 | 首次交付、训练前复核 |
| `quick` | 递归扫描，可复用不变文件的哈希 | 频繁检查较大的输入 |
| `recorded` | 直接依赖的历史结果必须是 Healthy | 已有可信的近期校验记录 |
| `none` | 只检查依赖是否存在及是否成环 | 补录历史关系，稍后统一检查 |

`recorded` 不检查结果的新鲜度、上次校验是否覆盖整条依赖链，也不重新判断磁盘现状。`force_heal=True` 可能**修改直接上游的基线**，仅在 Quick 或 Full 发现直接依赖自身 Broken 时尝试，随后重验依赖树。不要用它掩盖来源不明的差异。

## 同名登记与来源

- `query_meta(id)` 可能同时返回私有和全局两条结果，私有在前。`list_all_metadata()` 也保留各自来源。
- 查询文件、校验、依赖解析和内容比对通常采用私有优先。指定深度校验的全局根节点，也不会强制所有上游都从全局库读取。
- 写操作默认写私有库。操作全局登记要显式指定 `--global` 或 `target_backend=BackendAddr.local_global()`。
- `compare(a, b)` 的两端只有 ID 参数，无法分别选择同名的两个后端。跨库依赖请尽量使用不冲突的 ID。

## 说明文件和引用

未指定 `description_path` 时，程序在目标数据库同级的 `descriptions/` 内创建 Markdown 模板。常见名称为 `name@tag.md`，超长 ID 使用摘要文件名，实际路径以元数据为准。编辑说明后刷新工作台即可。如果把说明放在数据目录内，修改说明也会使校验结果变化。

删除登记前先查 `reference_report`。默认删除会检查可见引用，`force=True` 可留下悬空依赖。**空引用列表的含义取决于审计范围**，详见[权限与部署](permissions.md)。
