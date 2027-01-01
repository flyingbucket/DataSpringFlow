# CLI 与 Web 工作台

运行 `dsf --help` 查看命令，或用 `dsf register --help` 核对某个子命令的参数。下面的 `ID`、`A`、`B` 都代表 `name@tag`。示例中的 `manual_demo@v1` 来自[快速开始](start.md)。

## 命令速查

| 命令 | 主要用途 |
| --- | --- |
| `dsf init` · `dsf show-config` | 初始化当前用户、查看配置和挂载后端 |
| `dsf venv-install` · `dsf venv-install --uv` | [将 pydsf 安装到已激活的虚拟环境](start.md#venv-install)，支持 pip 和 uv add |
| `dsf migrate [--global]` | [升级注册中心](upgrade.md)并输出结构版本 |
| `dsf register --name NAME --tag TAG --path DIR --script-path SCRIPT` | 新增登记。重复 `--deps ID` 可指定多个上游 |
| `dsf register … --sha256` | 登记时同步计算普通文件 SHA-256，[按文件导出](manifests.md#sha256) |
| `dsf register … --files files.jsonl` | [按完整的文件清单登记](manifests.md#file-list)，清单里带 SHA-256 的文件不读内容。加 `--measure` 则全部读取并比对 |
| `dsf promote ID... --dry-run` | [演练从私有库转入全局库](registry.md#promote)，默认转移后删除私有登记 |
| `dsf list --prefix raw --json` | 只列私有库中以 raw 开头的登记，`--global` 改查全局库 |
| `dsf collect PLAN.yaml` · `dsf collect --view NAME` · `dsf collect --expr '查询文本'` | [执行查询](query.md#cli)，`--json` 输出记录列表；`--expr` 直接接受[用算子写的查询文本](query.md#expr)，`--plan` 只打印解析结果 |
| `dsf view create/list/show/files/export/delete` | [保存查询为视图](views.md)并查看它选中的数据 |
| `dsf profile add/list/show/delete/check/require` · `dsf describe --regenerate ID` | [校验附加字段与生成说明](profiles.md) |
| `dsf register --from datasets.jsonl --jobs 4` | [批量登记](#batch)，逐行返回处理结果 |
| `dsf relocate ID --path DIR` | [迁移数据路径](#relocate)，不移动磁盘文件 |
| `dsf verify ID` | 完整校验自身 |
| `dsf query ID` | 只看登记、占用与上一次校验 |
| `dsf verify ID --level deep --quick --show-diff --json` | 递归快速校验，返回结构化结果 |
| `dsf update ID` | 以当前内容替换基线，默认 Full |
| `dsf set-extra ID k=v` · `dsf set-file-extra ID --from FILE [--merge]` | [写入扩展字段](manifests.md) |
| `dsf export ID --format jsonl -o FILE` | 导出清单。默认 CSV，省略 `-o` 则写入标准输出 |
| `dsf compare A B --json` | 查找共同、单侧和重复内容 |
| `dsf referrers ID` | 检查下游引用和审计范围 |
| `dsf unlock ID` | 查看并确认解除占用，`--yes` 跳过确认 |
| `dsf delete ID` | 删除登记，`--yes` 跳过用户确认，`--force` 跳过引用检查 |
| `dsf grant USER --role reader` · `dsf revoke-audit` | [管理角色与撤销授权](permissions.md) |
| `dsf serve --host 127.0.0.1 --port 8080` | 启动本地工作台，`--docs DIR` 改用指定目录里的手册 |

读写共享登记时显式加 `--global`。`query` 默认只查元数据。`verify` 默认完整校验自身，`--jobs 2` 可限制同时读取的文件数。注册的 `--extra k=v` 会把值写为字符串，需要数字或嵌套对象时可传 `--extra-file metadata.json`。同名键由命令行键值覆盖。

## 批量登记和续跑 { #batch }

接着[快速开始](start.md)的目录执行。下面用同一份三字节数据演示两个独立登记。每行一个 JSON 对象，必填 `name`、`tag`、`path` 和 `script_path`。相对路径从命令运行目录解析。

```bash
cat > datasets.jsonl <<'EOF'
{"name":"batch_a","tag":"v1","path":"data","script_path":"prepare.sh","sha256":true}
{"name":"batch_b","tag":"v1","path":"data","script_path":"prepare.sh","extra":{"batch":2}}
EOF
dsf register --from datasets.jsonl --jobs 2
```

第一次运行的标准输出为 JSONL，结果顺序与清单一致。

```jsonl
{"id":"batch_a@v1","line":1,"outcome":"registered"}
{"id":"batch_b@v1","line":2,"outcome":"registered"}
```

重跑时，已存在的空闲登记返回 `skipped`。只有确需替换基线和文件行时才使用 `--overwrite`。单行错误会返回 `failed` 和 `reason`，不影响无关项，批次只要有失败就以非零状态退出。`--jobs` 限制整个批次同时读取的文件数。

每行还可指定 `description_path`、`dependencies`、`deps_check` 等。CLI 默认 `recorded`，要求直接上游已保存健康结果。新登记尚无校验结果，同批登记下游时可在下游一行指定 `"deps_check":"full"`。Python 的 `register` 默认仍为 `full`。

登记或更新中断后，按相同 ID 和路径重跑原命令。普通文件的大小、修改时间和状态变更时间均未变时，程序可复用已完成的摘要。尚未完成的文件会从头读取。短暂读取错误默认最多重试 3 次，等待时间逐次增加。`--retries 0` 可关闭重试。读取期间文件变化、权限不足或路径不存在会直接报错。

运行 `dsf list --prefix batch_ --json` 可离线核对两个 ID。结果按 ID 排序，每项包含路径、文件数、总字节数和最近校验时间及状态。未校验的两个字段均为 `null`。

## 数据目录改名 { #relocate }

假设已把 `raw@v1` 的数据移动到 `/mnt/archive/raw`，脚本与说明文件仍在原位置。

```bash
dsf relocate raw@v1 --path /mnt/archive/raw
dsf verify raw@v1 --json
```

默认 `--check quick` 只比对路径集合、类型、大小与修改时间，不打开数据文件。跨文件系统复制若改变了时间，可用 `--check full` 重读并核对根哈希，匹配后同步文件行的修改时间。两种方式都保留原有摘要和标注，检查失败会保留原登记路径。Quick 可能漏掉保留大小和时间的改动，第二条命令可独立验证内容。

## 读取机器可用的结果

```bash
dsf verify manual_demo@v1 --show-diff --json
```

若文件仍为快速开始中的 `abc`，标准输出为以下 JSON。

```json
{"status":"healthy","dep_status":[],"mode":"full","diff":null}
```

`dep_status` 为空是因为本次仅检查自身。`diff` 为 null 表示没有生成目标差异报告。校验通过返回 0，自身损坏返回 2，依赖损坏返回 3，占用返回 4。即使退出码非零，也要保留输出的 JSON。进度和诊断写入标准错误，请不要把它们混入要解析的 JSON。

## 工作台与图谱

服务默认监听 `127.0.0.1:8080`，只允许 Quick。若要开放 Full，运行 `dsf serve --allow-full-verify`。页面以服务进程的系统权限加载数据，暴露到其他机器前先阅读[访问边界](permissions.md)。

- **概览** `/` 汇总可见 ID。同名记录按私有优先展示。可按名称、版本、所有者、说明文件或附加字段搜索：多个词都要命中，`键:值`（如 `venue:XNAS`）只匹配附加字段里的那一项，照原样查不到时英文词允许一两处拼写错误。输入时下方会列出正在输入的词的候选（数据集 ID、附加字段的键、`键:` 之后的取值和数量、相近的拼写），用方向键和回车或鼠标选择。被占用的数据集带一个标记，悬停可见占用者和开始时间。列表每次显示 60 个，搜索在全部登记中进行。
- **[聚合视图](views.md#web-views)** `/views` 展示已保存的视图卡片，点击后可浏览分组、查找成员和打开数据集详情。
- **全局力图** `/graph` 按直接依赖连接节点。点击节点聚焦邻居，按 Esc 解除聚焦。滚轮缩放，右上角可调标签密度。箭头指向派生集。数据集超过 300 个时，在标题旁选一个[视图](views.md)，图上每个节点就是该视图的一个分组，双击进入下一层。
- **查询** `/query` 是一个输入框，接受[用算子写的查询文本](query.md#expr)，和 `dsf collect --expr` 是同一套写法。服务端把文本解析成查询再执行，不运行 Python。结果显示前 200 行和总行数，`id` 列链接到工作台；写错时指出行和列。同一时间只执行一条查询，运行超过 20 秒会被中止。查询框上方的 **Conditions** 可以用“字段、比较方式、值”的条件行拼出查询：字段和取值会按登记库里实际出现的内容给出候选，点 **Write query** 把条件写成查询文本放进查询框，再运行或修改。
- **活动** `/activity` 列出正在占用数据集的读取、创建、修改和删除，每 5 秒刷新，占用超过 12 小时的会标出。它读的是登记里的占用字段，不是连接列表。
- **手册** `/docs/` 是本手册和 Python、Rust API 参考，内容来自安装时放进数据目录的 `docs/`，与运行中的版本一致，页面不向外部网站发请求。没有安装手册时这里会给出说明。`dsf serve --docs DIR` 改用另一个 `mkdocs build` 的输出目录。
- **其他手册** `/docs/x/` 列出别的包装进来的手册，导航栏的 **More docs** 通向这里。一个包把自己 `mkdocs build` 的输出放到数据目录的 `docs.d/<名字>/` 下（全局安装是 `/var/lib/dataspringflow/docs.d/<名字>/`），就能在 `/docs/x/<名字>/` 下打开。名字只能用字母、数字、`.`、`_`、`-`，并以字母或数字开头；目录必须是真实目录，不能是符号链接。升级 `dsf` 会整体替换 `docs/`，但不动 `docs.d/`。
- **工作台** `/workspace?id=manual_demo@v1` 展示元数据、依赖、引用和说明。打开时读取已存结果，点击 **Verify** 后执行深度校验。只有启动时开放 Full 才能切换模式。上游有问题时，进入对应节点查看它自身的差异。

### 说明文件

在工作台的 Description path 查看实际位置。支持 UTF-8 的 `.md`、`.markdown`、`.mdown` 和 `.txt` 文件，最多 512 KiB。相对图片需在说明文件所在目录或其子目录，支持 PNG、JPEG、GIF、WebP，最多尝试 64 张，总计最多 4 MiB。说明和本地图片不跟随符号链接。原始 HTML 作为文本处理。HTTP(S) 图片由浏览器加载，离线时建议使用本地图片。

## 从脚本调用工作台接口

在本机服务运行时，可用以下请求分别读取历史依赖图和发起一次明确的快速校验。后者会读取数据并尝试保存校验结果。

```bash
curl -fsS 'http://127.0.0.1:8080/api/dependencies?root_id=manual_demo%40v1'
curl -fsS -X POST 'http://127.0.0.1:8080/api/verify?id=manual_demo%40v1&mode=quick'
```

单节点示例第二个请求的返回为 `{"status":"healthy","dep_status":[],"mode":"quick","diff":null}`。查询依赖图只返回节点和边，最近时间可能为空。`GET /api/referrers?id=...` 的 `x-dsf-reference-scope` 响应头为 `limited` 时，引用检查存在范围限制。
