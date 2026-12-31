use super::{DSFService, promote};
use crate::{
    DsfError,
    backend::{
        BackendAddr, BackendRef, BackendResult as Result, DatasetBackend, GlobalBackendAddr,
    },
    config::AppConfig,
    core::MetaData,
    view::{self, Coverage, Definition, Group, SavedView, Scope, Selection},
};
use std::collections::BTreeMap;

fn global_only(def: &Definition) -> Result<()> {
    if def.scope != Scope::Global {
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
    fn view_rows(&self, scope: Scope) -> Result<Vec<MetaData>> {
        let mut rows = BTreeMap::new();
        if scope != Scope::Private {
            if let Some((_, db)) = &self.backend.local_global_be {
                for row in db.view_metadata()? {
                    rows.insert(row.id(), row);
                }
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
        if scope != Scope::Global {
            for row in self.backend.private_be.view_metadata()? {
                rows.insert(row.id(), row);
            }
        }
        Ok(rows.into_values().collect())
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
        let plan = def.compile()?;
        let (_, report) = plan.evaluate(
            self.view_rows(def.scope)?,
            def,
            Selection {
                depth: Some(0),
                ..Default::default()
            },
        )?;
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
        self.group(&self.view_definition(name, global)?, sel)
    }
    pub fn group(&self, def: &Definition, sel: Selection<'_>) -> Result<Group> {
        let plan = def.compile()?;
        Ok(plan.evaluate(self.view_rows(def.scope)?, def, sel)?.0)
    }
}
