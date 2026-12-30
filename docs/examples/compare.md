# 实验三　整理文件后核对内容

整理数据常常会改变目录层级和文件名。本实验从[临时示例环境](index.md)开始，区分三种不同的要求：目录结构一致、文件内容集合一致、相同内容的副本数一致。

## 1. 改名会改变根哈希

```pycon
>>> def root_hash(key):
...     return svc.query_meta(key)[0].metadata.hash
>>> root_hash("raw@v1") == root_hash("clean@v1")
False
>>> pair = svc.compare("raw@v1", "clean@v1")
>>> [(g["a"], g["b"]) for g in pair["shared"]]
[(['day.csv'], ['train.csv'])]
>>> pair["only_a"], pair["only_b"]
([], [])
```

两个目录根不同，因为名字参与目录哈希。内容摘要相同，`compare` 将两个路径放入同一组。单侧列表为空说明每种文件内容都能在另一侧找到。

## 2. 增加一个重复副本

```pycon
>>> import shutil
>>> copies = demo.root / "copies"
>>> copies.mkdir()
>>> for name in ("copy.csv", "train.csv"):
...     _ = shutil.copyfile(clean / "train.csv", copies / name)
>>> svc.register("copies", "v1", str(copies), str(demo.script))
>>> report = svc.compare("raw@v1", "copies@v1")
>>> report["only_a"], report["only_b"], report["duplicates_b"]
([], [], [['copy.csv', 'train.csv']])
>>> all(len(g["a"]) == len(g["b"]) for g in report["shared"])
False
```

右侧多了一个副本，两边仍然有相同的内容集合。严格的一一对应检查至少要同时验证两个单侧列表为空，并比较每个共享组两侧的数量。

## 3. 演示清单和磁盘的区别

```pycon
>>> (copies / "copy.csv").unlink()
>>> svc.compare("raw@v1", "copies@v1")["duplicates_b"]
[['copy.csv', 'train.csv']]
>>> svc.verify_self("copies@v1", show_diff=True).diff["removed"]
['copy.csv']
```

`compare` 只读登记清单，所以仍报告两个副本。`verify_self` 读取文件系统，报告其中一个已经删除。交接前先验证两侧，再使用 `compare`。

## 4. 识别单侧内容

```pycon
>>> (copies / "train.csv").write_bytes(b"revised")
7
>>> svc.register("copies", "v2", str(copies), str(demo.script))
>>> changed = svc.compare("raw@v1", "copies@v2")
>>> [g["a"] for g in changed["only_a"]]
[['day.csv']]
>>> [g["b"] for g in changed["only_b"]]
[['train.csv']]
```

左侧原始内容在右侧消失，右侧新增了另一份内容。比较不能单凭文件名断定它们具有什么业务关系。此处 v1、v2 故意引用同一临时目录以对比两次登记；需要长期复现时应保存独立版本目录。
