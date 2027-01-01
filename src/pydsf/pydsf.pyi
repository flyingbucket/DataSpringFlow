from enum import Enum
from pathlib import Path
from typing import Any, Callable, Literal, Optional, Union

from .query import Query

class DsfVersionWarning(UserWarning):
    """本机全局安装与当前 pydsf 版本不一致。"""

class DatasetStatus:
    """校验状态。使用对象相等比较，避免依赖打印格式。

    Attributes
    ----------
    Healthy : DatasetStatus
        本次检查范围内未发现异常。
    Broken : DatasetStatus
        目标内容与基线不符。
    BrokenDeps : DatasetStatus
        目标自身匹配，上游未通过。
    Unverified : DatasetStatus
        尚无已保存的可用结果。

    Notes
    -----
    `DatasetStatus.Busy(BusyStatus.Modifying)` 等带参数状态表示校验因占用而跳过。"""

    Healthy: DatasetStatus
    Broken: DatasetStatus
    BrokenDeps: DatasetStatus
    Unverified: DatasetStatus

    @classmethod
    def Busy(cls, status: BusyStatus) -> DatasetStatus: ...
    def __eq__(self, other: Any) -> bool: ...

class BusyStatus(int, Enum):
    """协作标记，可传给 `mark_status`。

    Attributes
    ----------
    Free : BusyStatus
        空闲。
    Reading : BusyStatus
        读取中，允许校验和更新，不允许覆盖登记。
    Creating, Modifying, Deleting : BusyStatus
        创建、修改或删除中。阻止更新及覆盖，校验会报告 Busy。
    Registering : BusyStatus
        正在建立或更换基线。阻止更新及覆盖，校验会报告 Busy。
    Verifying : BusyStatus
        正在对照基线做完整校验。与 Reading 相同，不阻止校验和更新。"""

    Free = 0
    Reading = 1
    Modifying = 2
    Deleting = 3
    Creating = 4
    Registering = 5
    Verifying = 6

class DataSetVerifyRes:
    """单次校验的返回对象。通常从服务方法获取。

    Attributes
    ----------
    status : DatasetStatus
        当前目标的校验状态。
    dep_status : list[DatasetStatus]
        深度校验时的直接上游状态，自身校验时为空列表。
    mode : str
        本次使用的 full 或 quick 模式。
    diff : Optional[dict]
        仅在请求差异且目标自身为 Broken 时有值。含 added、removed、modified、type_changed。

    Examples
    --------
    >>> result = svc.verify_deep("clean@v1")
    >>> result.status, result.dep_status, result.mode, result.diff
    (Healthy, [Healthy], 'full', None)"""

    status: DatasetStatus
    dep_status: list[DatasetStatus]
    mode: str
    diff: Optional[dict[str, Any]]

    def __init__(
        self, status: DatasetStatus, dep_status: list[DatasetStatus]
    ) -> None: ...
    def __repr__(self) -> str: ...

class CheckError(Exception):
    """`check()` 发现 SQL 的结果与内存实现不一致。

    消息里有出错的步骤、两边的行数、只在一边出现的几行，以及当时执行的 SQL。
    出现这个异常说明 dsf 的查询编译有缺陷，请连同消息一起报告。"""

class FileRow:
    """清单中的一行。通过 `svc.list_files` 获取。

    Attributes
    ----------
    rel_path : Path
        相对于登记根的路径。
    entry_type : str
        `file`、`dir` 或 `symlink`。
    size : int
        文件字节数，目录为零。链接跟随目标。
    mtime_ns : int
        Unix 纳秒，精度不同于登记时间。
    content_hash : str
        参与根哈希的文件摘要，64 位十六进制编码。默认是 BLAKE3；按文件清单登记的数据集
        （`merkle_version` 为 3）是 SHA-256，与 `sha256` 相同。
    sha256 : Optional[str]
        普通文件的 SHA-256 小写十六进制串。未启用和目录返回 None；默认规则下符号链接也返回 None。
    digest_origin : Optional[str]
        仅按文件清单登记的数据集有值。`provided` 表示摘要由登记方给出、未读取内容；
        `measured` 表示由 DSF 读取计算，或已通过一次完整校验。
    digest_source : Optional[str]
        登记方在清单里填写的来源说明，原样保存。
    extra : dict
        文件级扩展信息，无值时为空字典。"""

    rel_path: Path
    entry_type: str
    size: int
    mtime_ns: int
    content_hash: str
    sha256: Optional[str]
    digest_origin: Optional[str]
    digest_source: Optional[str]
    extra: dict[str, Any]

class MetaData:
    """某一时刻的登记快照。修改返回的字典不会写回注册中心。

    Attributes
    ----------
    name, tag : str
        共同组成数据集 ID。
    path, description_path, script_path : str
        数据、说明和生成脚本的登记路径。
    owner : str
        用户名及可选别名。此字段不授予访问权限。
    dependencies : list[str]
        直接上游 ID。
    hash : str
        基线根哈希，十六进制字符串。
    merkle_version : int
        哈希规则版本。v1 需重算，v2 可直接校验。
    sha256_enabled : bool
        登记和后续更新是否为普通文件计算 SHA-256。
    file_count, total_bytes : Optional[int]
        普通文件和指向文件的符号链接的数量与字节总数。旧登记可能为空。
    created_at, updated_at : Optional[int]
        首次登记及更新时间，UTC Unix 秒。
    content_updated_at : Optional[int]
        内容基线或位置最近一次更新的 Unix 纳秒时间戳，标注写入不会改变它。
    script_hash, script_commit : Optional[str]
        登记时的脚本哈希及手动提供的提交号。
    extra : dict
        数据集级 JSON 扩展对象。
    last_verified_at : Optional[int]
        最近校验或成功更新的 UTC Unix 秒。
    last_verify_status, last_verify_mode : Optional[str]
        历史结果及实际模式，新登记可为空。
    busy_status : BusyStatus
        当前协作状态。
    busy_owner : Optional[str]
        占用者，格式为 `用户@主机:进程号`。
    busy_since : Optional[int]
        占用开始的 UTC Unix 秒。"""

    name: str
    tag: str
    hash: str
    path: str
    description_path: str
    script_path: str
    owner: str
    dependencies: list[str]
    extra: dict[str, Any]
    busy_status: BusyStatus
    merkle_version: int
    sha256_enabled: bool
    file_count: Optional[int]
    total_bytes: Optional[int]
    created_at: Optional[int]
    updated_at: Optional[int]
    content_updated_at: Optional[int]
    script_hash: Optional[str]
    script_commit: Optional[str]
    last_verified_at: Optional[int]
    last_verify_status: Optional[str]
    last_verify_mode: Optional[str]
    busy_owner: Optional[str]
    busy_since: Optional[int]

    def id(self) -> str:
        """拼接名称和标签。

        Returns
        -------
        str
            格式为 `name@tag`，不包含后端。

        Examples
        --------
        >>> svc.query_meta("raw@v1")[0].metadata.id()
        'raw@v1'"""

    def __repr__(self) -> str: ...

class BackendAddr:
    """使用下列工厂方法显式选择后端。"""

    @staticmethod
    def private(username: Optional[str] = None) -> BackendAddr:
        """选择当前服务所挂载的私有库。

        Parameters
        ----------
        username : str, optional
            地址中的用户名标签。省略时读取系统用户名。

        Returns
        -------
        BackendAddr
            当前服务的私有后端地址。

        Notes
        -----
        传入另一个用户名不会切换系统身份或打开那个人的数据库。

        Examples
        --------
        >>> addr = BackendAddr.private()
        >>> len(svc.query_meta("raw@v1", target_backend=addr))
        1"""

    @staticmethod
    def local_global() -> BackendAddr:
        """选择系统全局注册中心。

        Returns
        -------
        BackendAddr
            本机全局后端的地址。

        Raises
        ------
        FileNotFoundError
            没有找到全局配置文件。

        Notes
        -----
        需由管理员先配置全局库，并由用户连接到该库。构造地址本身不会授予读写权限。"""

    @staticmethod
    def remote_global(server_url: str) -> BackendAddr:
        """构造预留的远程地址。

        Parameters
        ----------
        server_url : str
            远端 URL 字符串。

        Returns
        -------
        BackendAddr
            地址对象。v0.3.0 尚不支持远程访问。

        Examples
        --------
        >>> remote = BackendAddr.remote_global("https://example.invalid")
        >>> try:
        ...     svc.query_meta("raw@v1", target_backend=remote)
        ... except NotImplementedError as exc:
        ...     print(type(exc).__name__)
        NotImplementedError

        可以构造地址，但服务调用会明确拒绝，不会连接远端。"""

    def __repr__(self) -> str: ...

class ScopedMetaData:
    """携带来源的查询结果。

    Attributes
    ----------
    backend : BackendAddr
        命中的后端。
    metadata : MetaData
        该后端中的登记快照。"""
    @property
    def backend(self) -> BackendAddr: ...
    @property
    def metadata(self) -> MetaData: ...
    def __repr__(self) -> str: ...

class ScopedId:
    """携带来源的引用记录。

    Attributes
    ----------
    backend : BackendAddr
        下游所在的后端。
    id : str
        直接引用目标的下游 ID。"""
    @property
    def backend(self) -> BackendAddr: ...
    @property
    def id(self) -> str: ...
    def __repr__(self) -> str: ...

class DSFDataset:
    """保留的运行时封装。推荐通过 `DSFService` 读取和校验。

    Attributes
    ----------
    metadata : MetaData
        元数据快照。
    detailed_status : DataSetVerifyRes
        详细状态。"""
    @property
    def metadata(self) -> MetaData: ...
    @property
    def detailed_status(self) -> DataSetVerifyRes: ...
    def verify(self, _backend_auth: Any, _show_diff: bool = False) -> DataSetVerifyRes:
        """保留的旧接口，请改用 `DSFService.verify_self` 或 `DSFService.verify_deep`。

        Parameters
        ----------
        _backend_auth : object
            旧版后端参数。
        _show_diff : bool, optional
            旧版差异选项。

        Raises
        ------
        RuntimeError
            该方法始终拒绝调用。"""

    def __repr__(self) -> str: ...

class DSFService:
    """打开配置中的注册中心，提供登记、校验和依赖查询操作。

    Raises
    ------
    FileNotFoundError
        没有用户或全局配置。首次使用先执行 `dsf init`。
    RuntimeError
        数据库版本不兼容或无法建立连接。

    Notes
    -----
    构造时可自动升级可写库。升级前请先备份。通常在同一个进程中复用服务实例。示例中的 `svc` 由临时环境创建。

    Examples
    --------
    >>> type(svc).__name__
    'DSFService'
    >>> len(svc.list_all_metadata())
    2

    示例只挂载一个临时私有库，其中有原始数据和派生数据各一份。"""

    def __init__(self) -> None: ...
    def query_meta(
        self, id: str, target_backend: Optional[BackendAddr] = None
    ) -> list[ScopedMetaData]:
        """按 ID 读取带后端来源的元数据快照。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        target_backend : BackendAddr, optional
            限制到一个后端。省略时返回全部同名命中，私有库在前。

        Returns
        -------
        list[ScopedMetaData]
            每个元素包括 `backend` 和 `metadata`。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        ValueError
            ID 不符合命名规则。

        Notes
        -----
        没有命中会抛出异常。返回的快照不会随之后的写入自动刷新。

        Examples
        --------
        >>> rows = svc.query_meta("raw@v1", target_backend=BackendAddr.private())
        >>> m = rows[0].metadata
        >>> m.id(), m.file_count, m.total_bytes, m.extra["batch"]
        ('raw@v1', 1, 11, 7)

        11 是登记时普通文件的字节总数。读取此字段不会扫描目录。"""

    def datasets(self, scope: Literal["all", "private", "global"] = "all") -> Query:
        """开始一条查询，每行是一条登记。

        Parameters
        ----------
        scope : {"all", "private", "global"}, optional
            默认合并两个库；同一个 ID 在两个库都有时只保留私有库的那条。

        Returns
        -------
        Query
            尚未执行的查询。接上算子后调用 `collect()`。

        Examples
        --------
        >>> from pydsf import col
        >>> svc.datasets().filter(col("extra.batch") >= 5).select("id").collect()
        [{'id': 'raw@v1'}]

        只有 raw 写了批次号。clean 没有这个键，条件不成立。"""

    def files(self, scope: Literal["all", "private", "global"] = "all") -> Query:
        """开始一条查询，每行是一个登记过的文件或符号链接。

        所属登记的列写作 `dataset.名称`。路径和摘要来自登记时的清单，不检查文件是否仍在线。

        Parameters
        ----------
        scope : {"all", "private", "global"}, optional
            与 `datasets` 相同。

        Examples
        --------
        >>> from pydsf import col
        >>> svc.files().filter(col("dataset.name") == "raw").select("rel_path", "size").collect()
        [{'rel_path': 'day.csv', 'size': 11}]
        """

    def collect(self, plan: dict[str, Any]) -> list[dict[str, Any]]:
        """执行一条写成字典的查询。通常不直接调用，而是用 `Query.collect()`。

        Parameters
        ----------
        plan : dict
            `Query.plan()` 返回的结构，也是 `dsf collect` 读取的文件内容。

        Raises
        ------
        ValueError
            列不存在、类型不能比较，或查询的结构无效。消息指出是第几步。
        CheckError
            查询里有 `check` 步骤，并且两种实现的结果不一致。

        Examples
        --------
        >>> svc.collect({"source": "datasets", "steps": [{"group_by": {"agg": {"n": "count"}}}]})
        [{'n': 2}]
        """

    def view_create(
        self, name: str, plan: Union[Query, dict[str, Any]], description: Optional[str] = None,
        overwrite: bool = False, target_backend: Optional[BackendAddr] = None,
    ) -> dict[str, Any]:
        """把一条查询保存为视图，返回它当前选中的数据。

        Parameters
        ----------
        name : str
            视图名，与数据集名称规则相同。
        plan : Query or dict
            要保存的查询。其中的 `check` 步骤不保存。第一个 `group_by` 的键是浏览时的分组层级。
        description : str, optional
            可读说明。
        overwrite : bool, optional
            同名时是否改写定义。
        target_backend : BackendAddr, optional
            定义保存位置，默认私有库。保存到全局库需要管理组权限，并且查询的范围必须是 global。

        Returns
        -------
        dict
            dataset_count 是选中的登记数，missing 按分组键列出没有值的登记数。

        Raises
        ------
        ValueError
            查询有错。此时不保存。
        FileExistsError
            已有同名视图，且没有传 overwrite。

        Examples
        --------
        >>> from pydsf import col, count
        >>> by_source = svc.datasets().group_by(source=col("extra.source")).agg(n=count())
        >>> svc.view_create("sources", by_source)["missing"]
        {'source': 1}

        派生登记没有来源键，查看时归入未设置组。"""

    def view_list(self, target_backend: Optional[BackendAddr] = None) -> list[dict[str, Any]]:
        """列出可见视图和来源。省略目标时保留两个库的同名定义。

        每项有 name、description、plan、分组键 keys、每一步的可读写法 steps、owner 和 source。

        Examples
        --------
        >>> from pydsf import count
        >>> _ = svc.view_create("tags", svc.datasets().group_by("tag").agg(n=count()))
        >>> [(v["name"], v["source"], v["keys"]) for v in svc.view_list()]
        [('tags', 'private', ['tag'])]
        """

    def view_show(self, name: str, at: Optional[str] = None, depth: int = 1, members: bool = False) -> dict[str, Any]:
        """按当前元数据统计视图选中的数据。重名时私有优先。

        每一组的数据集数、文件数和字节数按登记去重，与查询里的聚合无关。

        Parameters
        ----------
        name : str
            已保存的视图名。
        at : str, optional
            以斜杠分隔的组路径。
        depth : int, optional
            展开的层数。0 仅汇总当前组。
        members : bool, optional
            是否附加成员 ID。

        Examples
        --------
        >>> from pydsf import count
        >>> _ = svc.view_create("tags", svc.datasets().group_by("tag").agg(n=count()))
        >>> svc.view_show("tags", at="v1", members=True)["members"]
        ['clean@v1', 'raw@v1']
        """

    def view_files(
        self, name: str, at: Optional[str] = None, search: str = "", offset: int = 0, limit: int = 1000,
    ) -> dict[str, Any]:
        """分页列出视图选中的文件，按数据集 ID 和相对路径排序。

        从 `datasets()` 开始的视图列出成员登记的全部文件，从 `files()` 开始的视图只列出查询选中的文件。

        Parameters
        ----------
        name : str
            已保存的视图名。
        at : str, optional
            以斜杠分隔的组路径，只列这一组的文件。
        search : str, optional
            只保留“数据集 ID/相对路径”里含有这段文字的文件，不分大小写。
        offset, limit : int, optional
            跳过的文件数和本页最多返回的文件数。

        Returns
        -------
        dict
            total 是符合条件的文件总数。files 的每项有 dataset_id、registry、rel_path、path、size、sha256 和 extra。

        Examples
        --------
        >>> from pydsf import count
        >>> _ = svc.view_create("tags", svc.datasets().group_by("tag").agg(n=count()))
        >>> page = svc.view_files("tags", at="v1")
        >>> page["total"], [f["rel_path"] for f in page["files"]]
        (2, ['train.csv', 'day.csv'])
        """

    def view(self, name: str) -> Query:
        """取回视图保存的查询，可以执行，也可以接着写算子。重名时私有优先。

        Examples
        --------
        >>> from pydsf import col, count
        >>> _ = svc.view_create("tags", svc.datasets().group_by("tag").agg(n=count()))
        >>> svc.view("tags").collect()
        [{'tag': 'v1', 'n': 2}]
        >>> svc.view("tags").filter(col("n") > 5).collect()
        []
        """

    def view_delete(self, name: str, target_backend: Optional[BackendAddr] = None) -> None:
        """删除指定库中的视图定义。默认删除私有定义，保留数据集及其文件。

        Examples
        --------
        >>> from pydsf import count
        >>> _ = svc.view_create("tags", svc.datasets().group_by("tag").agg(n=count()))
        >>> svc.view_delete("tags")
        >>> svc.view_list()
        []
        """

    def register(
        self,
        name: str,
        tag: str,
        path: str,
        script_path: str,
        owner_nickname: Optional[str] = None,
        dependencies: Optional[list[str]] = None,
        description_path: Optional[str] = None,
        target_backend: Optional[BackendAddr] = None,
        force_heal: bool = False,
        overwrite: bool = False,
        deps_check: Literal["none", "recorded", "quick", "full"] = "full",
        script_commit: Optional[str] = None,
        extra: Optional[dict[str, Any]] = None,
        jobs: Optional[int] = None,
        progress: Optional[Callable[[dict[str, int]], None]] = None,
        sha256: bool = False,
        files: Optional[list[dict[str, Any]] | str] = None,
        measure: bool = False,
    ) -> None:
        """读取数据并建立一个新登记，同时保存文件清单和直接依赖。

        Parameters
        ----------
        name : str
            名称，长度 1 至 128，允许 ASCII 字母、数字、点、下划线和连字符，不能以点开头。
        tag : str
            版本标签，遵循与名称相同的规则。两者用 `@` 连接。
        path : str
            已存在的数据目录或单文件。建议传绝对路径。
        script_path : str
            已存在的生成脚本或目录。仅普通文件会计算脚本哈希。
        owner_nickname : str, optional
            附加到系统用户名的别名，最多 32 个 ASCII 字母、数字、点、下划线或连字符。
        dependencies : list[str], optional
            直接上游 ID。依赖必须已登记且不能产生环。
        description_path : str, optional
            现有说明文件。省略时在数据库旁的 `descriptions/` 创建 Markdown 模板。
        target_backend : BackendAddr, optional
            写入目标，默认私有库。写全局登记需显式传入 `BackendAddr.local_global()`。
        force_heal : bool, optional
            若直接依赖自身为 Broken，允许更新其基线并重验依赖树。仅在 quick 或 full 检查中有效。
        overwrite : bool, optional
            显式替换同库的空闲登记。默认拒绝重复 ID。
        deps_check : str, optional
            `"none"` 只校验结构，`"recorded"` 要求直接依赖上次结果健康，`"quick"` 和默认的 `"full"` 会递归校验。
        script_commit : str, optional
            调用者指定的脚本提交号。不会自动读取 Git。
        extra : dict, optional
            可序列化为 JSON 对象的扩展信息，键为字符串。
        jobs : int, optional
            并发读取文件数上限，必须为正。省略时使用配置值。
        progress : Callable, optional
            接收进度字典的回调。字段为 `completed_files`、`total_files`、`completed_bytes`、`total_bytes` 和 `bytes_read`。
        sha256 : bool, optional
            为 True 时在计算 BLAKE3 的同一次读取中计算普通文件的 SHA-256，结果见 FileRow.sha256。
            更新基线会沿用此设置，覆盖登记时需重新指定。默认关闭。
        files : list[dict] or str, optional
            数据集内全部普通文件的清单，或保存该清单的 JSONL 文件路径。每项含 `path`（相对路径）和
            `size`，可选 `sha256`（小写十六进制）和 `source`（来源说明，原样保存）。带 `sha256` 的文件
            不读取内容，其余文件由 DSF 读取并计算。清单必须与目录一致，多一项、少一项或大小不符都会拒绝。
            这样登记的数据集以各文件的 SHA-256 构造根哈希，`merkle_version` 为 3。
        measure : bool, optional
            仅与 `files` 一起使用。为 True 时读取全部文件，并与清单中的 `sha256` 逐个比对。

        Returns
        -------
        None
            完成后用 `query_meta` 查看登记。

        Raises
        ------
        FileExistsError
            目标 ID 已存在且未允许覆盖。
        ValueError
            名称不合法、依赖缺失或检查未通过。
        RuntimeError
            目标处于占用状态，或依赖形成环。
        FileNotFoundError
            找不到指定登记或所需路径。
        PermissionError
            目标库只读或当前用户没有相应文件权限。

        Notes
        -----
        新数据本身始终全量读取。初次登记会生成哈希基线，最近一次校验的三个字段仍为空。覆盖会重建文件行及其扩展字段。

        Examples
        --------
        >>> svc.register("archive", "v2", str(raw), str(demo.script),
        ...              dependencies=["raw@v1"], deps_check="none",
        ...              extra={"batch": 8}, jobs=1, sha256=True)
        >>> m = svc.query_meta("archive@v2")[0].metadata
        >>> m.id(), m.file_count, m.extra["batch"], m.last_verified_at
        ('archive@v2', 1, 8, None)
        >>> svc.list_files("archive@v2")[0].sha256
        '7e4b29da6821d0313f04aed4be7ba26a6b37bd1082bb219550bd5c6076b7b75c'

        新 ID 引用同一数据目录，没有复制文件。None 表示还没有独立校验记录。最后一行可与供应商清单比对。"""

    def promote(
        self,
        ids: Optional[list[str]],
        keep: bool = False,
        check: Literal["none", "quick"] = "quick",
        dry_run: bool = False,
    ) -> list[dict[str, Any]]:
        """将当前用户的私有登记转入本机全局库，默认在全局提交后删除私有登记。

        Parameters
        ----------
        ids : list[str] or None
            要转移的 ID。None 选中全部，空列表不转移。上游先处理。
        keep : bool, optional
            保留私有副本。后续默认查询及写入会优先使用这份副本。
        check : str, optional
            quick 只核对路径、类型、大小和修改时间。none 允许离线转移。
        dry_run : bool, optional
            只模拟结果，不写入数据库或复制说明文件。

        Returns
        -------
        list[dict]
            每项含 id、outcome 和 reason。结果为 moved、already_global 或 rejected。
            有读者权限提示时另含 warnings。单项拒绝不会中止无关登记。

        Raises
        ------
        PermissionError
            调用者不在全局管理组，或注册中心缺少所需权限。
        ValueError
            不支持的检查方式，或两个注册中心使用同一个文件。
        FileNotFoundError
            未配置本机全局库。

        Notes
        -----
        只迁移登记、清单、依赖和 Markdown 说明。相同 ID 和根摘要视为已经写入全局，
        默认直接清理私有登记，不合并两份标注。建议先演练并核对标注。

        Examples
        --------
        >>> shared = demo.with_global()
        >>> ids = ["clean@v1", "raw@v1"]
        >>> preview = shared.promote(ids, dry_run=True)
        >>> [(r["id"], r["outcome"]) for r in preview]
        [('raw@v1', 'moved'), ('clean@v1', 'moved')]
        >>> shared.promote(ids) == preview
        True
        >>> shared.promote(["raw@v1"])[0]["outcome"]
        'already_global'

        输入先写了派生集，执行时仍先转移原始登记。最后一次重跑没有重复写入。"""

    def update_merkle(
        self,
        id: str,
        target_backend: Optional[BackendAddr] = None,
        mode: Literal["full", "quick"] = "full",
        jobs: Optional[int] = None,
        progress: Optional[Callable[[dict[str, int]], None]] = None,
    ) -> None:
        """接受磁盘现状，替换指定登记的哈希基线和文件清单。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        target_backend : BackendAddr, optional
            写入目标，默认私有库。写全局登记需显式传入 `BackendAddr.local_global()`。
        mode : str, optional
            `"full"` 读取全部内容。`"quick"` 可复用路径、大小及修改时间均未变的普通文件哈希。
        jobs : int, optional
            并发读取文件数上限，必须为正。省略时使用配置值。
        progress : Callable, optional
            接收进度字典的回调。字段为 `completed_files`、`total_files`、`completed_bytes`、`total_bytes` 和 `bytes_read`。

        Returns
        -------
        None
            提交成功后重新查询，读取新的根哈希和时间。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        PermissionError
            目标库只读或当前用户没有相应文件权限。
        RuntimeError
            写入受占用标记阻止、并发修改发生冲突或事务失败。

        Notes
        -----
        确认变化符合预期后再调用。旧格式首次更新强制 Full。相同路径、相同类型的条目保留扩展信息。更新不会自动重新登记脚本或校验上游。

        Examples
        --------
        >>> _ = (raw / "day.csv").write_bytes(b"new")
        >>> svc.verify_self("raw@v1").status
        Broken
        >>> svc.update_merkle("raw@v1")
        >>> m = svc.query_meta("raw@v1")[0].metadata
        >>> m.total_bytes, m.last_verify_status, m.last_verify_mode
        (3, 'healthy', 'full')

        3 字节的新内容成为后续比较的基准。旧内容不会被恢复。"""

    def delete_metadata(
        self,
        id: str,
        force: bool = False,
        target_backend: Optional[BackendAddr] = None,
    ) -> None:
        """从指定注册中心删除登记和关联清单。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        force : bool, optional
            默认 False，有可见下游时拒绝删除。True 跳过引用保护，可能留下悬空依赖。
        target_backend : BackendAddr, optional
            写入目标，默认私有库。写全局登记需显式传入 `BackendAddr.local_global()`。

        Returns
        -------
        None
            删除登记及其文件行、作为子节点的依赖边，保留数据文件。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        PermissionError
            目标库只读或当前用户没有相应文件权限。
        ValueError
            仍有下游引用，或 ID 无效。

        Notes
        -----
        删除前检查占用与引用范围。删除操作不自动移除指向该 ID 的其他登记。

        Examples
        --------
        >>> svc.delete_metadata("clean@v1")
        >>> svc.check_is_referenced("raw@v1"), (clean / "train.csv").exists()
        ([], True)

        派生登记已经移除，原始文件仍在磁盘上。"""

    def verify_deep(
        self,
        id: str,
        show_diff: bool = False,
        target_backend: Optional[BackendAddr] = None,
        mode: Literal["full", "quick"] = "full",
        jobs: Optional[int] = None,
        progress: Optional[Callable[[dict[str, int]], None]] = None,
    ) -> DataSetVerifyRes:
        """按拓扑顺序先校验上游，再校验目标。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        show_diff : bool, optional
            为 True 且目标自身内容不一致时，在 `diff` 中返回完整差异。
        target_backend : BackendAddr, optional
            指定读取位置。省略时先查私有库，再查本机全局库。
        mode : str, optional
            `"full"` 读取全部内容。`"quick"` 可复用路径、大小及修改时间均未变的普通文件哈希。
        jobs : int, optional
            并发读取文件数上限，必须为正。省略时使用配置值。
        progress : Callable, optional
            接收进度字典的回调。字段为 `completed_files`、`total_files`、`completed_bytes`、`total_bytes` 和 `bytes_read`。

        Returns
        -------
        DataSetVerifyRes
            目标状态和直接上游的状态列表。更深层的故障通过 BrokenDeps 向下传播。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        ValueError
            ID、校验模式或并发数非法。
        OSError
            遍历或读取数据时失败。不能把读取失败当作内容一致。
        RuntimeError
            存在待重算的旧登记、图结构异常，或校验期间登记被替换。

        Notes
        -----
        显式后端只选择根登记。依赖按 ID 解析，私有库优先。进度事件按数据集重新计数。根的 `diff` 不会汇总所有上游文件。

        Examples
        --------
        >>> _ = (raw / "day.csv").write_bytes(b"changed")
        >>> result = svc.verify_deep("clean@v1", show_diff=True)
        >>> result.status, result.dep_status, result.diff
        (BrokenDeps, [Broken], None)

        派生文件本身没有变化。对 `raw@v1` 调用 `verify_self` 并传入 `show_diff=True` 才能看到具体文件。"""

    def verify_self(
        self,
        id: str,
        show_diff: bool = False,
        target_backend: Optional[BackendAddr] = None,
        mode: Literal["full", "quick"] = "full",
        jobs: Optional[int] = None,
        progress: Optional[Callable[[dict[str, int]], None]] = None,
    ) -> DataSetVerifyRes:
        """只校验目标自身，并在库可写时保存本次结果。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        show_diff : bool, optional
            为 True 且目标自身内容不一致时，在 `diff` 中返回完整差异。
        target_backend : BackendAddr, optional
            指定读取位置。省略时先查私有库，再查本机全局库。
        mode : str, optional
            `"full"` 读取全部内容。`"quick"` 可复用路径、大小及修改时间均未变的普通文件哈希。
        jobs : int, optional
            并发读取文件数上限，必须为正。省略时使用配置值。
        progress : Callable, optional
            接收进度字典的回调。字段为 `completed_files`、`total_files`、`completed_bytes`、`total_bytes` 和 `bytes_read`。

        Returns
        -------
        DataSetVerifyRes
            自身的 `status`、实际 `mode` 和可选 `diff`。`dep_status` 为空列表。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        ValueError
            ID、校验模式或并发数非法。
        OSError
            遍历或读取数据时失败。不能把读取失败当作内容一致。
        RuntimeError
            存在待重算的旧登记、图结构异常，或校验期间登记被替换。

        Notes
        -----
        校验不替换已登记哈希。正在创建、修改或删除时直接返回 Busy。只读库不能保存结果，但仍可返回本次校验状态。

        Examples
        --------
        >>> events = []
        >>> check = svc.verify_self("raw@v1", mode="quick", progress=events.append)
        >>> check.status, check.mode, check.diff
        (Healthy, 'quick', None)
        >>> events[-1]["completed_bytes"], events[-1]["bytes_read"]
        (11, 0)

        样例的修改时间已固定在过去，Quick 复用了 11 字节对应的哈希。实际读取量为 0。"""

    def list_all_metadata(self) -> list[ScopedMetaData]:
        """列出本服务挂载的私有库和全局库中的所有登记。

        Returns
        -------
        list[ScopedMetaData]
            带来源的快照列表。空库返回空列表。

        Raises
        ------
        RuntimeError
            查询注册中心失败。

        Notes
        -----
        同名登记可能出现两次。需要稳定顺序时自行排序。

        Examples
        --------
        >>> sorted(item.metadata.id() for item in svc.list_all_metadata())
        ['clean@v1', 'raw@v1']

        列表元素通过属性访问。需要区分同名登记时同时检查 `item.backend`。"""

    def check_is_referenced(self, target_id: str) -> list[ScopedId]:
        """查询直接引用指定 ID 的下游。

        Parameters
        ----------
        target_id : str
            要检查的上游数据集 ID。

        Returns
        -------
        list[ScopedId]
            每项包含下游 ID 及其所在后端。

        Raises
        ------
        ValueError
            标识格式不合法。

        Notes
        -----
        结果覆盖范围受权限限制。脚本需要判断是否遗漏其他用户的登记时，请使用 `reference_report`。

        Examples
        --------
        >>> [r.id for r in svc.check_is_referenced("raw@v1")]
        ['clean@v1']

        返回直接下游，方向与 `MetaData.dependencies` 相反。"""

    def mark_status(
        self,
        id: str,
        status: BusyStatus,
        target_backend: Optional[BackendAddr] = None,
    ) -> None:
        """写入或清除协作式占用标记。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        status : BusyStatus
            使用 Creating、Modifying、Deleting、Reading 或 Free。
        target_backend : BackendAddr, optional
            写入目标，默认私有库。写全局登记需显式传入 `BackendAddr.local_global()`。

        Returns
        -------
        None
            非空闲状态同时记录用户、主机、进程号和起始时间。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        PermissionError
            目标库只读或当前用户没有相应文件权限。

        Notes
        -----
        此操作会覆盖现有标记，不提供互斥锁或写入者身份校验。多写入者应在外部协调。

        Examples
        --------
        >>> svc.mark_status("raw@v1", BusyStatus.Modifying)
        >>> svc.verify_self("raw@v1").status == DatasetStatus.Busy(BusyStatus.Modifying)
        True
        >>> svc.mark_status("raw@v1", BusyStatus.Free)
        >>> svc.query_meta("raw@v1")[0].metadata.busy_owner is None
        True

        释放占用会清空占用者和起始时间，原有的哈希基线不变。"""

    def list_files(
        self, id: str, target_backend: Optional[BackendAddr] = None
    ) -> list[FileRow]:
        """读取登记时的文件、子目录和符号链接记录。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        target_backend : BackendAddr, optional
            指定读取位置。省略时先查私有库，再查本机全局库。

        Returns
        -------
        list[FileRow]
            每行有原始相对路径、类型、大小、修改时间、哈希和扩展对象。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        RuntimeError
            旧格式尚无清单，需要先建立 v2 基线。

        Notes
        -----
        该方法一次性加载全部行。清单不包含根目录本身，单文件根的相对路径为 `.`。

        Examples
        --------
        >>> row, = svc.list_files("raw@v1")
        >>> str(row.rel_path), row.entry_type, row.size, row.content_hash[:12]
        ('day.csv', 'file', 11, '5170c3af41a1')

        这里只截取 12 位便于阅读。程序比较内容时应使用完整的 64 位十六进制字符串。"""

    def set_extra(
        self,
        id: str,
        extra: dict[str, Any],
        target_backend: Optional[BackendAddr] = None,
    ) -> None:
        """按顶层键合并数据集扩展字段。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        extra : dict
            新的 JSON 键值，同名键的值整体替换，包括嵌套对象。
        target_backend : BackendAddr, optional
            写入目标，默认私有库。写全局登记需显式传入 `BackendAddr.local_global()`。

        Returns
        -------
        None
            写入扩展对象及更新时间。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        PermissionError
            目标库只读或当前用户没有相应文件权限。
        ValueError
            元数据无法解析为 JSON 对象。

        Notes
        -----
        不会重算哈希。JSON 的 null 会保留为值。

        Examples
        --------
        >>> before = svc.query_meta("raw@v1")[0].metadata
        >>> svc.set_extra("raw@v1", {"batch": 8, "verified": True})
        >>> after = svc.query_meta("raw@v1")[0].metadata
        >>> after.extra["source"], after.extra["batch"], before.hash == after.hash
        ('lab', 8, True)

        原有的 source 仍在，batch 已覆盖，根哈希保持不变。"""

    def set_file_extra(
        self,
        id: str,
        changes: list[dict[str, Any]],
        target_backend: Optional[BackendAddr] = None,
        *,
        merge: bool = False,
    ) -> None:
        """在一次事务中为指定条目替换或合并扩展对象。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        changes : list[dict]
            每项含 `path` 和 `extra`。路径使用登记的相对路径字符串或 Path 对象。
        target_backend : BackendAddr, optional
            写入目标，默认私有库。写全局登记需显式传入 `BackendAddr.local_global()`。
        merge : bool, optional
            为 True 时仅覆盖给出的顶层键，嵌套对象整体替换。默认替换整个对象。

        Returns
        -------
        None
            全部修改一起提交。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        PermissionError
            目标库只读或当前用户没有相应文件权限。
        ValueError
            任一路径在清单中不存在时回滚整批修改。
        KeyError
            变更对象缺少 path 或 extra。

        Notes
        -----
        未列出的文件保持原样。写入不会重新计算哈希。

        Examples
        --------
        >>> file, = svc.list_files("raw@v1")
        >>> svc.set_file_extra("raw@v1", [{"path": file.rel_path, "extra": {"rows": 1}}])
        >>> svc.list_files("raw@v1")[0].extra
        {'rows': 1}

        rows 由调用者提供。DSF 不会解码 CSV 来统计业务行数。"""

    def query_dependency_graph(
        self, id: str, verify: Optional[Literal["quick", "full"]] = None
    ) -> dict[str, Any]:
        """获取目标及所有上游组成的依赖子图。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        verify : str, optional
            默认 None，仅加载历史结果。指定 `"quick"` 或 `"full"` 时先执行深度校验。

        Returns
        -------
        dict
            含 `nodes` 和 `edges`。每条边的 source 是派生数据集，target 是它直接依赖的上游。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        ValueError
            不支持的校验模式。
        RuntimeError
            依赖成环或底层校验失败。

        Notes
        -----
        节点包含 id、owner、status、busy_status、last_verified_at 和 last_verify_mode。节点顺序不固定。

        Examples
        --------
        >>> graph = svc.query_dependency_graph("clean@v1")
        >>> sorted((n["id"], n["status"]) for n in graph["nodes"])
        [('clean@v1', 'unverified'), ('raw@v1', 'unverified')]
        >>> [(e["source"], e["target"]) for e in graph["edges"]]
        [('clean@v1', 'raw@v1')]

        两项都已有基线，尚无独立校验记录。图中的边读作“clean 依赖 raw”。"""

    def compare(self, a: str, b: str) -> dict[str, Any]:
        """按已登记的普通文件内容对齐两个数据集。

        Parameters
        ----------
        a : str
            左侧 ID，私有库优先。
        b : str
            右侧 ID，私有库优先。

        Returns
        -------
        dict
            `shared`、`only_a`、`only_b` 包含哈希及两侧路径。`duplicates_a` 和 `duplicates_b` 是同侧重复路径组。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        RuntimeError
            一侧登记仍需要重算。

        Notes
        -----
        不扫描磁盘。只在一侧出现的内容会在结果中列出，Python 不为这种差异抛异常。

        Examples
        --------
        >>> report = svc.compare("raw@v1", "clean@v1")
        >>> group = report["shared"][0]
        >>> group["a"], group["b"], report["only_a"], report["only_b"]
        (['day.csv'], ['train.csv'], [], [])

        文件改名后仍属于同一个内容组。若要判定副本数量相同，还需比较两侧路径数。"""

    def unlock(self, id: str, target_backend: Optional[BackendAddr] = None) -> None:
        """手动清除已经确认失效的占用标记。

        Parameters
        ----------
        id : str
            数据集标识，如 `raw@v1`。
        target_backend : BackendAddr, optional
            写入目标，默认私有库。写全局登记需显式传入 `BackendAddr.local_global()`。

        Returns
        -------
        None
            标记恢复到 Free。

        Raises
        ------
        FileNotFoundError
            找不到指定登记或所需路径。
        PermissionError
            目标库只读或当前用户没有相应文件权限。
        RuntimeError
            读取到的标记在清除前已被替换。

        Notes
        -----
        Python 不会显示确认提示。先核实占用者、进程和文件状态。解锁不会终止进程。

        Examples
        --------
        >>> svc.mark_status("raw@v1", BusyStatus.Creating)
        >>> svc.unlock("raw@v1")
        >>> svc.query_meta("raw@v1")[0].metadata.busy_status == BusyStatus.Free
        True

        这里清除的是刚刚模拟的标记。真实事故中还需要检查有没有写到一半的文件。"""

    def reference_report(self, target_id: str) -> tuple[list[ScopedId], Optional[str]]:
        """同时返回直接下游和本次引用查询的范围提示。

        Parameters
        ----------
        target_id : str
            要检查的上游数据集 ID。

        Returns
        -------
        tuple[list[ScopedId], Optional[str]]
            第一项为引用列表。第二项为范围受限的提示，无提示时为 None。

        Raises
        ------
        ValueError
            标识格式不合法。

        Notes
        -----
        有警告时，即使列表为空，也不能推断全机没有引用。自定义私有库路径不在跨用户自动发现范围内。

        Examples
        --------
        >>> refs, warning = svc.reference_report("raw@v1")
        >>> [r.id for r in refs], warning
        (['clean@v1'], None)

        示例只使用私有库。查询全局 ID 且未启用审计时，第二项会提示未包含其他用户的私有登记。"""
