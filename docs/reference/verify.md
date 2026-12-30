# 校验与基线

先校验，查明差异，再决定是否接受新的磁盘内容。`update_merkle` 会替换比对依据。 参见[校验与故障排查](../verification.md)。

以下每个方法都从[全新的示例环境](../examples/index.md)开始，`svc` 是 `DSFService` 实例。

::: pydsf.DSFService.verify_self

::: pydsf.DSFService.verify_deep

::: pydsf.DSFService.update_merkle
