//! Modules installed from a file, next to the ones compiled in.
//!
//! Such a module is a set of pages. It runs in the same isolated view as an
//! offline package, with no Tauri command, and reaches the client only through
//! `api`, with only the permissions the person has switched on for it (`grants`).
//!
//! On disk: `modules/<id>/module.nsp` is the program and `modules/<id>/data.sqlite`
//! what it keeps. They are apart so that an update never touches the data.

pub mod api;
pub mod background;
pub mod folders;
pub mod grants;
pub mod internet;
pub mod lan;
pub mod node;
pub mod package;
pub mod packages;
pub mod permissions;
pub mod records;
pub mod saved;
pub mod sync;
pub mod web;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use super::ModuleSettings;
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use api::ModuleApi;
use grants::Grants;
use package::Manifest;
use permissions::Permission;

const STAGING_PREFIX: &str = ".incoming-";

/// Taken by the client's own sections in the interface.
const RESERVED: [&str; 4] = ["packages", "downloads", "node", "modules"];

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
            let path = entry.path();
            let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir_all(&path));
        }
    }
}

fn ids(data_dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(root(data_dir)).into_iter().flatten();
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|id| exists(data_dir, id))
        .collect()
}

/// A permission a module asks for.
#[derive(Debug, Serialize)]
pub struct Asked {
    pub id: Permission,
    /// Why, in the words of its author.
    pub reason: String,
    pub granted: bool,
    pub last_used: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct Installed {
    pub title: String,
    pub description: String,
    pub version: String,
    pub permissions: Vec<Asked>,
    /// Where on the node it goes with permissions for it.
    pub node: Vec<String>,
    /// The sites it reaches with `internet`.
    pub internet: Vec<String>,
    /// Why the last exchange of its records with the node failed.
    pub sync_error: Option<String>,
    /// The file no longer reads; it can still be removed or replaced.
    pub broken: bool,
}

/// Every installed module by id, in the order of their titles.
pub fn list(data_dir: &Path, grants: &Grants) -> Vec<(String, Installed)> {
    let mut found: Vec<_> = ids(data_dir)
        .into_iter()
        .filter_map(|id| {
            let path = program(data_dir, &id).ok()?;
            let read = package::read_manifest(&path)
                .and_then(|manifest| Ok((manifest, package::fingerprint(&path)?)));
            let installed = match read {
                Ok((manifest, fingerprint)) if manifest.id == id => Installed {
                    permissions: manifest
                        .permissions
                        .into_iter()
                        .map(|(permission, reason)| Asked {
                            granted: grants.allows(&id, &fingerprint, permission),
                            last_used: grants.last_used(&id, permission),
                            id: permission,
                            reason,
                        })
                        .collect(),
                    title: manifest.title,
                    description: manifest.description,
                    version: manifest.version,
                    node: manifest.node,
                    internet: manifest.internet,
                    sync_error: None,
                    broken: false,
                },
                _ => Installed {
                    title: id.clone(),
                    description: String::new(),
                    version: String::new(),
                    permissions: Vec::new(),
                    node: Vec::new(),
                    internet: Vec::new(),
                    sync_error: None,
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
    permissions: BTreeMap<Permission, String>,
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
        data_dir: data_dir.to_owned(),
        database: directory(data_dir, id)?.join("data.sqlite"),
        records: Mutex::new(None),
        folders: Arc::new(folders::Folders::load(&directory(data_dir, id)?, data_dir)),
        node: node::NodeAccess::new(Box::new(|| Err(AppError::SessionMissing)))?,
        syncing: Arc::default(),
        request: None,
        app: None,
        choosing: tokio::sync::Mutex::new(()),
        background: false,
        lan: std::sync::OnceLock::new(),
        notified: Mutex::new(None),
        manifest,
    };
    Ok((path, api))
}

/// End the module's session: its page, if one is still open, gets nothing more.
pub async fn close(app: &AppHandle, state: &AppState, id: &str) {
    app.state::<Shown>().forget(app, id);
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
    app: AppHandle,
    state: State<'_, AppState>,
    installer: State<'_, Installer>,
    grants: State<'_, Arc<Grants>>,
    syncing: State<'_, Arc<sync::Syncing>>,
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
    close(&app, &state, &id).await;
    // The new file starts with nothing allowed, `background` included.
    background::stop(&app, &id).await;
    let data_dir = state.data_dir().to_owned();
    let (grants, syncing) = (grants.inner().clone(), syncing.inner().clone());
    blocking(move || {
        let _files = syncing.files.lock().expect("module files lock");
        install(&data_dir, &grants, pending)
    })
    .await
}

#[tauri::command]
pub async fn uninstall_module(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: State<'_, ModuleSettings>,
    grants: State<'_, Arc<Grants>>,
    syncing: State<'_, Arc<sync::Syncing>>,
    id: String,
    with_data: bool,
) -> AppResult<()> {
    close(&app, &state, &id).await;
    background::stop(&app, &id).await;
    let data_dir = state.data_dir().to_owned();
    let (removed, grants) = (id.clone(), grants.inner().clone());
    let syncing = syncing.inner().clone();
    blocking(move || {
        let _files = syncing.files.lock().expect("module files lock");
        uninstall(&data_dir, &grants, &removed, with_data)
    })
    .await?;
    // Android keeps what sites stored outside the module's directory.
    #[cfg(target_os = "android")]
    if with_data {
        crate::mobile_node::web(&app, "", None, 0, &id, String::new()).await?;
    }
    // Installed again later, it starts switched on like any other.
    settings.set_enabled(&id, true)
}

/// A switch in the module's settings. Only what the module asks for can be
/// allowed, and only for the package installed right now.
#[tauri::command]
pub async fn set_module_permission(
    state: State<'_, AppState>,
    app: AppHandle,
    grants: State<'_, Arc<Grants>>,
    id: String,
    permission: Permission,
    allowed: bool,
) -> AppResult<()> {
    if permission == Permission::Web && !allowed {
        web::close_all(&app);
    }
    let data_dir = state.data_dir().to_owned();
    let grants = grants.inner().clone();
    let module = id.clone();
    let switched = blocking(move || switch(&data_dir, &grants, &module, permission, allowed)).await;
    // The engine decides on the devices when the page opens, and a page that
    // already listens would go on: it starts again with the new answer.
    if matches!(
        permission,
        Permission::Microphone | Permission::Camera | Permission::Location
    ) {
        close(&app, &state, &id).await;
    }
    if permission == Permission::Background && switched.is_ok() {
        if allowed {
            background::start(&app, &id).await;
        } else {
            background::stop(&app, &id).await;
        }
    }
    if allowed {
        app.state::<Arc<sync::Syncing>>().wake();
    }
    switched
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
        .contains_key(&permission)
    {
        return Err(AppError::InvalidModule("модуль этого не просит".into()));
    }
    if !permission.about().supported {
        return Err(AppError::InvalidModule(
            "это разрешение пока не поддерживается".into(),
        ));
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
    if app.state::<Shown>().show_again(&app, &id) {
        return Ok(());
    }
    start(&app, &state, &grants, id, None).await
}

/// Open a module because something else asked: `request` is what for, and the
/// page finds it in `/_client/v1/module`.
pub async fn open_for(app: &AppHandle, id: &str, request: serde_json::Value) -> AppResult<()> {
    let state = app.state::<AppState>();
    if !exists(state.data_dir(), id) {
        return Err(AppError::ModuleMissing);
    }
    if !app.state::<ModuleSettings>().is_enabled(id) {
        return Err(AppError::ModuleDisabled);
    }
    let grants = app.state::<Arc<Grants>>();
    start(app, &state, &grants, id.to_owned(), Some(request)).await
}

/// What the isolated view is opened for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum View {
    /// An offline package of a node.
    Package,
    Module {
        /// It may open web pages. On Android its own page then cannot be held to
        /// the client's address: the proxy there is one for all views.
        web: bool,
        microphone: bool,
        camera: bool,
        location: bool,
    },
}

/// The module whose page is in the view, so that coming back to it does not
/// start it anew. On Android leaving the view closes it.
#[derive(Default)]
pub struct Shown(Mutex<Option<Opened>>);

struct Opened {
    id: String,
    /// It may use the microphone, the camera or the location.
    devices: bool,
}

impl Shown {
    #[cfg(not(mobile))]
    fn show_again(&self, app: &AppHandle, id: &str) -> bool {
        self.is(id)
            && app.get_webview("offline").is_some()
            && crate::window_chrome::show_content(app, crate::state::ActiveView::Offline).is_ok()
    }

    /// Its tab, if it has one: a module open in a tab is not started again.
    #[cfg(target_os = "android")]
    fn show_again(&self, app: &AppHandle, id: &str) -> bool {
        crate::mobile_node::focus_tab(app, &crate::mobile_node::module_tab(id), 0)
    }

    #[cfg(all(mobile, not(target_os = "android")))]
    fn show_again(&self, _app: &AppHandle, _id: &str) -> bool {
        false
    }

    /// The view is about to hold something else.
    pub fn clear(&self, app: &AppHandle) {
        *self.0.lock().expect("shown module lock") = None;
        web::close_all(app);
    }

    fn forget(&self, app: &AppHandle, id: &str) {
        // On a phone every module has a tab of its own, shown or not.
        #[cfg(target_os = "android")]
        crate::mobile_node::close_tabs(app, &crate::mobile_node::module_tab(id), "");
        if self.is(id) {
            self.clear(app);
            end_page(app);
        }
    }

    pub(crate) fn is(&self, id: &str) -> bool {
        let shown = self.0.lock().expect("shown module lock");
        shown.as_ref().is_some_and(|opened| opened.id == id)
    }

    /// The view is about to be hidden. A page that may hear the microphone, see
    /// through the camera or know the location does not stay behind: it would go
    /// on. True if it was ended.
    #[cfg(not(mobile))]
    pub fn leave(&self, app: &AppHandle) -> bool {
        let shown = self.0.lock().expect("shown module lock");
        let listens = shown.as_ref().is_some_and(|opened| opened.devices);
        drop(shown);
        if listens {
            self.clear(app);
            end_page(app);
        }
        listens
    }

    fn set(&self, id: &str, devices: bool) {
        *self.0.lock().expect("shown module lock") = Some(Opened {
            id: id.to_owned(),
            devices,
        });
    }
}

/// End the page. The view itself stays, hidden, until the next one opens. Not at
/// once, because this may be called by the view itself.
#[cfg(not(mobile))]
fn end_page(app: &AppHandle) {
    if let Some(view) = app.get_webview("offline") {
        let _ = view.hide();
        tauri::async_runtime::spawn(async move {
            let _ = view.navigate("about:blank".parse().expect("valid static URL"));
        });
    }
}

#[cfg(mobile)]
fn end_page(_app: &AppHandle) {}

async fn start(
    app: &AppHandle,
    state: &AppState,
    grants: &Arc<Grants>,
    id: String,
    request: Option<serde_json::Value>,
) -> AppResult<()> {
    let data_dir = state.data_dir().to_owned();
    let grants = grants.clone();
    let (path, mut api) = blocking(move || load(&data_dir, &grants, &id)).await?;
    let session = app.clone();
    api.node = node::NodeAccess::new(Box::new(move || {
        session.state::<AppState>().download_session()
    }))?;
    let devices = [
        Permission::Microphone,
        Permission::Camera,
        Permission::Location,
    ];
    let devices: Vec<Permission> = devices
        .into_iter()
        .filter(|device| api.allows(*device))
        .collect();
    // There is no telling when the page uses them: count it from the opening.
    #[cfg(mobile)]
    if !devices.is_empty() {
        api.grants.used(&api.manifest.id, &devices);
    }
    api.syncing = app.state::<Arc<sync::Syncing>>().inner().clone();
    // What other devices added may be on its way by the time the page looks.
    api.syncing.wake();
    api.request = request;
    api.app = Some(app.clone());
    let kind = View::Module {
        web: api.allows(Permission::Web),
        microphone: devices.contains(&Permission::Microphone),
        camera: devices.contains(&Permission::Camera),
        location: devices.contains(&Permission::Location),
    };
    let (id, title) = (api.manifest.id.clone(), api.manifest.title.clone());
    let access = state
        .offline_gateway()
        .await?
        .activate_module(path, api)
        .await?;
    crate::downloads::show_offline(app, &id, &title, &title, kind, access).await?;
    app.state::<Shown>().set(&id, !devices.is_empty());
    Ok(())
}

#[cfg(test)]
mod tests;
