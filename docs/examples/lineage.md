# 实验一　定位上游变更

假设训练集没有变化，但它使用的原始数据已经被人修订。怎样区分“训练文件损坏”和“需要重新生成训练集”？

从[新示例会话](index.md)开始，以下步骤在同一解释器内依次执行。所有改动都发生在临时目录。

## 1. 确认原始状态

```pycon
>>> ok = svc.verify_deep("clean@v1", show_diff=True)
>>> ok.status, ok.dep_status, ok.diff
(Healthy, [Healthy], None)
>>> [ref.id for ref in svc.check_is_referenced("raw@v1")]
['clean@v1']
```

`clean@v1` 有一个直接上游。两份数据都通过完整校验。反向查询又证明 `raw@v1` 被 `clean@v1` 使用。

## 2. 把数量从 2 改为 20

```pycon
>>> source = raw / "day.csv"
>>> original = source.read_bytes()
>>> source.write_bytes(b"id,qty\n1,20\n")
12
>>> svc.verify_self("clean@v1").status
Healthy
>>> result = svc.verify_deep("clean@v1", show_diff=True)
>>> result.status, result.dep_status, result.diff
(BrokenDeps, [Broken], None)
```

`write_bytes` 返回写入的字节数，12 表示比原来多了一个字节。自身校验只看 `train.csv`，因此仍然通过。深度校验发现上游变化，根节点返回 `BrokenDeps`。这里的 `None` 说明目标自身没有文件差异报告。

## 3. 查具体文件

```pycon
>>> graph = svc.query_dependency_graph("clean@v1")
>>> sorted((n["id"], n["status"]) for n in graph["nodes"])
[('clean@v1', 'broken_deps'), ('raw@v1', 'broken')]
>>> detail = svc.verify_self("raw@v1", show_diff=True)
>>> detail.diff["modified"]
[{'path': 'day.csv', 'old_size': 11, 'new_size': 12}]
```

图中保留了上一轮结果。检查异常节点自身后，就能获得路径和新旧大小。哈希能发现字节变化，无法判断业务上哪个数字才正确。

## 4. 恢复后复验

```pycon
>>> source.write_bytes(original)
11
>>> svc.verify_deep("clean@v1").status
Healthy
```

本例把意外修改的文件从保留的原始字节恢复，所以无需更新基线。若 20 是正确的新值，建议保留旧版本，用新标签登记修订后的输入，再重新生成并登记对应下游。仅更新上游哈希不会运行派生脚本，也不能证明现有训练集已经使用了新输入。
