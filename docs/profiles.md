# 附加字段规范与说明模板

v0.5.0 使用注册中心内的 JSON Schema 检查附加字段。每个版本由 `名称/版本` 标识。没有 `extra.meta_schema` 且未命中前缀要求的登记沿用原有行为。升级和旧版兼容性见[升级指南](upgrade.md)。

## 定义并使用一份规范

将下面内容写入 `schema.yaml`。`dataset` 校验整个登记附加对象，包括 `meta_schema` 本身。`file` 校验每个已写入的文件附加对象。二者均支持 JSON Schema 的类型、枚举、必填和嵌套约束。只约束登记时也可直接提供一份 JSON Schema。可以使用本地 `$defs` 引用，校验时不从网络或其他文件加载规范。

```yaml
dataset:
  type: object
  required: [source, batch]
  properties:
    source: {enum: [lab, field]}
    batch: {type: integer, minimum: 1}
file:
  type: object
  required: [rows]
  properties:
    rows: {type: integer, minimum: 0}
description_template: |
  # {{extra.source}}
  Batch {{extra.batch}}
```

```bash
dsf profile add lab.sample/1 --schema schema.yaml
dsf profile list
dsf profile show lab.sample/1
dsf profile require raw. lab.sample
printf '%s\n' '{"meta_schema":"lab.sample/1","source":"lab","batch":7}' > metadata.json
dsf register --name raw.demo --tag v1 --path ./raw --script-path ./prepare.py \
  --extra-file metadata.json
dsf profile check --prefix raw. --json
```

路径需预先存在。`--extra-file` 保留数字类型，`--extra batch=7` 会写入字符串而被这份规范拒绝。最后一条命令在没有违规记录时输出 `[]`。检查发现违规时按 `id` 和 `reason` 列出每个问题，退出码为 0，自动化任务可判断列表是否为空。检查不改登记。

- `require` 按名称的字面前缀匹配，要求声明指定名称的任一已登记版本。相同前缀再次设置会更新规则，重叠的前缀要求同时生效。既有登记不会自动改写，建议先做一次 `profile check`。
- `register`、`update`、`set-extra` 和 `set-file-extra` 在事务提交前检查最终对象。文件可以在登记后补录。尚未写入的文件附加字段不检查，显式写入 `{}` 会检查必填键。批量登记的错误只影响对应行和依赖它的项目。
- `dsf profile delete lab.sample/1` 在仍有登记引用时会报告引用数并拒绝。修改内容需新增版本，再按登记逐个切换 `meta_schema`。同一标识和同一内容再次添加会跳过。
- 所有 `profile` 命令默认操作私有库，可加 `--global`。全局添加、删除和设置规则需要管理组权限及库写权限，检查和查询只要求读权限。两库独立解析规范。迁移登记到全局前，需先在全局安装对应版本。

## 生成说明

`description_template` 是可选纯文本。`{{extra.source}}` 引用顶层字段，也支持 `{{extra.location.name}}`。缺失值和 `null` 输出空串，数组和对象使用 JSON 表示。模板不会执行脚本。显式指定说明路径时使用原文件。

```bash
dsf set-extra raw.demo@v1 source=field
dsf describe --regenerate raw.demo@v1
```

初始说明的标题是 `lab`，重新生成后变为 `field`。自动说明的末行带正文的 BLAKE3 摘要。手工修改正文、移除标记或指定自有文件后，命令输出 `skipped` 并保留文件。

## 批量分发

每个目录的第一层放置 `.yaml`、`.yml` 或 `.json` 文件，每份文件一条定义。规范文件可在上述示例顶层增加 `name: lab.sample` 和 `version: 1`，也可以使用下列封装。

```json
{"id":"lab.sample/2","schema":{"dataset":{"required":["source"]}}}
```

视图文件使用 `dsf view export` 输出的格式。`--scope` 可以统一指定来源。批量导入全局视图默认使用 `global` 范围。

```bash
dsf profile add --from ./profiles --global
dsf view create --from ./views --global --scope global
```

按文件名顺序输出 JSONL，每行有 `file` 和 `outcome`。新建为 `created`，相同内容为 `skipped`，失败为 `failed` 并附带 `reason`。遇错继续，存在失败项时最终退出码为 1。视图内容不同时可传 `--overwrite`，规范不支持覆盖。
