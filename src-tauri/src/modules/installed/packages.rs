//! The library of NSP packages for a module that may use it. A page gets ids and
//! contents, never a place on the disk. A sealed package is given as it lies
//! here: its key stays with the client.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::nsp_store;

#[derive(Debug, Serialize)]
pub struct Package {
    pub id: String,
    /// Null for a sealed package without a name.
    pub title: Option<String>,
    pub sealed: bool,
    pub size: u64,
    pub added_at: u64,
    /// The module of the node it was made by, `vault` for one.
    pub module: Option<String>,
    pub revision: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct Added {
    pub id: String,
    /// False when the same package was here already.
    pub added: bool,
}

pub fn list(data_dir: &Path) -> AppResult<Vec<Package>> {
    let records = nsp_store::list_packages(data_dir)?;
    Ok(records
        .into_iter()
        .map(|record| Package {
            title: record.display_alias.or(record.package_title),
            sealed: record.is_sealed,
            size: record.file_size,
            added_at: record.added_at,
            module: record.module_id,
            revision: record.package_revision,
            id: record.container_id,
        })
        .collect())
}

pub fn file(data_dir: &Path, id: &str) -> AppResult<Option<PathBuf>> {
    let record = nsp_store::find_package(data_dir, id)?;
    Ok(record.map(|record| PathBuf::from(record.file_path)))
}

/// The library takes the title of a sealed package from the name of its file.
pub fn file_name(wanted: &str) -> String {
    let kept: String = wanted
        .chars()
        .filter(|c| !c.is_control() && !r#"/\:*?"<>|"#.contains(*c))
        .take(80)
        .collect();
    let kept = kept.trim_matches(['.', ' ']);
    format!("{}.nsp", if kept.is_empty() { "package" } else { kept })
}

/// The same checks as for a file the person imports. A new revision takes the
/// place of the one that is here, so that is a deletion too.
pub fn add(data_dir: &Path, source: &Path, may_replace: bool) -> AppResult<Added> {
    let new = nsp_store::read_package_metadata(source);
    let replaces = |record: &nsp_store::PackageRecord| {
        new.package_id.is_some()
            && record.package_id == new.package_id
            && record.node_origin == new.node_origin
    };
    if !may_replace
        && let Some(old) = nsp_store::list_packages(data_dir)?
            .iter()
            .find(|r| replaces(r))
    {
        let same = crate::nsp2::NspReader::open(source)
            .is_ok_and(|reader| reader.inspect().container_id == old.container_id);
        if !same {
            return Err(AppError::InvalidModule(
                "пакет заменил бы имеющийся, а удалять модулю не разрешено".into(),
            ));
        }
    }
    match crate::downloads::import_nsp_file(data_dir, source) {
        Ok(record) => Ok(Added {
            id: record.container_id,
            added: true,
        }),
        Err(AppError::AlreadyExists(id)) => Ok(Added { id, added: false }),
        Err(error) => Err(error),
    }
}
