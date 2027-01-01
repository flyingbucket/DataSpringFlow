use super::{DSFService, promote};
use crate::{
    DsfError,
    backend::{
        BackendAddr, BackendRef, BackendResult as Result, DatasetBackend, GlobalBackendAddr,
    },
    config::AppConfig,
    query::{FilePage, Plan, Session, Table},
    view::{self, Coverage, Definition, Group, SavedView, Scope, Selection},
};

fn global_only(def: &Definition) -> Result<()> {
    if def.plan.scope != Scope::Global {
        return Err(DsfError::InvalidInput(
            "global views require scope global".into(),
        ));
    }
    Ok(())
}
impl DSFService {
    pub(super) fn definition_writer(
        &self,
        target: Option<&BackendAddr>,
    ) -> Result<&crate::backend::SqliteBackend> {
        let db = self.backend.sqlite_by_addr(target)?;
        if matches!(target, Some(BackendAddr::Global { .. })) {
            let Some((GlobalBackendAddr::Sqlite { config_path }, _)) =
                &self.backend.local_global_be
            else {
                return Err(DsfError::BackendNotFound);
            };
            let cfg = AppConfig::read(config_path)?;
            if cfg.backend.private_sqlite_cfg.db_path != db.db_path()? {
                return Err(DsfError::InvalidInput(
                    "global registry path changed".into(),
                ));
            }
            promote::require_admin(&cfg.global_groups())?;
        }
        Ok(db)
    }
    /// A read-only snapshot of the registries in this scope. Private
    /// registrations hide global ones with the same ID.
    fn session(&self, scope: Scope) -> Result<Session> {
        let mut registries = Vec::new();
        if scope != Scope::Global {
            let db = &self.backend.private_be;
            registries.push((db.db_path()?, "private"));
        }
        if scope != Scope::Private {
            if let Some((_, db)) = &self.backend.local_global_be {
                registries.push((db.db_path()?, "global"));
            } else if scope == Scope::Global {
                return Err(if self.backend.global_denied {
                    DsfError::PermissionDenied {
                        message: "global registry".into(),
                    }
                } else {
                    DsfError::BackendNotFound
                });
            }
        }
        Session::open(&registries, self.backend.private_be.busy_timeout())
    }
    /// Run a query. Rows come back in no particular order.
    pub fn collect(&self, plan: &Plan) -> Result<Table> {
        plan.verify()?;
        self.session(plan.scope)?.collect(plan)
    }
    /// The first `keep` rows of a query and its number of rows, stopped with
    /// `DsfError::QueryStopped` once it has run for `limit`. For a reader that
    /// shows the beginning of a result and must not hold all of it.
    pub fn collect_first(
        &self,
        plan: &Plan,
        keep: usize,
        limit: std::time::Duration,
    ) -> Result<(Table, usize)> {
        plan.verify()?;
        self.session(plan.scope)?.collect_first(plan, keep, limit)
    }
    pub fn view_import(
        &self,
        def: &Definition,
        overwrite: bool,
        target: Option<&BackendAddr>,
    ) -> Result<bool> {
        let db = self.definition_writer(target)?;
        if db
            .get_view(&def.name)?
            .is_some_and(|v| v.definition == *def)
        {
            return Ok(false);
        }
        self.view_create(def, overwrite, target)?;
        Ok(true)
    }
    pub fn view_create(
        &self,
        def: &Definition,
        overwrite: bool,
        target: Option<&BackendAddr>,
    ) -> Result<Coverage> {
        let db = self.definition_writer(target)?;
        if matches!(target, Some(BackendAddr::Global { .. })) {
            global_only(def)?
        }
        def.validate()?;
        let report = self.session(def.plan.scope)?.coverage(&def.plan)?;
        db.save_view(def, overwrite)?;
        Ok(report)
    }
    pub fn view_delete(&self, name: &str, target: Option<&BackendAddr>) -> Result<()> {
        self.definition_writer(target)?.delete_view(name)
    }
    pub fn view_list(&self, target: Option<&BackendAddr>) -> Result<Vec<SavedView>> {
        let mut out = Vec::new();
        let mut append = |db: BackendRef<'_>, source: &str| -> Result<()> {
            for mut v in db.list_views()? {
                v.source = source.to_owned();
                out.push(v)
            }
            Ok(())
        };
        match target {
            Some(t) => append(
                self.backend.get_backend_by_addr(Some(t))?,
                if matches!(t, BackendAddr::Global { .. }) {
                    "global"
                } else {
                    "private"
                },
            )?,
            None => {
                append(&self.backend.private_be, "private")?;
                if let Some((_, db)) = &self.backend.local_global_be {
                    append(db, "global")?;
                }
            }
        }
        Ok(out)
    }
    pub fn view_definition(&self, name: &str, global: bool) -> Result<Definition> {
        if !global && let Some(v) = self.backend.private_be.get_view(name)? {
            return Ok(v.definition);
        }
        if let Some((_, db)) = &self.backend.local_global_be
            && let Some(v) = db.get_view(name)?
        {
            global_only(&v.definition)?;
            return Ok(v.definition);
        }
        Err(view::missing(name))
    }
    pub fn view_show(&self, name: &str, global: bool, sel: Selection<'_>) -> Result<Group> {
        let plan = self.view_definition(name, global)?.plan;
        self.session(plan.scope)?
            .panel(&plan, sel.at, sel.depth, sel.members)
    }
    /// A page of the files selected by a view, optionally below a group path.
    pub fn view_files(
        &self,
        name: &str,
        global: bool,
        at: &[String],
        search: &str,
        (offset, limit): (u64, u64),
    ) -> Result<FilePage> {
        let plan = self.view_definition(name, global)?.plan;
        self.session(plan.scope)?
            .files(&plan, at, search, offset, limit)
    }
}
