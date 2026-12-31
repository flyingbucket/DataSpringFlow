use dsf_core::core::{DSFDataSet, DataSetBusyStatus, DataSetStatus, DataSetVerifyRes, MetaData};
use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyType;
use serde::Serialize;
use std::fmt;

#[pyclass(name = "DatasetStatus", from_py_object)]
#[derive(Clone, PartialEq, Eq)]
pub struct PyDataSetStatus {
    pub inner: DataSetStatus,
}

impl fmt::Debug for PyDataSetStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.inner {
            DataSetStatus::Healthy => write!(f, "DatasetStatus.Healthy"),
            DataSetStatus::Broken => write!(f, "DatasetStatus.Broken"),
            DataSetStatus::BrokenDeps => write!(f, "DatasetStatus.BrokenDeps"),
            DataSetStatus::Unverified => write!(f, "DatasetStatus.Unverified"),
            DataSetStatus::Busy(b) => write!(f, "DatasetStatus.Busy({:?})", b),
        }
    }
}

impl From<DataSetStatus> for PyDataSetStatus {
    fn from(status: DataSetStatus) -> Self {
        PyDataSetStatus { inner: status }
    }
}

impl From<PyDataSetStatus> for DataSetStatus {
    fn from(status: PyDataSetStatus) -> Self {
        status.inner
    }
}

/// Python binding for DataSetBusyStatus
#[pyclass(name = "BusyStatus", eq, eq_int, from_py_object)]
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub enum PyDataSetBusyStatus {
    Free,
    Reading,
    Modifying,
    Deleting,
    Creating,
}

impl fmt::Debug for PyDataSetBusyStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            PyDataSetBusyStatus::Free => "DataSetBusyStatus.Free",
            PyDataSetBusyStatus::Reading => "DataSetBusyStatus.Reading",
            PyDataSetBusyStatus::Modifying => "DataSetBusyStatus.Modifying",
            PyDataSetBusyStatus::Deleting => "DataSetBusyStatus.Deleting",
            PyDataSetBusyStatus::Creating => "DataSetBusyStatus.Creating",
        };
        write!(f, "{}", s)
    }
}

impl From<DataSetBusyStatus> for PyDataSetBusyStatus {
    fn from(busy: DataSetBusyStatus) -> Self {
        match busy {
            DataSetBusyStatus::Free => PyDataSetBusyStatus::Free,
            DataSetBusyStatus::Reading => PyDataSetBusyStatus::Reading,
            DataSetBusyStatus::Modifying => PyDataSetBusyStatus::Modifying,
            DataSetBusyStatus::Deleting => PyDataSetBusyStatus::Deleting,
            DataSetBusyStatus::Creating => PyDataSetBusyStatus::Creating,
        }
    }
}

impl From<PyDataSetBusyStatus> for DataSetBusyStatus {
    fn from(busy: PyDataSetBusyStatus) -> Self {
        match busy {
            PyDataSetBusyStatus::Free => DataSetBusyStatus::Free,
            PyDataSetBusyStatus::Reading => DataSetBusyStatus::Reading,
            PyDataSetBusyStatus::Modifying => DataSetBusyStatus::Modifying,
            PyDataSetBusyStatus::Deleting => DataSetBusyStatus::Deleting,
            PyDataSetBusyStatus::Creating => DataSetBusyStatus::Creating,
        }
    }
}

#[pymethods]
impl PyDataSetStatus {
    // 1. 显式导出静态属性（Class Attributes），让 Python 能够访问 DatasetStatus.Healthy 等
    #[classattr]
    #[allow(non_upper_case_globals)]
    const Healthy: Self = PyDataSetStatus {
        inner: DataSetStatus::Healthy,
    };

    #[classattr]
    #[allow(non_upper_case_globals)]
    const Broken: Self = PyDataSetStatus {
        inner: DataSetStatus::Broken,
    };

    #[classattr]
    #[allow(non_upper_case_globals)]
    const BrokenDeps: Self = PyDataSetStatus {
        inner: DataSetStatus::BrokenDeps,
    };

    #[classattr]
    #[allow(non_upper_case_globals)]
    const Unverified: Self = PyDataSetStatus {
        inner: DataSetStatus::Unverified,
    };

    // 2. 提供一个构造类方法来生成带参数的 Busy 状态：DatasetStatus.Busy(BusyStatus.Modifying)
    #[classmethod]
    #[pyo3(name = "Busy")]
    fn busy(_cls: &Bound<'_, PyType>, status: PyDataSetBusyStatus) -> Self {
        PyDataSetStatus {
            inner: DataSetStatus::Busy(status.into()),
        }
    }

    // 3. 必须实现 __eq__，否则 Python 中的 `res.status == DatasetStatus.Healthy` 无法正常比对
    fn __eq__(&self, other: &Self) -> bool {
        self.inner == other.inner
    }

    // 4. 实现 __repr__ 让终端打印错误日志时更易读
    fn __repr__(&self) -> String {
        format!("{:?}", self.inner)
    }
}

/// Python binding for DatasetVerifyRes
#[pyclass(name = "DataSetVerifyRes", skip_from_py_object)]
#[derive(Clone, Debug)]
pub struct PyDataSetVerifyRes {
    #[pyo3(get)]
    pub status: PyDataSetStatus,
    #[pyo3(get)]
    pub dep_status: Vec<PyDataSetStatus>,
    #[pyo3(get)]
    pub mode: String,
    diff: Option<dsf_core::core::DiffReport>,
}

#[pymethods]
impl PyDataSetVerifyRes {
    #[new]
    pub fn new(status: PyDataSetStatus, dep_status: Vec<PyDataSetStatus>) -> Self {
        Self {
            status,
            dep_status,
            mode: "full".into(),
            diff: None,
        }
    }
    #[getter]
    fn diff(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        json_object(py, &self.diff)
    }

    fn __repr__(&self) -> String {
        format!("{:#?}", self)
    }
}

impl From<DataSetVerifyRes> for PyDataSetVerifyRes {
    fn from(res: DataSetVerifyRes) -> Self {
        PyDataSetVerifyRes {
            status: res.status.into(),
            mode: res.mode.as_str().into(),
            diff: res.diff,
            dep_status: res.dep_status.into_iter().map(Into::into).collect(),
        }
    }
}

/// Python binding for MetaData
#[pyclass(name = "MetaData", skip_from_py_object)]
#[derive(Clone, Debug, Serialize)]
pub struct PyMetaData {
    #[pyo3(get)]
    pub name: String,
    #[pyo3(get)]
    pub tag: String,
    #[pyo3(get)]
    pub hash: String,
    #[pyo3(get)]
    pub path: String,
    #[pyo3(get)]
    pub description_path: String,
    #[pyo3(get)]
    pub script_path: String,
    #[pyo3(get)]
    pub owner: String,
    #[pyo3(get)]
    pub dependencies: Vec<String>,
    #[pyo3(get)]
    pub busy_status: PyDataSetBusyStatus,
    extra: dsf_core::merkle::Extra,
    #[pyo3(get)]
    pub merkle_version: u32,
    #[pyo3(get)]
    pub sha256_enabled: bool,
    #[pyo3(get)]
    pub file_count: Option<u64>,
    #[pyo3(get)]
    pub total_bytes: Option<u64>,
    #[pyo3(get)]
    pub created_at: Option<i64>,
    #[pyo3(get)]
    pub updated_at: Option<i64>,
    #[pyo3(get)]
    pub content_updated_at: Option<i64>,
    #[pyo3(get)]
    pub script_hash: Option<String>,
    #[pyo3(get)]
    pub script_commit: Option<String>,
    #[pyo3(get)]
    pub last_verified_at: Option<i64>,
    #[pyo3(get)]
    pub last_verify_status: Option<String>,
    #[pyo3(get)]
    pub last_verify_mode: Option<String>,
    #[pyo3(get)]
    pub busy_owner: Option<String>,
    #[pyo3(get)]
    pub busy_since: Option<i64>,
}

#[pymethods]
impl PyMetaData {
    #[getter]
    fn extra(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        json_object(py, &self.extra)
    }
    /// Returns the formatted dataset ID (e.g., "name@tag")
    pub fn id(&self) -> String {
        format!("{}@{}", self.name, self.tag)
    }

    fn __repr__(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|err| {
            let bt = std::backtrace::Backtrace::capture();
            log::warn!(
                "Failed to serialize MetaData to JSON: {}\nBacktrace:\n{}",
                err,
                bt
            );
            format!(
                "MetaData(name='{}', error='Failed to serialize on rust side when printing')",
                self.name
            )
        })
    }
}

impl From<MetaData> for PyMetaData {
    fn from(meta: MetaData) -> Self {
        PyMetaData {
            name: meta.name,
            tag: meta.tag,
            hash: meta.hash,
            path: meta.path.to_string_lossy().to_string(),
            description_path: meta.description_path.to_string_lossy().to_string(),
            script_path: meta.script_path.to_string_lossy().to_string(),
            owner: meta.owner,
            dependencies: meta.dependencies,
            extra: meta.extra,
            busy_status: meta.busy_status.into(),
            merkle_version: meta.merkle_version,
            sha256_enabled: meta.sha256_enabled,
            file_count: meta.file_count,
            total_bytes: meta.total_bytes,
            created_at: meta.created_at,
            updated_at: meta.updated_at,
            content_updated_at: meta.content_updated_at,
            script_hash: meta.script_hash,
            script_commit: meta.script_commit,
            last_verified_at: meta.last_verified_at,
            last_verify_status: meta.last_verify_status,
            last_verify_mode: meta.last_verify_mode,
            busy_owner: meta.busy_owner,
            busy_since: meta.busy_since,
        }
    }
}

/// Python binding for DSFDataSet
#[pyclass(name = "DSFDataset", skip_from_py_object)]
pub struct PyDSFDataSet {
    pub(crate) inner: DSFDataSet,
}

#[pymethods]
impl PyDSFDataSet {
    /// 获取当前数据集的元数据快照
    #[getter]
    pub fn metadata(&self) -> PyMetaData {
        self.inner.metadata.clone().into()
    }

    #[getter]
    pub fn detailed_status(&self) -> PyDataSetVerifyRes {
        self.inner.detailed_status.clone().into()
    }

    #[pyo3(signature = (_backend_auth, _show_diff=false))]
    pub fn verify(
        &mut self,
        _backend_auth: &Bound<'_, PyAny>, // 改为现代 PyO3 的 Bound 模式
        _show_diff: bool,
    ) -> PyResult<PyDataSetVerifyRes> {
        // 由于推荐走 Service 层，这里依然返回错误，但消除了参数提取问题和未使用的警告
        Err(PyRuntimeError::new_err(
            "Recommendation: Use DSFService.verify_deep() or service bindings for state synchronization.",
        ))
    }

    fn __repr__(&self) -> String {
        format!(
            "<DataSet id='{}' status='{:?}'>",
            self.inner.metadata.id(),
            self.inner.detailed_status.status
        )
    }
}
impl From<DSFDataSet> for PyDSFDataSet {
    fn from(ds: DSFDataSet) -> Self {
        PyDSFDataSet { inner: ds }
    }
}

pub fn json_object(py: Python<'_>, value: &impl Serialize) -> PyResult<Py<PyAny>> {
    let text = serde_json::to_string(value).map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
    Ok(py.import("json")?.call_method1("loads", (text,))?.unbind())
}
#[pyclass(name = "FileRow")]
pub struct PyFileRow(pub dsf_core::merkle::FileRow);
#[pymethods]
impl PyFileRow {
    #[getter]
    fn rel_path(&self) -> std::path::PathBuf {
        self.0.rel_path.clone()
    }
    #[getter]
    fn entry_type(&self) -> &'static str {
        use dsf_core::merkle::EntryType::*;
        match self.0.entry_type {
            File => "file",
            Dir => "dir",
            Symlink => "symlink",
        }
    }
    #[getter]
    fn size(&self) -> u64 {
        self.0.size
    }
    #[getter]
    fn mtime_ns(&self) -> i64 {
        self.0.mtime_ns
    }
    #[getter]
    fn content_hash(&self) -> String {
        dsf_core::utils::hashres_to_hex(self.0.content_hash)
    }
    #[getter]
    fn sha256(&self) -> Option<String> {
        self.0.sha256.map(dsf_core::utils::hashres_to_hex)
    }
    #[getter]
    fn digest_origin(&self) -> Option<&'static str> {
        self.0.origin.map(|o| o.as_str())
    }
    #[getter]
    fn digest_source(&self) -> Option<&str> {
        self.0.source.as_deref()
    }
    #[getter]
    fn extra(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        json_object(py, &self.0.extra)
    }
}

#[pyclass(name = "FileHit")]
pub struct PyFileHit(pub dsf_core::service::FileHit);
#[pymethods]
impl PyFileHit {
    #[getter]
    fn dataset_id(&self) -> &str {
        &self.0.dataset_id
    }
    #[getter]
    fn path(&self) -> std::path::PathBuf {
        self.0.path.clone()
    }
    #[getter]
    fn rel_path(&self) -> std::path::PathBuf {
        self.0.rel_path.clone()
    }
    #[getter]
    fn size(&self) -> u64 {
        self.0.size
    }
    #[getter]
    fn content_hash(&self) -> &str {
        &self.0.content_hash
    }
    #[getter]
    fn sha256(&self) -> Option<&str> {
        self.0.sha256.as_deref()
    }
    #[getter]
    fn extra(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        json_object(py, &self.0.extra)
    }
}
