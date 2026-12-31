# 复现实验环境

本节的所有示例使用同一份微型数据。你可以改名、删文件、模拟上游损坏，退出后由 Python 清理临时目录。脚本只连接自己创建的 SQLite 库，不加载本机的私有库和全局库。

## 启动示例

基础示例可用 [v0.4.1 的 Python 包](../start.md)。运行 `find`、`find_files` 或 `merge=True` 示例需安装开发分支构建的 wheel。准备好环境后下载 [registry_demo.py](registry_demo.py)。在下载目录启动交互式解释器。

```bash
python -i registry_demo.py
```

**启动输出**

```text
['clean@v1', 'raw@v1']
11
['train.csv']
```

两个登记各包含一个 11 字节的 CSV。派生集只改了文件名，所以第三行能按内容找到 `train.csv`。为了观察 Quick 的复用行为，脚本给两个文件设置了相同的历史修改时间，并在登记派生集时仅检查依赖结构。

<div class="relations"><b>raw@v1<small>day.csv · 11 B</small></b><span aria-label="生成">⟶</span><b>clean@v1<small>train.csv · 11 B</small></b></div>

## 在解释器中操作

```pycon
>>> (raw / "day.csv").read_text(encoding="utf-8").splitlines()
['id,qty', '1,2']
>>> svc.query_meta("clean@v1")[0].metadata.dependencies
['raw@v1']
```

`raw`、`clean` 是两个 `pathlib.Path` 目录。`svc` 是已连接的服务。`demo.db` 指向临时数据库，`demo.script` 指向示例脚本。示例还预先导入了 `BackendAddr`、`BusyStatus` 和 `DatasetStatus`。

**重置方法**　每个案例或 API 方法都从初始状态开始。切换案例前按 Ctrl+D 退出，再运行 `python -i registry_demo.py`。同一案例中的各个步骤按顺序执行。

## 选择一个实验

- [上游文件变了，为什么派生集自身仍然健康？](lineage.md)
- [修改内容但保留大小和时间，Quick 能发现吗？](quick.md)
- [文件改名、复制、丢失后，如何判断内容是否齐全？](compare.md)

??? example "查看初始化脚本的完整源码"

    ```python
    --8<-- "docs/examples/registry_demo.py"
    ```
