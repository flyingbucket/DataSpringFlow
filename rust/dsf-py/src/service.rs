use super::core::{PyFileRow, json_object};
use dsf_core::{
    DsfError,
    backend::BackendResult,
    merkle::{Extra, HashOptions, ProgressEvent, VerifyMode},
};
use pyo3::exceptions::*;
use std::io;

fn error(e: DsfError) -> PyErr {
    use io::ErrorKind::*;
    let text = e.to_string();
    if matches!(e, DsfError::CheckFailed { .. }) {
        return CheckError::new_err(text);
    }
    match e.kind() {
        NotFound => PyFileNotFoundError::new_err(text),
        AlreadyExists => PyFileExistsError::new_err(text),
        InvalidInput => PyValueError::new_err(text),
        PermissionDenied => PyPermissionError::new_err(text),
        Unsupported => PyNotImplementedError::new_err(text),
        _ if matches!(e, DsfError::Io { .. }) => PyIOError::new_err(text),
        _ => PyRuntimeError::new_err(text),
    }
}
fn query(service: Bound<'_, PyDSFService>, source: &str, scope: &str) -> PyResult<Py<PyAny>> {
    scope.parse::<dsf_core::view::Scope>().map_err(error)?;
    let class = service.py().import("pydsf.query")?.getattr("Query")?;
    Ok(class.call1((service, source, scope))?.unbind())
}
fn parse<T: serde::de::DeserializeOwned>(value: &Bound<'_, PyAny>) -> PyResult<T> {
    let text: String = value
        .py()
        .import("json")?
        .call_method1("dumps", (value,))?
        .extract()?;
    serde_json::from_str(&text).map_err(|e| PyValueError::new_err(e.to_string()))
}
fn run<T: Send>(
    py: Python<'_>,
    mode: &str,
    jobs: Option<usize>,
    progress: Option<Py<PyAny>>,
    f: impl FnOnce(HashOptions<'_>) -> BackendResult<T> + Send,
) -> PyResult<T> {
    let mode = match mode {
        "quick" => VerifyMode::Quick,
        "full" => VerifyMode::Full,
        _ => return Err(PyValueError::new_err("mode must be quick or full")),
    };
    let callback = |p: ProgressEvent| -> io::Result<()> {
        if let Some(cb) = &progress {
            Python::attach(|py| cb.call1(py, (json_object(py, &p)?,))).map_err(io::Error::other)?;
        }
        Ok(())
    };
    let opts = HashOptions {
        retries: None,
        mode,
        jobs,
        progress: progress
            .as_ref()
            .map(|_| &callback as &dsf_core::merkle::Progress<'_>),
    };
    py.detach(move || f(opts)).map_err(error)
}

use pyo3::prelude::*;
use std::path::PathBuf;

use super::core::{PyDataSetBusyStatus, PyDataSetVerifyRes};
use super::router::{PyBackendAddr, PyScopedId, PyScopedMetaData, ToPyVec};
use dsf_core::backend::{VersionCheck, build_configured, effective_config, global_version};
pyo3::create_exception!(pydsf, DsfVersionWarning, PyUserWarning);
pyo3::create_exception!(pydsf, CheckError, PyException);
use dsf_core::query::Plan;
use dsf_core::service::{DSFService, RegisterOptions};
use dsf_core::view::{Definition, Selection, path};

/// Python binding for DSFService
#[pyclass(name = "DSFService")]
pub struct PyDSFService {
    inner: DSFService,
}

#[pymethods]
impl PyDSFService {
    /// Initializes the service by automatically detecting and building the backend.
    #[new]
    pub fn new(py: Python<'_>) -> PyResult<Self> {
        use std::sync::atomic::{AtomicBool, Ordering};
        static WARNED: AtomicBool = AtomicBool::new(false);
        let config = effective_config().map_err(error)?;
        if !WARNED.load(Ordering::Relaxed)
            && let VersionCheck::Mismatch { local, global } = global_version(&config)
        {
            let message = format!(
                "pydsf {local} 与本机全局安装的 dsf {global} 版本不一致。更新命令为 python -m pip install /var/lib/dataspringflow/py/dataspringflow-{global}-*.whl"
            );
            py.import("warnings")?
                .call_method1("warn", (message, py.get_type::<DsfVersionWarning>(), 2))?;
            WARNED.store(true, Ordering::Relaxed);
        }
        let backend = build_configured(config).map_err(error)?;

        Ok(PyDSFService {
            inner: DSFService::new(backend),
        })
    }

    /// Run a query plan and return its rows as dictionaries.
    fn collect(&self, py: Python<'_>, plan: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let plan: Plan = parse(plan)?;
        let table = py.detach(|| self.inner.collect(&plan)).map_err(error)?;
        json_object(py, &table)
    }
    /// Start a query over registrations.
    #[pyo3(signature=(scope="all"))]
    fn datasets(slf: Bound<'_, Self>, scope: &str) -> PyResult<Py<PyAny>> {
        query(slf, "datasets", scope)
    }
    /// Start a query over registered files.
    #[pyo3(signature=(scope="all"))]
    fn files(slf: Bound<'_, Self>, scope: &str) -> PyResult<Py<PyAny>> {
        query(slf, "files", scope)
    }
    #[pyo3(signature=(name,plan,description=None,overwrite=false,target_backend=None))]
    fn view_create(
        &self,
        py: Python<'_>,
        name: String,
        plan: &Bound<'_, PyAny>,
        description: Option<String>,
        overwrite: bool,
        target_backend: Option<PyBackendAddr>,
    ) -> PyResult<Py<PyAny>> {
        // A query built in Python carries its plan.
        let plan = match plan.getattr("plan") {
            Ok(method) if method.is_callable() => method.call0()?,
            _ => plan.clone(),
        };
        let def = Definition::new(name, parse(&plan)?, description);
        let report = py
            .detach(|| {
                self.inner
                    .view_create(&def, overwrite, target_backend.as_ref().map(|a| &a.inner))
            })
            .map_err(error)?;
        json_object(py, &report)
    }
    /// The query of a saved view, to run it or to continue it.
    fn view(slf: Bound<'_, Self>, name: &str) -> PyResult<Py<PyAny>> {
        let py = slf.py();
        let plan = slf
            .borrow()
            .inner
            .view_definition(name, false)
            .map_err(error)?
            .plan;
        let class = py.import("pydsf.query")?.getattr("Query")?;
        let query = class.call_method1("_from_plan", (slf, json_object(py, &plan)?))?;
        Ok(query.unbind())
    }
    #[pyo3(signature=(target_backend=None))]
    fn view_list(
        &self,
        py: Python<'_>,
        target_backend: Option<PyBackendAddr>,
    ) -> PyResult<Py<PyAny>> {
        json_object(
            py,
            &self
                .inner
                .view_list(target_backend.as_ref().map(|a| &a.inner))
                .map_err(error)?,
        )
    }
    #[pyo3(signature=(name,at=None,depth=1,members=false))]
    fn view_show(
        &self,
        py: Python<'_>,
        name: &str,
        at: Option<&str>,
        depth: usize,
        members: bool,
    ) -> PyResult<Py<PyAny>> {
        let at = path(at);
        let tree = py
            .detach(|| {
                self.inner.view_show(
                    name,
                    false,
                    Selection {
                        at: &at,
                        depth: Some(depth),
                        members,
                    },
                )
            })
            .map_err(error)?;
        json_object(py, &tree)
    }
    #[pyo3(signature=(name,target_backend=None))]
    fn view_delete(&self, name: &str, target_backend: Option<PyBackendAddr>) -> PyResult<()> {
        self.inner
            .view_delete(name, target_backend.as_ref().map(|a| &a.inner))
            .map_err(error)
    }
    /// One page of the files a view selects, optionally below a group path.
    #[pyo3(signature=(name,at=None,search="",offset=0,limit=1000))]
    fn view_files(
        &self,
        py: Python<'_>,
        name: &str,
        at: Option<&str>,
        search: &str,
        offset: u64,
        limit: u64,
    ) -> PyResult<Py<PyAny>> {
        let at = path(at);
        let page = py
            .detach(|| {
                self.inner
                    .view_files(name, false, &at, search, (offset, limit))
            })
            .map_err(error)?;
        json_object(py, &page)
    }

    /// Query metadata for a specific dataset ID (e.g., "imagenet@v1.0")
    #[pyo3(signature = (id, target_backend=None))]
    pub fn query_meta(
        &self,
        id: &str,
        target_backend: Option<PyBackendAddr>,
    ) -> PyResult<Vec<PyScopedMetaData>> {
        let backend_ref = target_backend.as_ref().map(|py_addr| &py_addr.inner);
        let meta = self.inner.query_meta(id, backend_ref).map_err(error)?;
        Ok(meta.to_py_vec())
    }

    /// Register a new dataset with full options
    #[pyo3(signature = (name, tag, path, script_path, owner_nickname=None,dependencies=None, description_path=None, target_backend=None,force_heal=false,overwrite=false,deps_check="full",script_commit=None,extra=None,jobs=None,progress=None,sha256=false,files=None,measure=false))]
    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &self,
        name: String,
        tag: String,
        path: String,
        script_path: String,
        owner_nickname: Option<String>,
        dependencies: Option<Vec<String>>,
        description_path: Option<String>,
        target_backend: Option<PyBackendAddr>,
        force_heal: bool,
        overwrite: bool,
        py: Python<'_>,
        deps_check: &str,
        script_commit: Option<String>,
        extra: Option<&Bound<'_, pyo3::types::PyDict>>,
        jobs: Option<usize>,
        progress: Option<Py<PyAny>>,
        sha256: bool,
        files: Option<&Bound<'_, PyAny>>,
        measure: bool,
    ) -> PyResult<()> {
        let opts = RegisterOptions {
            name,
            tag,
            path: PathBuf::from(path),
            description_path: description_path.map(PathBuf::from),
            script_path: PathBuf::from(script_path),
            owner_nickname,
            dependencies: dependencies.unwrap_or_default(),
            force_heal,
            overwrite,
            sha256,
            deps_check: deps_check.parse().map_err(error)?,
            script_commit,
            extra: extra
                .map(|v| parse(v.as_any()))
                .transpose()?
                .unwrap_or_default(),
            files: files.map(parse).transpose()?,
            measure,
        };
        let backend_ref = target_backend.as_ref().map(|py_addr| &py_addr.inner);
        run(py, "full", jobs, progress, |options| {
            self.inner.register_with(opts, backend_ref, options)
        })
    }

    #[pyo3(signature=(id,target_backend=None,mode="full",jobs=None,progress=None))]
    fn update_merkle(
        &self,
        py: Python<'_>,
        id: &str,
        target_backend: Option<PyBackendAddr>,
        mode: &str,
        jobs: Option<usize>,
        progress: Option<Py<PyAny>>,
    ) -> PyResult<()> {
        run(py, mode, jobs, progress, |opts| {
            self.inner
                .update_with(id, target_backend.as_ref().map(|a| &a.inner), opts)
        })
    }

    /// Move selected private registrations to the local global registry. Pass None for all.
    #[pyo3(signature=(ids,keep=false,check="quick",dry_run=false))]
    fn promote(
        &self,
        py: Python<'_>,
        ids: Option<Vec<String>>,
        keep: bool,
        check: &str,
        dry_run: bool,
    ) -> PyResult<Py<PyAny>> {
        use dsf_core::service::{KEEP_WARNING, PromoteOptions};
        let opts = PromoteOptions {
            keep,
            check: check.parse().map_err(error)?,
            dry_run,
        };
        if keep {
            py.import("warnings")?
                .call_method1("warn", (KEEP_WARNING,))?;
        }
        let results = py
            .detach(|| self.inner.promote(ids.as_deref(), opts))
            .map_err(error)?;
        json_object(py, &results)
    }

    /// Delete dataset metadata from the global database
    #[pyo3(signature = (id, force=false,target_backend=None))]
    pub fn delete_metadata(
        &self,
        id: &str,
        force: bool,
        target_backend: Option<PyBackendAddr>,
    ) -> PyResult<()> {
        let backend_ref = target_backend.as_ref().map(|py_addr| &py_addr.inner);
        self.inner
            .delete_metadata(id, force, backend_ref)
            .map_err(error)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(id,show_diff=false,target_backend=None,mode="full",jobs=None,progress=None))]
    fn verify_self(
        &self,
        py: Python<'_>,
        id: &str,
        show_diff: bool,
        target_backend: Option<PyBackendAddr>,
        mode: &str,
        jobs: Option<usize>,
        progress: Option<Py<PyAny>>,
    ) -> PyResult<PyDataSetVerifyRes> {
        run(py, mode, jobs, progress, |opts| {
            self.inner.verify_self_with(
                id,
                show_diff,
                target_backend.as_ref().map(|a| &a.inner),
                opts,
            )
        })
        .map(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(id,show_diff=false,target_backend=None,mode="full",jobs=None,progress=None))]
    fn verify_deep(
        &self,
        py: Python<'_>,
        id: &str,
        show_diff: bool,
        target_backend: Option<PyBackendAddr>,
        mode: &str,
        jobs: Option<usize>,
        progress: Option<Py<PyAny>>,
    ) -> PyResult<PyDataSetVerifyRes> {
        run(py, mode, jobs, progress, |opts| {
            self.inner.verify_deep_with(
                id,
                show_diff,
                target_backend.as_ref().map(|a| &a.inner),
                opts,
            )
        })
        .map(Into::into)
    }
    /// List all metadata registered on this machine
    pub fn list_all_metadata(&self) -> PyResult<Vec<PyScopedMetaData>> {
        let metas = self.inner.list_all_metadata().map_err(error)?;
        Ok(metas.to_py_vec())
    }

    /// List all datasets that depend on <target_id>
    pub fn check_is_referenced(&self, target_id: &str) -> PyResult<Vec<PyScopedId>> {
        let ids = self.inner.check_is_referenced(target_id).map_err(error)?;

        if let Some(w) = ids.warning {
            log::warn!("{w}");
        }
        Ok(ids.references.to_py_vec())
    }
    fn reference_report(&self, target_id: &str) -> PyResult<(Vec<PyScopedId>, Option<String>)> {
        let report = self.inner.check_is_referenced(target_id).map_err(error)?;
        Ok((
            report.references.to_py_vec(),
            report.warning.map(str::to_owned),
        ))
    }

    #[pyo3(signature = (id, status, target_backend=None))]
    pub fn mark_status(
        &self,
        id: &str,
        status: PyDataSetBusyStatus,
        target_backend: Option<PyBackendAddr>,
    ) -> PyResult<()> {
        let backend_ref = target_backend.as_ref().map(|py_addr| &py_addr.inner);

        let busy_status: dsf_core::core::DataSetBusyStatus = status.into();
        // 调用核心服务
        self.inner
            .mark_status(id, busy_status, backend_ref)
            .map_err(error)?;
        Ok(())
    }

    #[pyo3(signature=(id,target_backend=None))]
    fn list_files(
        &self,
        id: &str,
        target_backend: Option<PyBackendAddr>,
    ) -> PyResult<Vec<PyFileRow>> {
        Ok(self
            .inner
            .list_files(id, target_backend.as_ref().map(|a| &a.inner))
            .map_err(error)?
            .into_iter()
            .map(PyFileRow)
            .collect())
    }
    #[pyo3(signature=(id,extra,target_backend=None))]
    fn set_extra(
        &self,
        id: &str,
        extra: &Bound<'_, pyo3::types::PyDict>,
        target_backend: Option<PyBackendAddr>,
    ) -> PyResult<()> {
        self.inner
            .set_extra(
                id,
                parse(extra.as_any())?,
                target_backend.as_ref().map(|a| &a.inner),
            )
            .map_err(error)
    }
    #[pyo3(signature=(id,changes,target_backend=None,*,merge=false))]
    fn set_file_extra(
        &self,
        id: &str,
        changes: &Bound<'_, PyAny>,
        target_backend: Option<PyBackendAddr>,
        merge: bool,
    ) -> PyResult<()> {
        // Extract paths with Python's filesystem protocol, preserving raw Unix
        // names from FileRow.rel_path. JSON conversion applies to annotations only.
        let rows = changes
            .try_iter()?
            .map(|item| -> PyResult<(PathBuf, Extra)> {
                let item = item?;
                Ok((
                    item.get_item("path")?.extract()?,
                    parse(&item.get_item("extra")?)?,
                ))
            })
            .collect::<PyResult<Vec<_>>>()?;
        let target = target_backend.as_ref().map(|a| &a.inner);
        if merge {
            self.inner.merge_file_extra(id, &rows, target)
        } else {
            self.inner.set_file_extra(id, &rows, target)
        }
        .map_err(error)
    }
    /// Read the recorded dependency graph, optionally verifying it first.
    #[pyo3(signature=(id, verify=None))]
    fn query_dependency_graph(
        &self,
        py: Python<'_>,
        id: &str,
        verify: Option<&str>,
    ) -> PyResult<Py<PyAny>> {
        let mode = match verify {
            Some("full") => Some(VerifyMode::Full),
            Some("quick") => Some(VerifyMode::Quick),
            None => None,
            _ => return Err(PyValueError::new_err("verify must be None, quick or full")),
        };
        let graph = py
            .detach(|| self.inner.query_dependency_graph(id, mode))
            .map_err(error)?;
        json_object(py, &dsf_api::WebGraphResponse::from(graph))
    }
    fn compare(&self, py: Python<'_>, a: &str, b: &str) -> PyResult<Py<PyAny>> {
        json_object(py, &self.inner.compare(a, b).map_err(error)?)
    }
    #[pyo3(signature=(id,target_backend=None))]
    fn unlock(&self, id: &str, target_backend: Option<PyBackendAddr>) -> PyResult<()> {
        let target = target_backend.as_ref().map(|a| &a.inner);
        let current = self.inner.activity(id, target).map_err(error)?;
        self.inner.unlock(&current, target).map_err(error)
    }
}
