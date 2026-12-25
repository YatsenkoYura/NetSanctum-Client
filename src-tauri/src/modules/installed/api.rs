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
use super::node::NodeAccess;
use super::package::Manifest;
use super::packages;
use super::permissions::{self, Permission};
use super::records::{self, RecordStore};
use super::sync::Syncing;
use super::web;
use crate::error::{AppError, AppResult};

pub const PREFIX: &str = "/_client/";

/// A module's pages reach the gateway and nothing else: no other site, no new
/// window, no download.
pub const CSP: &str = "sandbox allow-scripts allow-same-origin allow-forms allow-modals; default-src 'self' data: blob:; connect-src 'self'; img-src 'self' data: blob:; media-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; font-src 'self' data:; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'";

/// Refused by the engine itself where it knows the header, whatever the
/// client's own window or app has been allowed.
const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=(), display-capture=(), clipboard-read=(), usb=(), serial=(), hid=(), bluetooth=(), midi=()";
const WITH_MICROPHONE: &str = "camera=(), microphone=(self), geolocation=(), display-capture=(), clipboard-read=(), usb=(), serial=(), hid=(), bluetooth=(), midi=()";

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
}

impl ModuleApi {
    /// Asked anew for every request: a switch in the settings works at once.
    pub fn allows(&self, permission: Permission) -> bool {
        self.manifest.permissions.contains_key(&permission)
            && self
                .grants
                .allows(&self.manifest.id, &self.fingerprint, permission)
    }

    pub fn permissions_policy(&self) -> &'static str {
        if self.allows(Permission::Microphone) {
            WITH_MICROPHONE
        } else {
            PERMISSIONS_POLICY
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
        ["v1", "folders", rest @ ..] => handle_folders(api, request, rest).await,
        ["v1", "packages", rest @ ..] => handle_packages(api, request, rest).await,
        ["v1", "node"] if request.method() == Method::GET => {
            answer(StatusCode::OK, &json!({ "origin": api.node.origin() }))
        }
        ["v1", "node", ..] => handle_node(api, request).await,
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
fn end_session(app: tauri::AppHandle, id: String) -> futures_util::future::BoxFuture<'static, ()> {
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

async fn handle_web(api: &ModuleApi, request: Request<Body>) -> Response<Body> {
    let Some(app) = &api.app else {
        return refuse(StatusCode::NOT_IMPLEMENTED, "no window here");
    };
    let id = &api.manifest.id;
    match *request.method() {
        Method::GET => respond(web::tabs(app, id).await),
        Method::POST => match read_json(request).await {
            Ok(command) => respond(web::run(app, id, command).await),
            Err(refused) => refused,
        },
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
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
