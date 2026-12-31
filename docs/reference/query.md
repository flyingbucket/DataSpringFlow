# 查询算子

从 `DSFService.datasets()` 或 `DSFService.files()` 得到一条查询，接上算子，最后 `collect()`。规则和示例见[使用指南](../query.md)。

以下每个方法都从[全新的示例环境](../examples/index.md)开始，`svc` 是 `DSFService` 实例。

::: pydsf.DSFService.datasets

::: pydsf.DSFService.files

::: pydsf.DSFService.collect

## 查询

::: pydsf.query.Query

::: pydsf.query.GroupBy

## 表达式

`col`、`lit`、`count`、`count_distinct`、`to_timestamp`、`date_trunc`、`date_range` 可以直接从 `pydsf` 导入。`sum`、`min`、`max` 与 Python 内置函数同名，请写 `from pydsf import query as q`，再用 `q.sum`。

::: pydsf.query.Expr

::: pydsf.query.col

::: pydsf.query.lit

::: pydsf.query.count

::: pydsf.query.count_distinct

::: pydsf.query.sum

::: pydsf.query.min

::: pydsf.query.max

::: pydsf.query.to_timestamp

::: pydsf.query.date_trunc

::: pydsf.query.date_range

## 核对失败

::: pydsf.CheckError
