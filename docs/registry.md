# 登记、版本与依赖

## 一个 ID 对应什么

`name@tag` 在**一个注册中心内**唯一。名称和标签各为 1–128 个字符，允许 ASCII 字母、数字、点、下划线、连字符，不能以点开头。`images.raw@2026-12` 合法，`team/images@v1`、`.tmp@v1`、`raw@v1@fix` 非法。标签由项目自己定义，DSF 不推断版本先后。

数据目录应能稳定重现。每天持续追加的大目录可以按已完成的批次拆分登记。登记时，数据、脚本和说明文件的相对路径会按当前工作目录转为绝对路径，保留符号链接。团队共用登记建议统一挂载点并传绝对路径。

| 发生的变化 | 建议操作 | 对基线的影响 |
| --- | --- | --- |
| 新批次、不同预处理策略、需要保留旧版 | 新路径和新标签，调用 `register` | 保留两份登记。旧目录也要保留 |
| 文件发生意外变化 | 先 `verify_self(show_diff=True)` | 保留旧基线，便于核查 |
| 接受了有意进行的原地修订 | 复核后运行 `update_merkle` | 以当前磁盘内容替换哈希和清单 |
| 仅数据路径变化 | [`dsf relocate`](cli.md#relocate) | 核对后修改数据位置，保留基线和标注 |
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
| `full`，Python 默认 | 递归读取上游文件并校验 | 首次交付、训练前复核 |
| `quick` | 递归扫描，可复用不变文件的哈希 | 频繁检查较大的输入 |
| `recorded`，CLI 默认 | 直接依赖的历史结果必须是 Healthy | 已有可信的近期校验记录 |
| `none` | 只检查依赖是否存在及是否成环 | 补录历史关系，稍后统一检查 |

`recorded` 不检查结果的新鲜度、上次校验是否覆盖整条依赖链，也不重新判断磁盘现状。`force_heal=True` 可能**修改直接上游的基线**，仅在 Quick 或 Full 发现直接依赖自身 Broken 时尝试，随后重验依赖树。不要用它掩盖来源不明的差异。

## 同名登记与来源

- `query_meta(id)` 可能同时返回私有和全局两条结果，私有在前。`list_all_metadata()` 也保留各自来源。
- 查询文件、校验、依赖解析和内容比对通常采用私有优先。指定深度校验的全局根节点，也不会强制所有上游都从全局库读取。
- 写操作默认写私有库。操作全局登记要显式指定 `--global` 或 `target_backend=BackendAddr.local_global()`。
- `dsf compare raw@v1 global:raw@v1` 可对比同名的私有和全局登记。Python 的 `svc.compare` 同样支持 `global:` 前缀。跨库依赖请尽量使用不冲突的 ID。

## 说明文件和引用

未指定 `description_path` 时，程序在哈希计算完成后，在目标数据库同级的 `descriptions/` 内创建 Markdown 模板。常见名称为 `name@tag.md`，超长 ID 使用摘要文件名，实际路径以元数据为准。编辑说明后刷新工作台即可。如果把说明放在数据目录内，修改说明也会使校验结果变化。

`dsf delete` 只清理注册中心说明目录内内容仍与初始模板一致的默认说明。自定义说明或编辑过的模板会保留，并提示路径。

删除登记前先查 `reference_report`。默认删除会检查可见引用，`force=True` 可留下悬空依赖。**空引用列表的含义取决于审计范围**，详见[权限与部署](permissions.md)。

## 私有登记转入全局库 { #promote }

先确认本机全局库已挂载，当前用户属于配置中的管理组且有写权限。以下命令不提权。转移只复制登记、文件清单、依赖和说明文件。数据文件、生成脚本和原说明文件保留在原处。

```bash
dsf promote clean@v1 raw@v1 --dry-run
dsf promote clean@v1 raw@v1 --json
dsf promote --all --dry-run
```

- 指定一个或多个 ID，或单独用 `--all` 选择本人的全部私有登记。重复 ID 只处理一次。上游必须已在全局或同时选中。
- 默认 `--check quick` 只比对路径集合、类型、大小和修改时间，即使文件很新也不打开文件内容。保留大小和时间的修改无法发现。`--check none` 允许数据离线，仍需能读取说明文件。两种模式都保留历史校验结果。
- 说明复制到全局库旁的 `descriptions/`。已存在的同名说明必须逐字节一致。数据或脚本路径对读者可能不可读时给出提示。此提示依据路径权限位估算，实际访问还受 ACL 和挂载方式影响。
- **默认在全局事务成功后删除私有登记**。`--keep` 可用于短期核对。私有副本会遮住全局副本，后续默认更新和校验只影响前者。
- `--dry-run` 的结果表示预计操作，不会写入。正式运行遇到拒绝时，依赖该项的下游也会拒绝，无关项继续。只要有拒绝，CLI 就返回非零退出码。JSON 数组写到标准输出，提示和汇总写到标准错误。

| 结果 | 含义与处理 |
| --- | --- |
| `moved` | 已复制到全局。演练时表示可以转移 |
| `already_global` | 已在全局。两边同名且哈希相同会直接进入私有清理步骤，不合并两边的描述或标注。请先核对差异 |
| `rejected` | 根据 `reason` 处理占用、版本、权限、冲突或缺失的依赖，再次执行 |

若在写入全局前中断，同内容的说明可以复用。若已写入全局但私有删除失败，重跑会继续清理。没有覆盖全局的选项。

### 在隔离环境里演练

[示例脚本](examples/index.md)的 `with_global()` 会在临时目录增加第二个库，无需操作系统管理权限。使用 [v0.5.10](start.md) 运行。

```pycon
>>> shared = demo.with_global()
>>> shared.promote(["clean@v1"], dry_run=True)[0]["reason"]
'missing global dependency: raw@v1'
>>> ids = ["clean@v1", "raw@v1"]
>>> plan = shared.promote(ids, dry_run=True)
>>> [(r["id"], r["outcome"]) for r in plan]
[('raw@v1', 'moved'), ('clean@v1', 'moved')]
>>> shared.promote(ids) == plan
True
>>> shared.verify_deep("clean@v1").status
Healthy
```

第一次只选了下游，演练指出缺少原始登记。显式选中两项后，上游先完成。最后一行单独执行完整校验，这一步才会读取数据内容。
