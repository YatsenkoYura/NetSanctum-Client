//! What a page of an installed module can ask the client for, over the same
//! loopback gateway that serves its files. Described in `docs/client-modules.md`.
//!
//! The session cookie says which module is asking, so a request never names
//! one and cannot reach the records of another.

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, Response, StatusCode, header};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWriteExt;

use super::folders::{self, Folders};
use super::grants::Grants;
use super::internet;
use super::lan::{self, Lan};
use super::node::NodeAccess;
use super::package::Manifest;
use super::packages;
use super::permissions::{self, Permission};
use super::records::{self, RecordStore};
use super::saved;
use super::sync::Syncing;
use super::web;
use crate::error::{AppError, AppResult};

pub const PREFIX: &str = "/_client/";

/// A module's pages reach the gateway and nothing else: no other site, no new
/// window, no download.
pub const CSP: &str = "sandbox allow-scripts allow-same-origin allow-forms allow-modals; default-src 'self' data: blob:; connect-src 'self'; img-src 'self' data: blob:; media-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; font-src 'self' data:; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'";

/// Refused by the engine itself where it knows the header, whatever the
/// client's own window or app has been allowed. The clipboard is the client's
/// to give, through `/_client/v1/clipboard`, never the engine's.
const ALWAYS_REFUSED: &str = "display-capture=(), clipboard-read=(), clipboard-write=(), usb=(), serial=(), hid=(), bluetooth=(), midi=()";

/// What only the screen in front of the person may have: a hidden copy that
/// runs in the background never gets it.
const ON_SCREEN: [Permission; 5] = [
    Permission::Microphone,
    Permission::Camera,
    Permission::Location,
    Permission::ClipboardRead,
    Permission::Web,
];

/// Notifications a module may show, at most, in a row.
const NOTIFICATIONS_APART: std::time::Duration = std::time::Duration::from_secs(2);
const MAX_NOTIFICATION: usize = 500;
const MAX_CLIPBOARD: usize = 1024 * 1024;

pub struct ModuleApi {
    pub manifest: Manifest,
    pub fingerprint: String,
    pub grants: Arc<Grants>,
    pub data_dir: PathBuf,
    pub database: PathBuf,
    /// Opened by the first allowed request, so a module that was never allowed
    /// to keep anything leaves no file.
    pub records: Mutex<Option<Arc<RecordStore>>>,
    pub folders: Arc<Folders>,
    pub node: NodeAccess,
    pub syncing: Arc<Syncing>,
    /// What the module was opened for, if something asked it to.
    pub request: Option<Value>,
    /// Absent in tests: without it there is no dialog and no web window.
    pub app: Option<tauri::AppHandle>,
    /// One folder dialog at a time.
    pub choosing: tokio::sync::Mutex<()>,
    /// The hidden copy of `background`, not the page on the screen.
    pub background: bool,
    /// Made by the first request of `lan`.
    pub lan: std::sync::OnceLock<Lan>,
    /// When it last showed a notification.
    pub notified: Mutex<Option<std::time::Instant>>,
}

impl ModuleApi {
    /// Asked anew for every request: a switch in the settings works at once.
    pub fn allows(&self, permission: Permission) -> bool {
        !(self.background && ON_SCREEN.contains(&permission))
            && self.manifest.permissions.contains_key(&permission)
            && self
                .grants
                .allows(&self.manifest.id, &self.fingerprint, permission)
    }

    pub fn permissions_policy(&self) -> String {
        let device = |permission, name| {
            let allowed = if self.allows(permission) {
                "(self)"
            } else {
                "()"
            };
            format!("{name}={allowed}")
        };
        [
            device(Permission::Camera, "camera"),
            device(Permission::Microphone, "microphone"),
            device(Permission::Location, "geolocation"),
            ALWAYS_REFUSED.to_owned(),
        ]
        .join(", ")
    }

    /// Whether its page is the one in front of the person right now.
    fn on_screen(&self) -> bool {
        use tauri::Manager;
        let Some(app) = &self.app else {
            return false;
        };
        if self.background {
            return false;
        }
        // On Android each module has a tab; the plugin knows which is in front.
        #[cfg(target_os = "android")]
        {
            crate::mobile_node::tab_shown(app, &crate::mobile_node::module_tab(&self.manifest.id))
        }
        #[cfg(not(mobile))]
        {
            if !app.state::<super::Shown>().is(&self.manifest.id) {
                return false;
            }
            let shown = app.state::<crate::state::AppState>().active_view()
                == crate::state::ActiveView::Offline;
            let window = app.get_window("main");
            let visible = window.is_some_and(|window| {
                window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(true)
            });
            shown && visible
        }
        #[cfg(all(mobile, not(target_os = "android")))]
        {
            app.state::<super::Shown>().is(&self.manifest.id)
        }
    }

    fn granted(&self) -> Vec<Permission> {
        let asked = self.manifest.permissions.keys().copied();
        asked
            .filter(|permission| self.allows(*permission))
            .collect()
    }

    fn store(&self) -> AppResult<Arc<RecordStore>> {
        let mut records = self.records.lock().expect("module records lock");
        if let Some(store) = records.as_ref() {
            return Ok(store.clone());
        }
        let store = Arc::new(RecordStore::open(&self.database)?);
        *records = Some(store.clone());
        Ok(store)
    }
}

fn answer(status: StatusCode, body: &impl Serialize) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(serde_json::to_vec(body).unwrap_or_default()))
        .expect("static response is valid")
}

fn refuse(status: StatusCode, message: &str) -> Response<Body> {
    answer(status, &json!({ "error": message }))
}

pub async fn handle(api: &Arc<ModuleApi>, request: Request<Body>) -> Response<Body> {
    let path = request.uri().path().to_owned();
    let parts: Vec<&str> = path[PREFIX.len()..].split('/').collect();
    let Some(needed) = permissions::needed(request.method(), &parts) else {
        return refuse(StatusCode::NOT_FOUND, "no such client method");
    };
    if let Some(permission) = needed.iter().find(|permission| !api.allows(**permission)) {
        return answer(
            StatusCode::FORBIDDEN,
            &json!({ "error": "not allowed by the person", "permission": permission }),
        );
    }
    if !needed.is_empty() {
        api.grants.used(&api.manifest.id, needed);
    }
    match parts.as_slice() {
        ["v1", "module"] if request.method() == Method::GET => answer(
            StatusCode::OK,
            &json!({
                "id": api.manifest.id,
                "version": api.manifest.version,
                "permissions": api.manifest.permissions.keys().collect::<Vec<_>>(),
                "granted": api.granted(),
                "client_version": env!("CARGO_PKG_VERSION"),
                "platform": if cfg!(mobile) { "mobile" } else { "desktop" },
                "request": api.request,
            }),
        ),
        ["v1", "records", collection] => handle_records(api, request, collection, None).await,
        ["v1", "records", collection, id] => {
            handle_records(api, request, collection, Some(id)).await
        }
        ["v1", "sync", rest @ ..] => handle_sync(api, request.method(), rest).await,
        ["v1", "web"] => handle_web(api, request).await,
        ["v1", "web", "downloads"] => handle_downloads(api, request).await,
        ["v1", "folders", rest @ ..] => handle_folders(api, request, rest).await,
        ["v1", "packages", rest @ ..] => handle_packages(api, request, rest).await,
        ["v1", "node"] if request.method() == Method::GET => {
            answer(StatusCode::OK, &json!({ "origin": api.node.origin() }))
        }
        ["v1", "node", ..] => handle_node(api, request).await,
        ["v1", "clipboard"] => handle_clipboard(api, request).await,
        ["v1", "notifications"] if request.method() == Method::POST => {
            match read_json::<Notice>(request).await {
                Ok(notice) => respond(notify(api, notice).map(|()| json!({}))),
                Err(refused) => refused,
            }
        }
        ["v1", "internet"] => handle_internet(api, request).await,
        ["v1", "lan", rest @ ..] => handle_lan(api, request, rest).await,
        ["v1", "transfer", direction] if request.method() == Method::POST => {
            let direction = match *direction {
                "download" => Direction::Download,
                _ => Direction::Upload,
            };
            match read_json::<Transfer>(request).await {
                Ok(wanted) => respond(transfer(api, direction, wanted).await.map(|()| json!({}))),
                Err(refused) => refused,
            }
        }
        _ => refuse(StatusCode::NOT_FOUND, "no such client method"),
    }
}

async fn handle_records(
    api: &Arc<ModuleApi>,
    request: Request<Body>,
    collection: &str,
    id: Option<&str>,
) -> Response<Body> {
    if !records::is_name(collection) || !id.is_none_or(records::is_name) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "names are 1-64 letters, digits, - or _",
        );
    }
    let store = {
        let api = api.clone();
        match run(move || api.store()).await {
            Ok(store) => store,
            Err(error) => return respond::<()>(Err(error)),
        }
    };
    let collection = collection.to_owned();
    let synced = api.manifest.sync.contains(&collection);
    let method = request.method().clone();
    match (method, id.map(str::to_owned)) {
        (Method::GET, None) => {
            let after = query(&request, "after");
            respond(run(move || store.list(&collection, &after)).await)
        }
        (Method::GET, Some(id)) => match run(move || store.get(&collection, &id)).await {
            Ok(None) => refuse(StatusCode::NOT_FOUND, "no such record"),
            found => respond(found),
        },
        (Method::PUT, Some(id)) => {
            let Ok(body) = to_bytes(request.into_body(), records::MAX_RECORD).await else {
                return refuse(StatusCode::PAYLOAD_TOO_LARGE, "a record is at most 1 MiB");
            };
            let Ok(data) = serde_json::from_slice::<Value>(&body) else {
                return refuse(StatusCode::BAD_REQUEST, "the body is not JSON");
            };
            let saved = run(move || store.put(&collection, &id, data)).await;
            if synced {
                api.syncing.wake();
            }
            respond(saved)
        }
        (Method::DELETE, Some(id)) => match run(move || store.delete(&collection, &id)).await {
            Ok(false) => refuse(StatusCode::NOT_FOUND, "no such record"),
            Ok(true) => {
                if synced {
                    api.syncing.wake();
                }
                answer(StatusCode::OK, &json!({}))
            }
            Err(error) => respond::<()>(Err(error)),
        },
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    }
}

/// How the exchange of its records goes. The client runs it; a page can only ask
/// for the next round sooner.
async fn handle_sync(api: &Arc<ModuleApi>, method: &Method, rest: &[&str]) -> Response<Body> {
    let owner = api.clone();
    match (method, rest) {
        (&Method::GET, []) => respond(
            run(move || {
                let store = owner.store()?;
                let status = owner.syncing.status(&owner.manifest.id);
                Ok(json!({
                    "last": status.last,
                    "error": status.error,
                    "pending": !store.outgoing(&owner.manifest.sync)?.is_empty(),
                    "brought": store.brought()?,
                }))
            })
            .await,
        ),
        (&Method::POST, []) => {
            api.syncing.wake();
            answer(StatusCode::OK, &json!({}))
        }
        (&Method::GET, ["lost"]) => {
            respond(run(move || Ok(json!({ "records": owner.store()?.lost()? }))).await)
        }
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    }
}

/// A parameter of the address, empty when it is not there.
fn query(request: &Request<Body>, name: &str) -> String {
    let query = request.uri().query().unwrap_or_default();
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

/// The contents of a file, never as something the browser engine would open.
async fn send_file(path: PathBuf) -> Response<Body> {
    let opened = async {
        // Asked before opening: Windows does not open a folder at all.
        if !tokio::fs::metadata(&path).await?.is_file() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let file = tokio::fs::File::open(path).await?;
        let meta = file.metadata().await?;
        Ok::<_, std::io::Error>((file, meta.len()))
    };
    match opened.await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            refuse(StatusCode::NOT_FOUND, "no such file")
        }
        Err(error) => respond::<()>(Err(AppError::Storage(error.to_string()))),
        Ok((file, size)) => Response::builder()
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_LENGTH, size)
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::CONTENT_DISPOSITION, "attachment")
            .body(Body::from_stream(tokio_util::io::ReaderStream::new(file)))
            .expect("static response is valid"),
    }
}

/// A file of a chosen folder from the body of a request. It appears only whole,
/// and only if the permission is still there by then.
async fn receive_file(api: &ModuleApi, id: &str, path: &str, body: Body) -> AppResult<Value> {
    let mut incoming = folders::Incoming::new(&api.folders.root(id)?, path)?;
    let mut body = body.into_data_stream();
    while let Some(chunk) = body.next().await {
        incoming.write(&chunk.map_err(|error| AppError::Storage(error.to_string()))?)?;
    }
    if !api.allows(Permission::FilesWrite) {
        return Err(AppError::ModuleDisabled);
    }
    let sha256 = run(move || incoming.finish(None)).await?;
    Ok(json!({ "sha256": sha256 }))
}

async fn handle_packages(
    api: &Arc<ModuleApi>,
    request: Request<Body>,
    parts: &[&str],
) -> Response<Body> {
    let data_dir = api.data_dir.clone();
    match (request.method().clone(), parts) {
        (Method::GET, []) => respond(run(move || packages::list(&data_dir)).await),
        (Method::POST, []) => {
            let name = packages::file_name(&query(&request, "name"));
            respond(receive_package(api, &name, request.into_body()).await)
        }
        (Method::GET, [id]) => {
            let id = (*id).to_owned();
            match run(move || packages::file(&data_dir, &id)).await {
                Ok(Some(path)) => send_file(path).await,
                Ok(None) => refuse(StatusCode::NOT_FOUND, "no such package"),
                Err(error) => respond::<()>(Err(error)),
            }
        }
        (Method::DELETE, [id]) => {
            let id = (*id).to_owned();
            if let Some(app) = &api.app {
                end_session(app.clone(), id.clone()).await;
            }
            let deleted = run(move || {
                if packages::file(&data_dir, &id)?.is_none() {
                    return Ok(false);
                }
                crate::downloads::delete_nsp_package_file(&data_dir, &id).map(|()| true)
            });
            match deleted.await {
                Ok(false) => refuse(StatusCode::NOT_FOUND, "no such package"),
                Ok(true) => {
                    library_changed(api);
                    answer(StatusCode::OK, &json!({}))
                }
                Err(error) => respond::<()>(Err(error)),
            }
        }
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    }
}

/// Forget the key of a package that is open. The type is spelled out because
/// the gateway is what calls this module.
pub(super) fn end_session(
    app: tauri::AppHandle,
    id: String,
) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        use tauri::Manager;
        let state = app.state::<crate::state::AppState>();
        if let Ok(gateway) = state.offline_gateway().await {
            gateway.lock_session(&id).await;
        }
    })
}

/// The client's own list of packages is open behind the module.
fn library_changed(api: &ModuleApi) {
    use tauri::Emitter;
    if let Some(app) = &api.app {
        let _ = app.emit_to("main", "library-updated", ());
    }
}

async fn receive_package(api: &ModuleApi, name: &str, body: Body) -> AppResult<packages::Added> {
    let storage = |error: std::io::Error| AppError::Storage(error.to_string());
    let directory = tempfile::Builder::new()
        .prefix(super::STAGING_PREFIX)
        .tempdir_in(super::root(&api.data_dir))
        .map_err(storage)?;
    let source = directory.path().join(name);
    let mut file = tokio::fs::File::create(&source).await.map_err(storage)?;
    let mut body = body.into_data_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|error| AppError::Storage(error.to_string()))?;
        file.write_all(&chunk).await.map_err(storage)?;
    }
    file.flush().await.map_err(storage)?;
    drop(file);
    if !api.allows(Permission::PackagesAdd) {
        return Err(AppError::ModuleDisabled);
    }
    let data_dir = api.data_dir.clone();
    let may_replace = api.allows(Permission::PackagesDelete);
    let added = run(move || {
        let added = packages::add(&data_dir, &source, may_replace);
        drop(directory);
        added
    })
    .await?;
    if added.added {
        library_changed(api);
    }
    Ok(added)
}

async fn read_json<T: serde::de::DeserializeOwned>(
    request: Request<Body>,
) -> Result<T, Response<Body>> {
    let body = to_bytes(request.into_body(), records::MAX_RECORD)
        .await
        .map_err(|_| refuse(StatusCode::PAYLOAD_TOO_LARGE, "at most 1 MiB"))?;
    serde_json::from_slice(&body)
        .map_err(|error| refuse(StatusCode::BAD_REQUEST, &error.to_string()))
}

async fn handle_web(api: &Arc<ModuleApi>, request: Request<Body>) -> Response<Body> {
    let Some(app) = &api.app else {
        return refuse(StatusCode::NOT_IMPLEMENTED, "no window here");
    };
    let id = &api.manifest.id;
    let (grants, asking) = (api.grants.clone(), id.clone());
    let fingerprint = api.fingerprint.clone();
    let allowed = move || {
        [Permission::Web, Permission::PackagesAdd]
            .iter()
            .all(|permission| grants.allows(&asking, &fingerprint, *permission))
    };
    saved::attend(app, &saver(api), Arc::new(allowed));
    match *request.method() {
        Method::GET => respond(web::tabs(app, id).await),
        Method::POST => match read_json(request).await {
            Ok(command) => respond(web::run(app, id, command).await),
            Err(refused) => refused,
        },
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    }
}

fn saver(api: &ModuleApi) -> saved::Owner {
    saved::Owner {
        data_dir: api.data_dir.clone(),
        module: api.manifest.id.clone(),
        title: api.manifest.title.clone(),
    }
}

/// The packages made of what the sites gave. Every command answers with the
/// packages as they are after it.
async fn handle_downloads(api: &Arc<ModuleApi>, request: Request<Body>) -> Response<Body> {
    let owner = saver(api);
    if *request.method() == Method::POST {
        let command = match read_json(request).await {
            Ok(command) => command,
            Err(refused) => return refused,
        };
        if let Err(error) = change_downloads(api, &owner, command).await {
            return respond::<()>(Err(error));
        }
    } else if *request.method() != Method::GET {
        return refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
    }
    respond(run(move || Ok(json!({ "packages": saved::list(&owner)? }))).await)
}

async fn change_downloads(
    api: &Arc<ModuleApi>,
    owner: &saved::Owner,
    command: saved::Command,
) -> AppResult<()> {
    let rewritten = match &command {
        saved::Command::Export { package, file } => {
            return export_saved(api, owner, package, file).await;
        }
        saved::Command::Move { package, to, .. } => [Some(package.clone()), to.clone()]
            .into_iter()
            .flatten()
            .collect(),
        saved::Command::Remove { package, .. } => vec![package.clone()],
    };
    if let Some(app) = &api.app {
        saved::close_sessions(app, owner, Some(rewritten)).await;
    }
    let owner = owner.clone();
    run(move || match command {
        saved::Command::Move {
            package,
            files,
            to,
            title,
        } => saved::move_files(&owner, &package, &files, to.as_deref(), &title),
        saved::Command::Remove { package, files } => saved::remove(&owner, &package, &files),
        saved::Command::Export { .. } => Ok(()),
    })
    .await?;
    library_changed(api);
    Ok(())
}

/// One file out of its package. The person names the place, so it needs no
/// permission for files; a phone puts it into Download/NetSanctum.
async fn export_saved(
    api: &Arc<ModuleApi>,
    owner: &saved::Owner,
    package: &str,
    file: &str,
) -> AppResult<()> {
    let app = api.app.clone();
    let app = app.ok_or_else(|| AppError::Internal("no window here".into()))?;
    if !api.on_screen() {
        return Err(AppError::InvalidModule("модуль не на экране".into()));
    }
    let Ok(_one) = api.choosing.try_lock() else {
        return Err(AppError::Storage("окно выбора уже открыто".into()));
    };
    let (owner, package, file) = (owner.clone(), package.to_owned(), file.to_owned());
    let name = {
        let (owner, package, file) = (owner.clone(), package.clone(), file.clone());
        run(move || saved::file_name(&owner, &package, &file)).await?
    };
    #[cfg(not(mobile))]
    {
        use tauri::Manager;
        use tauri_plugin_dialog::DialogExt;
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut dialog = app.dialog().file().set_file_name(&name);
        if let Ok(downloads) = app.path().download_dir() {
            dialog = dialog.set_directory(downloads);
        }
        if let Some(window) = app.get_window("main") {
            dialog = dialog.set_parent(&window);
        }
        dialog.save_file(move |place| {
            let _ = send.send(place);
        });
        let Some(place) = receive.await.ok().flatten() else {
            return Ok(());
        };
        let place = place
            .into_path()
            .map_err(|error| AppError::Storage(error.to_string()))?;
        run(move || saved::extract(&owner, &package, &file, &place)).await
    }
    #[cfg(target_os = "android")]
    {
        run(move || {
            let staging = owner.data_dir.join(crate::downloads::EXPORT_STAGING_DIR);
            std::fs::create_dir_all(&staging)
                .map_err(|error| AppError::Storage(error.to_string()))?;
            let staging = tempfile::tempdir_in(&staging)
                .map_err(|error| AppError::Storage(error.to_string()))?;
            let place = staging.path().join("file");
            saved::extract(&owner, &package, &file, &place)?;
            crate::mobile_node::publish_received_file(&app, &place, &name).map(|_| ())
        })
        .await
    }
    #[cfg(all(mobile, not(target_os = "android")))]
    {
        let _ = (app, owner, package, file, name);
        Err(AppError::Internal("not supported on this platform".into()))
    }
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
enum FolderCommand {
    Make { path: String },
    Remove { path: String },
    Rename { from: String, to: String },
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Choice {
    name: String,
}

async fn handle_folders(
    api: &Arc<ModuleApi>,
    request: Request<Body>,
    parts: &[&str],
) -> Response<Body> {
    let folders = api.folders.clone();
    match (request.method().clone(), parts) {
        (Method::GET, []) => respond(run(move || Ok(folders.list())).await),
        (Method::POST, []) => match read_json(request).await {
            Ok(choice) => respond(choose_folder(api, choice).await),
            Err(refused) => refused,
        },
        (Method::DELETE, [id]) => {
            let id = (*id).to_owned();
            respond(run(move || folders.forget(&id)).await.map(|_| json!({})))
        }
        (Method::GET, [id]) => {
            let id = (*id).to_owned();
            respond(run(move || folders::scan(&folders.root(&id)?)).await)
        }
        (Method::GET, [id, "file"]) => {
            let (id, path) = ((*id).to_owned(), query(&request, "path"));
            match run(move || folders::inside(&folders.root(&id)?, &path)).await {
                Ok(place) => send_file(place).await,
                Err(error) => respond::<()>(Err(error)),
            }
        }
        (Method::PUT, [id, "file"]) => {
            let path = query(&request, "path");
            respond(receive_file(api, id, &path, request.into_body()).await)
        }
        (Method::POST, [id]) => {
            let command = match read_json(request).await {
                Ok(command) => command,
                Err(refused) => return refused,
            };
            let id = (*id).to_owned();
            let done = run(move || {
                let root = folders.root(&id)?;
                match command {
                    FolderCommand::Make { path } => folders::make_folder(&root, &path),
                    FolderCommand::Remove { path } => folders::remove(&root, &path),
                    FolderCommand::Rename { from, to } => folders::rename(&root, &from, &to),
                }
            });
            respond(done.await.map(|()| json!({})))
        }
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    }
}

/// `None` when the dialog was dismissed.
async fn choose_folder(api: &ModuleApi, choice: Choice) -> AppResult<Option<folders::Folder>> {
    let app = api
        .app
        .as_ref()
        .ok_or_else(|| AppError::Internal("no window here".into()))?;
    if api.background {
        return Err(AppError::InvalidModule(
            "в фоне окно выбора папки не открыть".into(),
        ));
    }
    let Ok(_one) = api.choosing.try_lock() else {
        return Err(AppError::Storage("окно выбора папки уже открыто".into()));
    };
    #[cfg(not(mobile))]
    let chosen = {
        use tauri::Manager;
        use tauri_plugin_dialog::DialogExt;
        let _ = choice;
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut dialog = app.dialog().file().set_title(
            crate::i18n::tr("Папка для модуля «{}»", "Folder for the module “{}”")
                .replace("{}", &api.manifest.title),
        );
        if let Some(window) = app.get_window("main") {
            dialog = dialog.set_parent(&window);
        }
        dialog.pick_folder(move |folder| {
            let _ = send.send(folder);
        });
        match receive.await.ok().flatten() {
            Some(folder) => folder
                .into_path()
                .map_err(|error| AppError::Storage(error.to_string()))?,
            None => return Ok(None),
        }
    };
    // Android gives no paths outside the app, so there the module's folders are
    // in the app's own documents, where a file manager or a cable reaches them.
    #[cfg(mobile)]
    let chosen = {
        use tauri::Manager;
        let documents = app
            .path()
            .document_dir()
            .map_err(|error| AppError::Storage(error.to_string()))?
            .join(&api.manifest.id);
        std::fs::create_dir_all(&documents)
            .map_err(|error| AppError::Storage(error.to_string()))?;
        if choice.name.contains('/') {
            return Err(AppError::Storage("в имени папки не бывает /".into()));
        }
        folders::make_folder(&documents, &choice.name)?;
        documents.join(&choice.name)
    };
    // It may have been switched off while the dialog was open.
    if !api.allows(Permission::FilesRead) {
        return Err(AppError::ModuleDisabled);
    }
    let folders = api.folders.clone();
    run(move || folders.add(&chosen)).await.map(Some)
}

/// `/_client/v1/node/api/drive/...` is `/api/drive/...` on the node.
async fn handle_node(api: &ModuleApi, request: Request<Body>) -> Response<Body> {
    let (parts, body) = request.into_parts();
    let address = parts.uri.path_and_query().map_or("", |uri| uri.as_str());
    let path = address
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_prefix("v1/node"))
        .unwrap_or_default();
    let Ok(body) = to_bytes(body, MAX_NODE_REQUEST).await else {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, "at most 16 MiB");
    };
    let body = (!body.is_empty()).then(|| ("application/json", body.into()));
    match api
        .node
        .send(&api.manifest.node, parts.method, path, body)
        .await
    {
        Err(error) => refuse(StatusCode::BAD_GATEWAY, &error.to_string()),
        Ok(reply) => {
            let kind = reply.headers().get(header::CONTENT_TYPE).cloned();
            let mut response = Response::new(Body::empty());
            *response.status_mut() = reply.status();
            let headers = response.headers_mut();
            if let Some(kind) = kind {
                headers.insert(header::CONTENT_TYPE, kind);
            }
            for (name, value) in [
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                // Something kept on the node must not open as a page of the
                // module.
                (header::CONTENT_DISPOSITION, "attachment"),
            ] {
                headers.insert(name, header::HeaderValue::from_static(value));
            }
            *response.body_mut() = Body::from_stream(reply.bytes_stream());
            response
        }
    }
}

const MAX_NODE_REQUEST: usize = 16 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct Clip {
    text: String,
}

/// Plain text only, both ways. Reading is for the page on the screen alone: the
/// person sees what asks.
async fn handle_clipboard(api: &ModuleApi, request: Request<Body>) -> Response<Body> {
    let Some(app) = api.app.clone() else {
        return refuse(StatusCode::NOT_IMPLEMENTED, "no clipboard here");
    };
    match *request.method() {
        Method::GET => {
            if !api.on_screen() {
                return refuse(
                    StatusCode::CONFLICT,
                    "only while the module is on the screen",
                );
            }
            respond(
                run(move || {
                    use tauri_plugin_clipboard_manager::ClipboardExt;
                    // An empty clipboard, or one that holds a picture, is no text.
                    let text = app.clipboard().read_text().unwrap_or_default();
                    Ok(Clip { text })
                })
                .await,
            )
        }
        Method::PUT | Method::POST => {
            let Ok(body) = to_bytes(request.into_body(), MAX_CLIPBOARD + 1024).await else {
                return refuse(StatusCode::PAYLOAD_TOO_LARGE, "at most 1 MiB");
            };
            let Ok(clip) = serde_json::from_slice::<Clip>(&body) else {
                return refuse(StatusCode::BAD_REQUEST, "the body is {\"text\": \"...\"}");
            };
            if clip.text.len() > MAX_CLIPBOARD {
                return refuse(StatusCode::PAYLOAD_TOO_LARGE, "at most 1 MiB");
            }
            respond(
                run(move || {
                    use tauri_plugin_clipboard_manager::ClipboardExt;
                    app.clipboard()
                        .write_text(clip.text)
                        .map_err(|error| AppError::Internal(error.to_string()))?;
                    Ok(json!({}))
                })
                .await,
            )
        }
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    }
}

#[derive(Deserialize)]
struct Notice {
    text: String,
}

/// From the client, with the module's title above the text, so the person
/// always knows whose it is. Two in a row are some time apart.
fn notify(api: &ModuleApi, notice: Notice) -> AppResult<()> {
    let app = api
        .app
        .as_ref()
        .ok_or_else(|| AppError::Internal("no notifications here".into()))?;
    let text = notice.text.trim();
    if text.is_empty() || text.chars().count() > MAX_NOTIFICATION {
        return Err(AppError::InvalidModule(format!(
            "текст уведомления: от 1 до {MAX_NOTIFICATION} знаков"
        )));
    }
    {
        let mut notified = api.notified.lock().expect("module notification lock");
        if notified.is_some_and(|last| last.elapsed() < NOTIFICATIONS_APART) {
            return Err(AppError::InvalidModule("слишком часто".into()));
        }
        *notified = Some(std::time::Instant::now());
    }
    use tauri_plugin_notification::NotificationExt;
    let notification = app.notification();
    // Android 13 and later ask the person once for the whole app.
    #[cfg(mobile)]
    if !matches!(
        notification.permission_state(),
        Ok(tauri_plugin_notification::PermissionState::Granted)
    ) {
        let _ = notification.request_permission();
    }
    let text: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    notification
        .builder()
        .title(&api.manifest.title)
        .body(text)
        .show()
        .map_err(|error| AppError::Internal(error.to_string()))
}

/// `/_client/v1/internet?url=https://api.example.com/v1/x`: the body, the
/// method and `Content-Type`, `Accept` and `Authorization` go there, and the
/// site's answer comes back as it is, never as a page.
async fn handle_internet(api: &ModuleApi, request: Request<Body>) -> Response<Body> {
    let address = query(&request, "url");
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, internet::MAX_REQUEST).await else {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, "at most 16 MiB");
    };
    let sent = internet::send(
        &api.manifest.internet,
        parts.method,
        &address,
        &parts.headers,
        body.to_vec(),
    )
    .await;
    match sent {
        // Not 403, which says what to switch on: the manifest has to change.
        Err(error @ AppError::InvalidModule(_)) => {
            refuse(StatusCode::BAD_REQUEST, &error.to_string())
        }
        Err(error) => refuse(StatusCode::BAD_GATEWAY, &error.to_string()),
        Ok(reply) => passed_on(reply),
    }
}

/// An answer from elsewhere, with only its status and type.
fn passed_on(reply: reqwest::Response) -> Response<Body> {
    let kind = reply.headers().get(header::CONTENT_TYPE).cloned();
    let mut response = Response::new(Body::empty());
    *response.status_mut() = reply.status();
    let headers = response.headers_mut();
    if let Some(kind) = kind {
        headers.insert(header::CONTENT_TYPE, kind);
    }
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CONTENT_DISPOSITION, "attachment"),
    ] {
        headers.insert(name, header::HeaderValue::from_static(value));
    }
    *response.body_mut() = Body::from_stream(reply.bytes_stream());
    response
}

async fn handle_lan(api: &ModuleApi, request: Request<Body>, parts: &[&str]) -> Response<Body> {
    let lan = api.lan.get_or_init(|| {
        let (grants, id) = (api.grants.clone(), api.manifest.id.clone());
        let fingerprint = api.fingerprint.clone();
        let allowed: lan::Allowed =
            Box::new(move || grants.allows(&id, &fingerprint, Permission::Lan));
        let holder = if api.background {
            super::background::key(&api.manifest.id)
        } else {
            api.manifest.id.clone()
        };
        Lan::new(&api.manifest.id, &holder, allowed, api.app.clone())
    });
    match (request.method().clone(), parts) {
        (Method::GET, []) => answer(StatusCode::OK, &lan.status()),
        (Method::GET, ["messages"]) => {
            let after = query(&request, "after").parse().unwrap_or(0);
            answer(StatusCode::OK, &lan.messages(after))
        }
        (Method::POST, []) => match read_json::<lan::Command>(request).await {
            Ok(command) => match lan.run(command).await {
                Ok(status) => answer(StatusCode::OK, &status),
                Err(error) => refuse(StatusCode::CONFLICT, &error.to_string()),
            },
            Err(refused) => refused,
        },
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    }
}

/// A file between a chosen folder and the node, past the page: it may be larger
/// than a page can hold.
#[derive(Deserialize)]
struct Transfer {
    folder: String,
    path: String,
    /// The address on the node: GET to download, PUT to upload.
    node: String,
    /// Of the contents. Required to download, which fails on any other.
    #[serde(default)]
    sha256: String,
}

enum Direction {
    Download,
    Upload,
}

async fn transfer(api: &ModuleApi, direction: Direction, wanted: Transfer) -> AppResult<()> {
    let root = api.folders.root(&wanted.folder)?;
    let allowed = &api.manifest.node;
    match direction {
        Direction::Upload => {
            let file = tokio::fs::File::open(folders::inside(&root, &wanted.path)?)
                .await
                .map_err(|error| AppError::Storage(error.to_string()))?;
            let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(file));
            let body = Some(("application/octet-stream", body));
            let reply = api
                .node
                .send(allowed, Method::PUT, &wanted.node, body)
                .await?;
            succeeded(&reply)
        }
        Direction::Download => {
            let mut reply = api
                .node
                .send(allowed, Method::GET, &wanted.node, None)
                .await?;
            succeeded(&reply)?;
            let mut incoming = folders::Incoming::new(&root, &wanted.path)?;
            while let Some(chunk) = reply
                .chunk()
                .await
                .map_err(|error| AppError::Download(error.to_string()))?
            {
                incoming.write(&chunk)?;
            }
            if !(api.allows(Permission::FilesWrite) && api.allows(Permission::NodeRead)) {
                return Err(AppError::ModuleDisabled);
            }
            incoming.finish(Some(&wanted.sha256)).map(|_| ())
        }
    }
}

fn succeeded(reply: &reqwest::Response) -> AppResult<()> {
    if reply.status().is_success() {
        return Ok(());
    }
    Err(AppError::NodeUnavailable(format!(
        "HTTP {}",
        reply.status()
    )))
}

async fn run<T: Send + 'static>(
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?
}

fn respond<T: Serialize>(outcome: AppResult<T>) -> Response<Body> {
    match outcome {
        Ok(body) => answer(StatusCode::OK, &body),
        Err(error) => refuse(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}
