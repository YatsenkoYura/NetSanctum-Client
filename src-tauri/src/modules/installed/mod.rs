//! Modules installed from a file, next to the ones compiled in.
//!
//! Such a module is a set of pages. It runs in the same isolated view as an
//! offline package, with no Tauri command, and reaches the client only through
//! `api`, with only the permissions the person has switched on for it (`grants`).
//!
//! On disk: `modules/<id>/module.nsp` is the program and `modules/<id>/data.sqlite`
//! what it keeps. They are apart so that an update never touches the data.

pub mod api;
pub mod grants;
pub mod package;
pub mod records;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, State};

use super::ModuleSettings;
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use api::ModuleApi;
use grants::Grants;
use package::{Manifest, Permission};

const STAGING_PREFIX: &str = ".incoming-";

/// Taken by the client's own sections in the interface.
const RESERVED: [&str; 5] = ["packages", "downloads", "drive", "node", "modules"];

fn storage(error: impl std::fmt::Display) -> AppError {
    AppError::Storage(error.to_string())
}

fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("modules")
}

/// The module's directory. The id is checked because it becomes a path.
fn directory(data_dir: &Path, id: &str) -> AppResult<PathBuf> {
    if !package::is_valid_id(id) {
        return Err(AppError::ModuleMissing);
    }
    Ok(root(data_dir).join(id))
}

fn program(data_dir: &Path, id: &str) -> AppResult<PathBuf> {
    let path = directory(data_dir, id)?.join("module.nsp");
    if path.is_file() {
        Ok(path)
    } else {
        Err(AppError::ModuleMissing)
    }
}

pub fn exists(data_dir: &Path, id: &str) -> bool {
    program(data_dir, id).is_ok()
}

/// Files of an installation that was never answered.
pub fn prepare(data_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(root(data_dir)) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(STAGING_PREFIX)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Installed {
    pub title: String,
    pub description: String,
    pub version: String,
    /// What the module asks for.
    pub permissions: Vec<Permission>,
    /// What of that is switched on.
    pub granted: Vec<Permission>,
    /// The file no longer reads; it can still be removed or replaced.
    pub broken: bool,
}

/// Every installed module by id, in the order of their titles.
pub fn list(data_dir: &Path, grants: &Grants) -> Vec<(String, Installed)> {
    let Ok(entries) = std::fs::read_dir(root(data_dir)) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_str()?.to_owned();
            let path = program(data_dir, &id).ok()?;
            let read = package::read_manifest(&path)
                .and_then(|manifest| Ok((manifest, package::fingerprint(&path)?)));
            let installed = match read {
                Ok((manifest, fingerprint)) if manifest.id == id => Installed {
                    granted: manifest
                        .permissions
                        .iter()
                        .copied()
                        .filter(|permission| grants.allows(&id, &fingerprint, *permission))
                        .collect(),
                    title: manifest.title,
                    description: manifest.description,
                    version: manifest.version,
                    permissions: manifest.permissions,
                    broken: false,
                },
                _ => Installed {
                    title: id.clone(),
                    description: String::new(),
                    version: String::new(),
                    permissions: Vec::new(),
                    granted: Vec::new(),
                    broken: true,
                },
            };
            Some((id, installed))
        })
        .collect();
    found.sort_by(|left, right| (&left.1.title, &left.0).cmp(&(&right.1.title, &right.0)));
    found
}

/// A checked package waiting for the person's answer. The client keeps its own
/// copy, so what is installed is what was shown; dropping this deletes it.
struct Pending {
    file: tempfile::TempPath,
    manifest: Manifest,
}

#[derive(Default)]
pub struct Installer(Mutex<Option<Pending>>);

#[derive(Debug, Serialize)]
pub struct Offer {
    id: String,
    title: String,
    description: String,
    version: String,
    permissions: Vec<Permission>,
    /// Set when this replaces an installed module.
    installed_version: Option<String>,
}

fn stage(data_dir: &Path, source: &Path) -> AppResult<(Pending, Offer)> {
    let root = root(data_dir);
    std::fs::create_dir_all(&root).map_err(storage)?;
    let input = std::fs::File::open(source).map_err(storage)?;
    let mut copy = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempfile_in(&root)
        .map_err(storage)?;
    let copied =
        std::io::copy(&mut input.take(package::MAX_PACKAGE + 1), &mut copy).map_err(storage)?;
    if copied > package::MAX_PACKAGE {
        return Err(AppError::InvalidModule("больше 64 МБ".into()));
    }
    copy.as_file().sync_all().map_err(storage)?;
    let file = copy.into_temp_path();
    let manifest = package::verify(&file)?;
    if RESERVED.contains(&manifest.id.as_str()) || super::find(&manifest.id).is_some() {
        return Err(AppError::InvalidModule(format!(
            "имя «{}» занято самим клиентом",
            manifest.id
        )));
    }
    let installed_version = program(data_dir, &manifest.id).ok().map(|path| {
        package::read_manifest(&path).map_or_else(|_| String::new(), |present| present.version)
    });
    let offer = Offer {
        id: manifest.id.clone(),
        title: manifest.title.clone(),
        description: manifest.description.clone(),
        version: manifest.version.clone(),
        permissions: manifest.permissions.clone(),
        installed_version,
    };
    Ok((Pending { file, manifest }, offer))
}

/// Whatever was allowed before is taken away first: the new file has to be
/// allowed on its own.
fn install(data_dir: &Path, grants: &Grants, pending: Pending) -> AppResult<()> {
    let id = pending.manifest.id;
    grants.forget(&id)?;
    let directory = directory(data_dir, &id)?;
    std::fs::create_dir_all(&directory).map_err(storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .map_err(storage)?;
    }
    pending
        .file
        .persist(directory.join("module.nsp"))
        .map_err(storage)
}

fn uninstall(data_dir: &Path, grants: &Grants, id: &str, with_data: bool) -> AppResult<()> {
    let path = program(data_dir, id)?;
    grants.forget(id)?;
    if with_data {
        std::fs::remove_dir_all(directory(data_dir, id)?).map_err(storage)
    } else {
        std::fs::remove_file(path).map_err(storage)
    }
}

/// What the gateway needs to serve one module.
pub fn load(data_dir: &Path, grants: &Arc<Grants>, id: &str) -> AppResult<(PathBuf, ModuleApi)> {
    let path = program(data_dir, id)?;
    let manifest = package::read_manifest(&path)?;
    if manifest.id != id {
        return Err(AppError::InvalidModule("файл от другого модуля".into()));
    }
    let api = ModuleApi {
        fingerprint: package::fingerprint(&path)?,
        grants: grants.clone(),
        database: directory(data_dir, id)?.join("data.sqlite"),
        records: Mutex::new(None),
        manifest,
    };
    Ok((path, api))
}

/// End the module's session: its page, if one is still open, gets nothing more.
pub async fn close(state: &AppState, id: &str) {
    if let Ok(gateway) = state.offline_gateway().await {
        gateway.close_module(id).await;
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?
}

/// Check a module file and say what it is. On Android the system picker opens
/// and `path` is ignored; `None` means it was dismissed.
#[tauri::command]
pub async fn offer_module(
    app: AppHandle,
    state: State<'_, AppState>,
    installer: State<'_, Installer>,
    path: Option<String>,
) -> AppResult<Option<Offer>> {
    let data_dir = state.data_dir().to_owned();
    #[cfg(target_os = "android")]
    let source = {
        let _ = path;
        match crate::mobile_node::pick_nsp_file(&app).await? {
            Some(copy) => copy,
            None => return Ok(None),
        }
    };
    #[cfg(not(target_os = "android"))]
    let source = {
        let _ = app;
        match path {
            Some(path) => PathBuf::from(path),
            None => return Ok(None),
        }
    };
    let outcome = {
        let source = source.clone();
        blocking(move || stage(&data_dir, &source)).await
    };
    #[cfg(target_os = "android")]
    crate::downloads::discard_device_copy(&source);
    let (pending, offer) = outcome?;
    *installer.0.lock().expect("installer lock") = Some(pending);
    Ok(Some(offer))
}

/// Install what `offer_module` showed, or drop it.
#[tauri::command]
pub async fn answer_module_offer(
    state: State<'_, AppState>,
    installer: State<'_, Installer>,
    grants: State<'_, Arc<Grants>>,
    id: String,
    accept: bool,
) -> AppResult<()> {
    let pending = installer.0.lock().expect("installer lock").take();
    if !accept {
        return Ok(());
    }
    let pending = pending
        .filter(|pending| pending.manifest.id == id)
        .ok_or_else(|| AppError::InvalidModule("выберите файл ещё раз".into()))?;
    close(&state, &id).await;
    let data_dir = state.data_dir().to_owned();
    let grants = grants.inner().clone();
    blocking(move || install(&data_dir, &grants, pending)).await
}

#[tauri::command]
pub async fn uninstall_module(
    state: State<'_, AppState>,
    settings: State<'_, ModuleSettings>,
    grants: State<'_, Arc<Grants>>,
    id: String,
    with_data: bool,
) -> AppResult<()> {
    close(&state, &id).await;
    let data_dir = state.data_dir().to_owned();
    let (removed, grants) = (id.clone(), grants.inner().clone());
    blocking(move || uninstall(&data_dir, &grants, &removed, with_data)).await?;
    // Installed again later, it starts switched on like any other.
    settings.set_enabled(&id, true)
}

/// A switch in the module's settings. Only what the module asks for can be
/// allowed, and only for the package installed right now.
#[tauri::command]
pub async fn set_module_permission(
    state: State<'_, AppState>,
    grants: State<'_, Arc<Grants>>,
    id: String,
    permission: Permission,
    allowed: bool,
) -> AppResult<()> {
    let data_dir = state.data_dir().to_owned();
    let grants = grants.inner().clone();
    blocking(move || switch(&data_dir, &grants, &id, permission, allowed)).await
}

fn switch(
    data_dir: &Path,
    grants: &Grants,
    id: &str,
    permission: Permission,
    allowed: bool,
) -> AppResult<()> {
    let path = program(data_dir, id)?;
    if !package::read_manifest(&path)?
        .permissions
        .contains(&permission)
    {
        return Err(AppError::InvalidModule("модуль этого не просит".into()));
    }
    grants.set(id, &package::fingerprint(&path)?, permission, allowed)
}

#[tauri::command]
pub async fn open_module(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: State<'_, ModuleSettings>,
    grants: State<'_, Arc<Grants>>,
    id: String,
) -> AppResult<()> {
    if !settings.is_enabled(&id) {
        return Err(AppError::ModuleDisabled);
    }
    let data_dir = state.data_dir().to_owned();
    let grants = grants.inner().clone();
    let (path, api) = blocking(move || load(&data_dir, &grants, &id)).await?;
    let (id, title) = (api.manifest.id.clone(), api.manifest.title.clone());
    let access = state
        .offline_gateway()
        .await?
        .activate_module(path, api)
        .await?;
    crate::downloads::show_offline(&app, &id, &title, &title, true, access).await
}

#[cfg(test)]
mod tests;
