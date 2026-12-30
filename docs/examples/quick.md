# 实验二　快速校验的边界

本实验会刻意保持文件大小和修改时间不变。先从[新的临时会话](index.md)开始，不要对真实登记做这个实验。

## 1. 测量实际读取量

```pycon
>>> import os
>>> path = raw / "day.csv"
>>> def check(mode):
...     events = []
...     result = svc.verify_self("raw@v1", mode=mode,
...                              show_diff=True, progress=events.append)
...     return result.status, events[-1]["bytes_read"]
>>> check("quick"), check("full")
((Healthy, 0), (Healthy, 11))
```

两种模式判定相同。Quick 遍历目录后复用了全部文件摘要；Full 读取了 11 字节。

## 2. 保留大小和修改时间

```pycon
>>> before = path.stat()
>>> path.write_bytes(b"id,qty\n1,9\n")
11
>>> os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
>>> path.stat().st_mtime_ns == before.st_mtime_ns
True
>>> check("quick"), check("full")
((Healthy, 0), (Broken, 11))
>>> svc.verify_self("raw@v1", show_diff=True).diff["modified"]
[{'path': 'day.csv', 'old_size': 11, 'new_size': 11}]
```

把 2 换成 9 并没有改变长度。缓存依据的路径、类型、大小和修改时间也都相同，所以 Quick 没有读取文件内容。Full 重新计算摘要，发现了差异。新旧大小相同的文件也可以出现在 `modified` 中。

## 3. 让快速检查重新读取

```pycon
>>> path.write_bytes(b"id,qty\n1,100\n")
13
>>> check("quick")
(Broken, 13)
```

大小从 11 变成 13，缓存不再满足复用条件。这次 Quick 必须读取文件。若工具可能保留修改时间，或要证明交付内容与原始归档相同，请选择完整校验。

!!! note "最近一次结果只保留一份"
    随后执行的 Quick 可能覆盖上次 Full 的结果。若要保存完整验收证据，请在任务日志中同时记录 ID、基线、检查范围、模式与返回结果。
