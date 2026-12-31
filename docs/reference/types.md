# 结果类型与后端

`query_meta` 返回带来源的对象列表。先选定来源，再读 `.metadata`。以下对象是读取时的快照。支持的数据库字段与单位见[元数据字典](../schema.md)。

::: pydsf.MetaData
    options:
      members: [id]

::: pydsf.FileHit
    options:
      members: false

::: pydsf.FileRow
    options:
      members: false

::: pydsf.DataSetVerifyRes
    options:
      members: false

::: pydsf.DatasetStatus
    options:
      members: false

::: pydsf.BusyStatus
    options:
      members: false

::: pydsf.ScopedMetaData
    options:
      members: false

::: pydsf.ScopedId
    options:
      members: false

::: pydsf.BackendAddr
    options:
      members: [private, local_global, remote_global]

::: pydsf.DSFDataset
    options:
      members: [verify]
