use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{Method, Request, Response, StatusCode, header};
use futures_util::stream;
use tokio::sync::RwLock;
use zeroize::Zeroizing;

use crate::error::{AppError, AppResult};
use crate::modules::installed::api::{self, ModuleApi};
use crate::nsp2::{NspError, NspReader, UnlockedNsp};

pub const SESSION_COOKIE: &str = "netsanctum_offline";
/// Of the hidden copy of a module (`background`). Cookies do not tell ports
/// apart, so where views share a jar the two must not replace each other.
pub const BACKGROUND_COOKIE: &str = "netsanctum_background";
const NO_STORE: &str = "no-store, no-cache, must-revalidate";
const NSP2_RANGE_CHUNK: u64 = 64 * 1024;
const SESSION_SWEEP: Duration = Duration::from_secs(30);

/// Fifteen minutes without a sealed request, and the DEK forgets itself.
const SEALED_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// One active NSP2 container session. The real decrypted index and DEK live
/// inside `reader`; the table holds nothing that can be handed to the viewer
/// except the local capability token. Sealed entries are evicted after
/// `SEALED_IDLE_TIMEOUT` of silence and zeroized on drop.
#[derive(Clone)]
struct ContainerSession {
    /// The address it is served at.
    origin: String,
    container_id: String,
    token: String,
    #[allow(dead_code)]
    root_url: String,
    reader: Arc<std::sync::Mutex<UnlockedNsp>>,
    sealed: bool,
    last_accessed: Instant,
    /// Set for an installed module, whose pages may also call the client.
    module: Option<Arc<ModuleApi>>,
}

impl ContainerSession {
    fn expired(&self, now: Instant) -> bool {
        self.sealed && now.saturating_duration_since(self.last_accessed) >= SEALED_IDLE_TIMEOUT
    }
}

struct Runtime {
    data_dir: PathBuf,
    /// Active NSP2 container sessions, keyed by `container_id`. Only entries
    /// for sealed containers carry an idle deadline; unsealed reads stay open
    /// until `lock_session` or process exit.
    container_sessions: RwLock<HashMap<String, ContainerSession>>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct OfflineAccess {
    pub origin: String,
    pub token: String,
    /// Ready-to-open local URL: `<origin><root_url>`.
    pub url: String,
    pub root_url: String,
}

impl Runtime {
    /// Drop every sealed container session past its idle deadline. The map is
    /// cleared under the lock, then the sessions are dropped after releasing
    /// it so the index wipe never holds up unrelated requests.
    async fn purge_expired_container_sessions(&self) {
        let now = Instant::now();
        let mut sessions = self.container_sessions.write().await;
        let expired = sessions
            .iter()
            .filter(|(_, session)| session.expired(now))
            .map(|(container_id, _)| container_id.clone())
            .collect::<Vec<_>>();
        let dropped = expired
            .into_iter()
            .filter_map(|container_id| sessions.remove(&container_id))
            .collect::<Vec<_>>();
        drop(sessions);
        drop(dropped);
    }

    async fn container_session_by_token(&self, token: &str) -> Option<ContainerSession> {
        let now = Instant::now();
        let mut sessions = self.container_sessions.write().await;
        let expired = sessions
            .iter()
            .filter(|(_, session)| session.expired(now))
            .map(|(container_id, _)| container_id.clone())
            .collect::<Vec<_>>();
        let dropped = expired
            .into_iter()
            .filter_map(|container_id| sessions.remove(&container_id))
            .collect::<Vec<_>>();
        let found = sessions
            .values()
            .find(|session| session.token == token)
            .cloned();
        drop(sessions);
        drop(dropped);
        found
    }

    async fn touch_container_session(&self, session: &ContainerSession) {
        if !session.sealed {
            return;
        }
        let mut sessions = self.container_sessions.write().await;
        if let Some(active) = sessions
            .get_mut(&session.container_id)
            .filter(|active| active.token == session.token)
        {
            active.last_accessed = Instant::now();
        }
    }
}

fn spawn_container_reaper(runtime: Arc<Runtime>) {
    let weak = Arc::downgrade(&runtime);
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(SESSION_SWEEP);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let Some(runtime) = weak.upgrade() else {
                break;
            };
            runtime.purge_expired_container_sessions().await;
        }
    });
}

/// One open installed module, served apart from everything else.
struct ModuleServer {
    runtime: Arc<Runtime>,
    server: tauri::async_runtime::JoinHandle<()>,
}

pub struct OfflineGateway {
    origin: String,
    runtime: Arc<Runtime>,
    modules: RwLock<HashMap<String, ModuleServer>>,
}

impl OfflineGateway {
    pub async fn start(data_dir: &Path) -> AppResult<Self> {
        let runtime = Arc::new(Runtime {
            data_dir: data_dir.to_owned(),
            container_sessions: RwLock::new(HashMap::new()),
        });
        spawn_container_reaper(runtime.clone());
        let (origin, _) = serve(runtime.clone()).await?;
        Ok(Self {
            origin,
            runtime,
            modules: RwLock::new(HashMap::new()),
        })
    }

    /// Activate a registered, unsealed NSP2 container by its `container_id`.
    /// The index and backing file stay packed: the gateway reads resources
    /// straight from `NspReader`, never from an extracted `objects/` tree.
    pub async fn activate_unsealed(
        &self,
        container_id: impl Into<String>,
    ) -> AppResult<OfflineAccess> {
        self.activate_container(container_id.into(), None).await
    }

    /// Activate one registered sealed NSP2 container. Argon2id runs only on a
    /// blocking worker; on success the unwrapped DEK + decrypted index live in
    /// RAM until an explicit lock or fifteen idle minutes, whichever comes
    /// first. A wrong passphrase produces `WrongPassphrase` and no session.
    pub async fn activate_sealed(
        &self,
        container_id: impl Into<String>,
        passphrase: impl Into<String>,
    ) -> AppResult<OfflineAccess> {
        self.activate_container(container_id.into(), Some(Zeroizing::new(passphrase.into())))
            .await
    }

    async fn activate_container(
        &self,
        container_id: String,
        passphrase: Option<Zeroizing<String>>,
    ) -> AppResult<OfflineAccess> {
        let (reader, sealed) = open_nsp2_container(&self.runtime.data_dir, &container_id).await?;
        match (&passphrase, sealed) {
            (None, true) => {
                return Err(AppError::InvalidPackage(
                    "sealed container needs a passphrase".into(),
                ));
            }
            (Some(_), false) => {
                return Err(AppError::InvalidPackage("container is not sealed".into()));
            }
            _ => {}
        }
        let unlocked = unlock_nsp2_container(reader, passphrase).await?;
        let root_url = index_root_url(&unlocked.index);
        open_session(
            &self.origin,
            &self.runtime,
            container_id,
            unlocked,
            root_url,
            sealed,
            None,
        )
        .await
    }

    /// Open an installed module's file at an address of its own. A new port each
    /// time makes a new origin, so whatever a browser engine keeps by origin
    /// (local storage, databases, service workers) is neither shared between
    /// modules nor there the next time: `storage` cannot be got around.
    pub async fn activate_module(
        &self,
        path: PathBuf,
        module: ModuleApi,
    ) -> AppResult<OfflineAccess> {
        let reader = tokio::task::spawn_blocking(move || NspReader::open(path))
            .await
            .map_err(|error| AppError::Internal(error.to_string()))?
            .map_err(nsp2_app_error)?;
        let unlocked = unlock_nsp2_container(reader, None).await?;
        let (id, root_url) = (module.manifest.id.clone(), module.manifest.entry.clone());
        // The hidden copy runs next to the page on the screen, at its own address.
        let key = if module.background {
            crate::modules::installed::background::key(&id)
        } else {
            id.clone()
        };
        let runtime = Arc::new(Runtime {
            data_dir: self.runtime.data_dir.clone(),
            container_sessions: RwLock::new(HashMap::new()),
        });
        let (origin, server) = serve(runtime.clone()).await?;
        let access = open_session(
            &origin,
            &runtime,
            id.clone(),
            unlocked,
            root_url,
            false,
            Some(Arc::new(module)),
        )
        .await?;
        self.close_module(&key).await;
        self.modules
            .write()
            .await
            .insert(key, ModuleServer { runtime, server });
        Ok(access)
    }

    /// Shut a module's address. A page still open gets nothing more.
    pub async fn close_module(&self, id: &str) {
        let closed = self.modules.write().await.remove(id);
        if let Some(module) = closed {
            module.runtime.container_sessions.write().await.clear();
            module.server.abort();
        }
    }

    /// Forget one container session and wipe its decrypted index immediately.
    /// Subsequent requests carrying the old cookie get 403.
    pub async fn lock_session(&self, container_id: impl AsRef<str>) {
        let dropped = self
            .runtime
            .container_sessions
            .write()
            .await
            .remove(container_id.as_ref());
        drop(dropped);
    }

    /// True while a live, non-expired session exists for `container_id`.
    /// Expired sealed sessions are evicted (and zeroized) before answering.
    pub async fn is_unlocked(&self, container_id: impl AsRef<str>) -> bool {
        let container_id = container_id.as_ref();
        let now = Instant::now();
        let mut sessions = self.runtime.container_sessions.write().await;
        let expired = sessions
            .iter()
            .filter(|(_, session)| session.expired(now))
            .map(|(container_id, _)| container_id.clone())
            .collect::<Vec<_>>();
        let dropped = expired
            .into_iter()
            .filter_map(|container_id| sessions.remove(&container_id))
            .collect::<Vec<_>>();
        let unlocked = sessions
            .get(container_id)
            .is_some_and(|session| !session.expired(now));
        drop(sessions);
        drop(dropped);
        unlocked
    }

    /// Drop every sealed container session now. Plain containers are
    /// unaffected; sealed URLs answer 403 until their passphrase unwraps them
    /// again.
    pub async fn lock_sealed(&self) {
        let mut sessions = self.runtime.container_sessions.write().await;
        let sealed = sessions
            .iter()
            .filter(|(_, session)| session.sealed)
            .map(|(container_id, _)| container_id.clone())
            .collect::<Vec<_>>();
        let dropped = sealed
            .into_iter()
            .filter_map(|container_id| sessions.remove(&container_id))
            .collect::<Vec<_>>();
        drop(sessions);
        drop(dropped);
    }
}

/// Listen on a free loopback port and answer from `runtime`.
async fn serve(runtime: Arc<Runtime>) -> AppResult<(String, tauri::async_runtime::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?;
    let address = listener
        .local_addr()
        .map_err(|error| AppError::Internal(error.to_string()))?;
    let router = Router::new().fallback(handle).with_state(runtime);
    let server = tauri::async_runtime::spawn(async move {
        if let Err(error) = axum::serve(listener, router).await {
            eprintln!("[offline-gateway] server stopped: {error}");
        }
    });
    Ok((format!("http://127.0.0.1:{}", address.port()), server))
}

async fn open_session(
    origin: &str,
    runtime: &Runtime,
    container_id: String,
    unlocked: UnlockedNsp,
    root_url: String,
    sealed: bool,
    module: Option<Arc<ModuleApi>>,
) -> AppResult<OfflineAccess> {
    let token = random_token()?;
    let session = ContainerSession {
        origin: origin.to_owned(),
        container_id: container_id.clone(),
        token: token.clone(),
        root_url: root_url.clone(),
        reader: Arc::new(std::sync::Mutex::new(unlocked)),
        sealed,
        last_accessed: Instant::now(),
        module,
    };
    runtime
        .container_sessions
        .write()
        .await
        .insert(container_id, session);
    Ok(OfflineAccess {
        origin: origin.to_owned(),
        token,
        url: format!("{origin}{root_url}"),
        root_url,
    })
}

/// Locate an NSP2 file by `container_id`: first the `nsp_packages` registry,
/// then a bounded walk of `<data_dir>/packages` for databases that are still
/// being rebuilt. Runs on a blocking worker because opening a reader parses
/// and decompresses the index.
async fn open_nsp2_container(data_dir: &Path, container_id: &str) -> AppResult<(NspReader, bool)> {
    let directory = data_dir.to_owned();
    let wanted = container_id.to_owned();
    tokio::task::spawn_blocking(move || -> AppResult<(NspReader, bool)> {
        let path = locate_container(&directory, &wanted)?;
        let reader = NspReader::open(&path).map_err(nsp2_app_error)?;
        let inspect = reader.inspect();
        if inspect.container_id != wanted {
            return Err(AppError::InvalidPackage(
                "container id does not match the registered package".into(),
            ));
        }
        Ok((reader, inspect.sealed))
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))?
}

fn locate_container(data_dir: &Path, container_id: &str) -> AppResult<PathBuf> {
    if let Ok(record) = crate::nsp_store::get_package(data_dir, container_id) {
        let path = PathBuf::from(record.file_path);
        if path.is_file() {
            return Ok(path);
        }
    }
    let packages = data_dir.join("packages");
    for entry in walkdir::WalkDir::new(&packages)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        let path = entry.path();
        if !path.is_file()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("nsp"))
        {
            continue;
        }
        if NspReader::open(path)
            .map(|reader| reader.inspect().container_id == container_id)
            .unwrap_or(false)
        {
            return Ok(path.to_owned());
        }
    }
    Err(AppError::InvalidPackage(format!(
        "container {container_id} is not registered"
    )))
}

async fn unlock_nsp2_container(
    reader: NspReader,
    passphrase: Option<Zeroizing<String>>,
) -> AppResult<UnlockedNsp> {
    tokio::task::spawn_blocking(move || {
        let pass = passphrase.as_ref().map(|phrase| phrase.as_str());
        reader.unlock(pass).map_err(|error| match error {
            NspError::WrongPassphrase | NspError::AuthFailed => AppError::WrongPassphrase,
            other => AppError::InvalidPackage(other.to_string()),
        })
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))?
}

fn index_root_url(index: &crate::nsp2::NspIndex) -> String {
    // Two spellings exist: the Python producer nests package metadata under
    // `package` (the canonical v2 layout), while a flattened index (the Rust
    // writer, or a manifest passed through whole) carries `root_url` at the top.
    // `nsp_store::read_package_metadata` reads both; the gateway has to as well,
    // or a container that only nests it opens `/` and answers 404.
    let root = &index.package.0;
    let nested = root
        .get("package")
        .and_then(|package| package.get("root_url"))
        .and_then(serde_json::Value::as_str);
    let flat = root.get("root_url").and_then(serde_json::Value::as_str);
    nested
        .into_iter()
        .chain(flat)
        .find(|root| root.starts_with('/') && !root.starts_with("//") && !root.contains('#'))
        .unwrap_or("/")
        .to_owned()
}

async fn handle(State(runtime): State<Arc<Runtime>>, request: Request<Body>) -> Response<Body> {
    let method = request.method().clone();
    let to_client = request.uri().path().starts_with(api::PREFIX);
    if !to_client && method != Method::GET && method != Method::HEAD {
        return plain(
            StatusCode::METHOD_NOT_ALLOWED,
            "Offline packages are read-only",
        );
    }
    let mut found = None;
    for token in session_tokens(request.headers()) {
        found = runtime.container_session_by_token(&token).await;
        if found.is_some() {
            break;
        }
    }
    let Some(session) = found else {
        return plain(StatusCode::FORBIDDEN, "Invalid offline session");
    };
    let Some(module) = session.module.clone() else {
        if to_client {
            return plain(StatusCode::NOT_FOUND, "Only installed modules have this");
        }
        return handle_container_session(&runtime, session, request).await;
    };
    // The view of a module uses this address as its proxy, so whatever a page
    // manages to send elsewhere arrives here with the other address in it.
    let foreign = request.uri().authority().is_some_and(|authority| {
        session.origin.strip_prefix("http://") != Some(authority.as_str())
    });
    if foreign {
        return plain(StatusCode::FORBIDDEN, "Modules have no network access");
    }
    // A service worker would outlive the page it came from.
    if request.headers().contains_key("service-worker") {
        return plain(StatusCode::FORBIDDEN, "Service workers are not available");
    }
    let mut response = if to_client {
        api::handle(&module, request).await
    } else {
        handle_container_session(&runtime, session, request).await
    };
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static(api::CSP),
    );
    // Plain ASCII, so it always parses; if not, everything is refused.
    let policy = header::HeaderValue::from_str(&module.permissions_policy()).unwrap_or_else(|_| {
        header::HeaderValue::from_static("camera=(), microphone=(), geolocation=()")
    });
    response.headers_mut().insert("permissions-policy", policy);
    response
}

struct ContainerResourceMeta {
    url: String,
    mime: String,
    length: u64,
    compression: String,
}

async fn handle_container_session(
    runtime: &Runtime,
    session: ContainerSession,
    request: Request<Body>,
) -> Response<Body> {
    // Every authenticated request counts as activity; the idle deadline is
    // measured from the last one, not from the last successful resource.
    runtime.touch_container_session(&session).await;
    let resource_url = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or(request.uri().path());
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    serve_container_resource(
        &session,
        resource_url,
        range,
        request.method() == Method::HEAD,
    )
    .await
}

/// Resolve, range-check and serve one resource straight out of the in-RAM
/// `UnlockedNsp`. No plaintext byte touches the filesystem: reads either seek
/// into the packed container or decrypt only the covered 64 KiB chunks.
async fn serve_container_resource(
    session: &ContainerSession,
    request_url: &str,
    range: Option<&str>,
    head: bool,
) -> Response<Body> {
    let sealed = session.sealed;
    let reader = session.reader.clone();
    let requested = request_url.to_owned();
    let meta = tokio::task::spawn_blocking(move || -> AppResult<Option<ContainerResourceMeta>> {
        let guard = reader
            .lock()
            .map_err(|_| AppError::Internal("NSP2 reader lock poisoned".into()))?;
        let Some(entry) = guard.index.resolve(&requested) else {
            return Ok(None);
        };
        let blob = guard.index.blob(entry.blob_id).map_err(nsp2_app_error)?;
        Ok(Some(ContainerResourceMeta {
            url: entry.url.clone(),
            mime: entry.mime.clone(),
            length: blob.raw_len,
            compression: blob.compression.clone(),
        }))
    })
    .await;
    let meta = match meta {
        Ok(Ok(Some(meta))) => meta,
        Ok(Ok(None)) => {
            return plain(
                StatusCode::NOT_FOUND,
                "Resource is not part of this offline package",
            );
        }
        Ok(Err(error)) => return nsp_container_error_response(sealed, error),
        Err(error) => {
            return plain(
                StatusCode::INTERNAL_SERVER_ERROR,
                &AppError::Internal(error.to_string()).to_string(),
            );
        }
    };
    let (start, end, partial) = match parse_range(range, meta.length) {
        Ok(parsed) => parsed,
        Err(_) => return range_not_satisfiable(sealed, meta.length),
    };
    let response_len = if meta.length == 0 { 0 } else { end - start + 1 };
    let mime = if meta.mime.is_empty() {
        "application/octet-stream".to_owned()
    } else {
        meta.mime
    };
    let mut builder = apply_headers(
        Response::builder()
            .status(if partial {
                StatusCode::PARTIAL_CONTENT
            } else {
                StatusCode::OK
            })
            .header(header::CONTENT_TYPE, mime)
            .header(header::CONTENT_LENGTH, response_len)
            .header(header::ACCEPT_RANGES, "bytes"),
        sealed,
    );
    if partial {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{}", meta.length),
        );
    }
    if head {
        return builder.body(Body::empty()).expect("valid response");
    }
    if response_len == 0 {
        // Authenticate an empty sealed blob's tag even though the body is
        // empty; a corrupt tag must not masquerade as a successful 200.
        if sealed {
            let r = session.reader.clone();
            let u = meta.url;
            let result = tokio::task::spawn_blocking(move || {
                let mut guard = r
                    .lock()
                    .map_err(|_| AppError::Internal("NSP2 reader lock poisoned".into()))?;
                guard.read_range(&u, 0, 0).map_err(nsp2_app_error)
            })
            .await;
            if let Ok(Err(error)) = result {
                return nsp_container_error_response(sealed, error);
            }
        }
        return builder.body(Body::empty()).expect("valid response");
    }
    if meta.compression != "none" {
        let r = session.reader.clone();
        let u = meta.url;
        let total = meta.length;
        let result = tokio::task::spawn_blocking(move || {
            let mut guard = r
                .lock()
                .map_err(|_| AppError::Internal("NSP2 reader lock poisoned".into()))?;
            guard.read_range(&u, 0, total).map_err(nsp2_app_error)
        })
        .await;
        return match result {
            Ok(Ok(bytes)) => builder
                .body(Body::from(bytes[start as usize..=end as usize].to_vec()))
                .expect("valid response"),
            Ok(Err(error)) => nsp_container_error_response(sealed, error),
            Err(error) => plain(
                StatusCode::INTERNAL_SERVER_ERROR,
                &AppError::Internal(error.to_string()).to_string(),
            ),
        };
    }
    let body_stream = stream::unfold(
        (session.reader.clone(), meta.url, start, response_len),
        |(reader, url, offset, remaining)| async move {
            if remaining == 0 {
                return None;
            }
            let count = remaining.min(NSP2_RANGE_CHUNK);
            let r = reader.clone();
            let u = url.clone();
            let item = tokio::task::spawn_blocking(move || {
                let mut guard = r
                    .lock()
                    .map_err(|_| std::io::Error::other("NSP2 reader lock poisoned"))?;
                guard
                    .read_range(&u, offset, count)
                    .map(Bytes::from)
                    .map_err(|error| std::io::Error::other(error.to_string()))
            })
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())));
            let next = (reader, url, offset + count, remaining - count);
            Some((item, next))
        },
    );
    builder
        .body(Body::from_stream(body_stream))
        .expect("valid response")
}

fn nsp_container_error_response(sealed: bool, error: AppError) -> Response<Body> {
    match error {
        AppError::WrongPassphrase | AppError::SealedUnlock => {
            let mut response = plain(StatusCode::FORBIDDEN, "Cannot open this sealed resource");
            if sealed {
                response.headers_mut().insert(
                    header::CACHE_CONTROL,
                    header::HeaderValue::from_static(NO_STORE),
                );
                response
                    .headers_mut()
                    .insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
            }
            response
        }
        AppError::InvalidPackage(message) if message.starts_with("resource not found") => {
            plain(StatusCode::NOT_FOUND, &message)
        }
        other => plain(StatusCode::INTERNAL_SERVER_ERROR, &other.to_string()),
    }
}

fn range_not_satisfiable(sealed: bool, length: u64) -> Response<Body> {
    apply_headers(
        Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CONTENT_RANGE, format!("bytes */{length}")),
        sealed,
    )
    .body(Body::from("Range is not satisfiable"))
    .expect("valid response")
}

fn apply_headers(
    builder: axum::http::response::Builder,
    sealed: bool,
) -> axum::http::response::Builder {
    // Sealed sessions must never allow a cache to retain plaintext. The
    // same headers are harmless for unsealed local packages.
    let builder = builder
        .header(header::CACHE_CONTROL, NO_STORE)
        .header("X-Content-Type-Options", "nosniff");
    if sealed {
        builder.header(header::PRAGMA, "no-cache")
    } else {
        builder
    }
}

/// The session cookie, the hidden copy's, or one of a tab on Android: cookies
/// do not tell ports apart, so each tab names its own (`netsanctum_offline_t3`).
fn is_session_cookie(name: &str) -> bool {
    name == SESSION_COOKIE
        || name == BACKGROUND_COOKIE
        || name
            .strip_prefix(SESSION_COOKIE)
            .and_then(|rest| rest.strip_prefix("_t"))
            .is_some_and(|tab| !tab.is_empty() && tab.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Every capability the request carries; at most one belongs to this address.
fn session_tokens(headers: &axum::http::HeaderMap) -> Vec<String> {
    let Some(cookie_header) = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
    else {
        return Vec::new();
    };
    cookie_header
        .split(';')
        .filter_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            is_session_cookie(name).then(|| value.to_owned())
        })
        .take(16)
        .collect()
}

fn nsp2_app_error(error: NspError) -> AppError {
    match error {
        NspError::WrongPassphrase | NspError::AuthFailed => AppError::SealedUnlock,
        other => AppError::InvalidPackage(other.to_string()),
    }
}

fn parse_range(range: Option<&str>, length: u64) -> AppResult<(u64, u64, bool)> {
    if length == 0 {
        return Ok((0, 0, false));
    }
    let Some(range) = range else {
        return Ok((0, length - 1, false));
    };
    let value = range
        .strip_prefix("bytes=")
        .ok_or(AppError::RangeNotSatisfiable)?;
    if value.contains(',') {
        return Err(AppError::RangeNotSatisfiable);
    }
    let (start, end) = value.split_once('-').ok_or(AppError::RangeNotSatisfiable)?;
    let (start, end) = if start.is_empty() {
        let suffix = end
            .parse::<u64>()
            .map_err(|_| AppError::RangeNotSatisfiable)?;
        if suffix == 0 {
            return Err(AppError::RangeNotSatisfiable);
        }
        let suffix = suffix.min(length);
        (length - suffix, length - 1)
    } else {
        let start = start
            .parse::<u64>()
            .map_err(|_| AppError::RangeNotSatisfiable)?;
        let end = if end.is_empty() {
            length - 1
        } else {
            end.parse::<u64>()
                .map_err(|_| AppError::RangeNotSatisfiable)?
        };
        (start, end)
    };
    // A range that names a byte past EOF is rejected with 416; unlike
    // browsers' advisory clamping, an explicit out-of-bounds request must not
    // silently turn into a shorter 206.
    if start >= length || end >= length || start > end {
        return Err(AppError::RangeNotSatisfiable);
    }
    Ok((start, end, true))
}

fn random_token() -> AppResult<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| AppError::Internal(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn plain(status: StatusCode, message: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, NO_STORE)
        .header(header::PRAGMA, "no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", offline_csp())
        .body(Body::from(message.to_owned()))
        .expect("static response is valid")
}

fn offline_csp() -> &'static str {
    "default-src 'self' data: blob:; connect-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; font-src 'self' data:; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'self'"
}

#[cfg(test)]
mod tests {
    use crate::nsp2::NspReader;

    use super::{
        NO_STORE, OfflineAccess, OfflineGateway, SESSION_COOKIE, is_session_cookie, parse_range,
    };
    use crate::error::AppError;

    #[test]
    fn knows_the_cookies_of_tabs() {
        assert!(is_session_cookie("netsanctum_offline"));
        assert!(is_session_cookie("netsanctum_background"));
        assert!(is_session_cookie("netsanctum_offline_t12"));
        assert!(!is_session_cookie("netsanctum_offline_t"));
        assert!(!is_session_cookie("netsanctum_offline_tx"));
        assert!(!is_session_cookie("netsanctum_offline12"));
        assert!(!is_session_cookie("access_token"));
    }

    #[test]
    fn parses_media_ranges() {
        assert_eq!((0, 99, false), parse_range(None, 100).unwrap());
        assert_eq!(
            (10, 19, true),
            parse_range(Some("bytes=10-19"), 100).unwrap()
        );
        assert_eq!((90, 99, true), parse_range(Some("bytes=-10"), 100).unwrap());
        assert_eq!((50, 99, true), parse_range(Some("bytes=50-"), 100).unwrap());
    }

    #[test]
    fn rejects_out_of_bounds_ranges() {
        assert!(parse_range(Some("bytes=100-200"), 100).is_err());
        assert!(parse_range(Some("bytes=99-100"), 100).is_err());
        assert!(parse_range(Some("bytes=-0"), 100).is_err());
        assert_eq!((50, 99, true), parse_range(Some("bytes=50-"), 100).unwrap());
    }

    fn fixture_path(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/fixtures/nsp2")
            .join(name)
    }

    fn vectors() -> serde_json::Value {
        serde_json::from_str(include_str!("../../tests/fixtures/nsp2/nsp2_vectors.json")).unwrap()
    }

    struct FixtureServer {
        _directory: tempfile::TempDir,
        gateway: OfflineGateway,
        container_id: String,
    }

    async fn start_fixture_server(name: &str) -> FixtureServer {
        let directory = tempfile::tempdir().unwrap();
        let record =
            crate::nsp_store::register_nsp(directory.path(), &fixture_path(name), None, None)
                .unwrap();
        let gateway = OfflineGateway::start(directory.path()).await.unwrap();
        FixtureServer {
            _directory: directory,
            gateway,
            container_id: record.container_id,
        }
    }

    fn http_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    async fn get(
        client: &reqwest::Client,
        access: &OfflineAccess,
        url: &str,
        range: Option<&str>,
    ) -> reqwest::Response {
        let mut request = client
            .get(format!("{}{}", access.origin, url))
            .header("cookie", format!("{}={}", SESSION_COOKIE, access.token));
        if let Some(range) = range {
            request = request.header("range", range);
        }
        request.send().await.unwrap()
    }

    fn assert_sealed_headers(response: &reqwest::Response) {
        assert_eq!(
            response
                .headers()
                .get("cache-control")
                .unwrap()
                .to_str()
                .unwrap(),
            NO_STORE,
            "sealed responses must never be cached"
        );
        assert_eq!(
            response.headers().get("pragma").unwrap().to_str().unwrap(),
            "no-cache"
        );
        assert_eq!(
            response
                .headers()
                .get("x-content-type-options")
                .unwrap()
                .to_str()
                .unwrap(),
            "nosniff"
        );
    }

    #[tokio::test]
    async fn container_gateway_serves_200_html_css_and_binary() {
        let server = start_fixture_server("unsealed_sample.nsp").await;
        let access = server
            .gateway
            .activate_unsealed(server.container_id.clone())
            .await
            .unwrap();
        assert_eq!(access.url, format!("{}{}", access.origin, access.root_url));
        // The golden nests its root_url under `package`; it must not fall back to `/`.
        assert_eq!(access.root_url, "/fixture/dashboard?package_id=fixture_pkg");
        let client = http_client();
        let mut reader = NspReader::open(fixture_path("unsealed_sample.nsp"))
            .unwrap()
            .unlock(None)
            .unwrap();

        for url in [
            "/fixture/index.html",
            "/static/tailwind.css",
            "/fixture/big.bin",
        ] {
            let expected = reader.read_blob(url).unwrap();
            let expected_mime = reader.index.entry(url).unwrap().mime.clone();
            let response = get(&client, &access, url, None).await;
            assert_eq!(response.status(), reqwest::StatusCode::OK, "{url}");
            assert_eq!(
                response
                    .headers()
                    .get("content-type")
                    .unwrap()
                    .to_str()
                    .unwrap(),
                expected_mime,
                "{url}"
            );
            assert_eq!(
                response
                    .headers()
                    .get("x-content-type-options")
                    .unwrap()
                    .to_str()
                    .unwrap(),
                "nosniff"
            );
            assert_eq!(
                response.bytes().await.unwrap().as_ref(),
                expected.as_slice()
            );
        }

        // HTMX/fetch append `package_id`; an exact entry wins, otherwise the
        // clean path is used without rewriting the stored canonical URL.
        let html = reader.read_blob("/fixture/index.html").unwrap();
        let response = get(
            &client,
            &access,
            "/fixture/index.html?package_id=fixture-package",
            None,
        )
        .await;
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.bytes().await.unwrap().as_ref(), html.as_slice());
    }

    #[tokio::test]
    async fn container_gateway_serves_206_across_chunk_boundaries() {
        let server = start_fixture_server("unsealed_sample.nsp").await;
        let access = server
            .gateway
            .activate_unsealed(server.container_id.clone())
            .await
            .unwrap();
        let client = http_client();
        let mut reader = NspReader::open(fixture_path("unsealed_sample.nsp"))
            .unwrap()
            .unlock(None)
            .unwrap();
        let url = "/fixture/big.bin";
        let raw_len = reader
            .index
            .blob(reader.index.entry(url).unwrap().blob_id)
            .unwrap()
            .raw_len;
        assert!(raw_len > 131_100);
        let (start, end) = (65_520_u64, 131_100_u64);
        let expected = reader.read_range(url, start, end - start + 1).unwrap();

        let response = get(&client, &access, url, Some(&format!("bytes={start}-{end}"))).await;
        assert_eq!(response.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response
                .headers()
                .get("content-range")
                .unwrap()
                .to_str()
                .unwrap(),
            format!("bytes {start}-{end}/{raw_len}")
        );
        assert_eq!(
            response
                .headers()
                .get("content-length")
                .unwrap()
                .to_str()
                .unwrap(),
            (end - start + 1).to_string()
        );
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            expected.as_slice()
        );

        // Open-ended and suffix ranges keep their RFC semantics.
        let tail = reader.read_range(url, raw_len - 100, 100).unwrap();
        let response = get(&client, &access, url, Some("bytes=-100")).await;
        assert_eq!(response.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response
                .headers()
                .get("content-range")
                .unwrap()
                .to_str()
                .unwrap(),
            format!("bytes {}-{}/{raw_len}", raw_len - 100, raw_len - 1)
        );
        assert_eq!(response.bytes().await.unwrap().as_ref(), tail.as_slice());
    }

    #[tokio::test]
    async fn container_gateway_rejects_out_of_bounds_range_with_416() {
        let server = start_fixture_server("unsealed_sample.nsp").await;
        let access = server
            .gateway
            .activate_unsealed(server.container_id.clone())
            .await
            .unwrap();
        let client = http_client();
        let reader = NspReader::open(fixture_path("unsealed_sample.nsp"))
            .unwrap()
            .unlock(None)
            .unwrap();
        let url = "/fixture/big.bin";
        let raw_len = reader
            .index
            .blob(reader.index.entry(url).unwrap().blob_id)
            .unwrap()
            .raw_len;
        let response = get(
            &client,
            &access,
            url,
            Some(&format!("bytes={}-{}", raw_len + 10, raw_len + 20)),
        )
        .await;
        assert_eq!(
            response.status(),
            reqwest::StatusCode::RANGE_NOT_SATISFIABLE
        );
        assert_eq!(
            response
                .headers()
                .get("content-range")
                .unwrap()
                .to_str()
                .unwrap(),
            format!("bytes */{raw_len}")
        );
        assert_eq!(
            response
                .headers()
                .get("x-content-type-options")
                .unwrap()
                .to_str()
                .unwrap(),
            "nosniff"
        );
    }

    #[tokio::test]
    async fn sealed_container_wrong_passphrase_lock_and_no_store_headers() {
        let vectors = vectors();
        let passphrase = vectors["passphrase"].as_str().unwrap();
        let server = start_fixture_server("sealed_sample.nsp").await;
        let client = http_client();

        // A wrong phrase never creates a session, and the typed error is
        // preserved across the blocking Argon2id boundary.
        assert!(matches!(
            server
                .gateway
                .activate_sealed(server.container_id.clone(), "wrong passphrase".to_owned())
                .await,
            Err(AppError::WrongPassphrase)
        ));
        assert!(!server.gateway.is_unlocked(&server.container_id).await);

        let access = server
            .gateway
            .activate_sealed(server.container_id.clone(), passphrase.to_owned())
            .await
            .unwrap();
        assert!(server.gateway.is_unlocked(&server.container_id).await);
        let mut reader = NspReader::open(fixture_path("sealed_sample.nsp"))
            .unwrap()
            .unlock(Some(passphrase))
            .unwrap();

        let html_url = "/fixture/index.html";
        let html = reader.read_blob(html_url).unwrap();
        let response = get(&client, &access, html_url, None).await;
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_sealed_headers(&response);
        assert_eq!(response.bytes().await.unwrap().as_ref(), html.as_slice());

        let binary_url = "/fixture/big.bin";
        let raw_len = reader
            .index
            .blob(reader.index.entry(binary_url).unwrap().blob_id)
            .unwrap()
            .raw_len;
        let expected = reader.read_range(binary_url, 65_520, 65_600).unwrap();
        let response = get(&client, &access, binary_url, Some("bytes=65520-131119")).await;
        assert_eq!(response.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_sealed_headers(&response);
        assert_eq!(
            response
                .headers()
                .get("content-range")
                .unwrap()
                .to_str()
                .unwrap(),
            format!("bytes 65520-131119/{raw_len}")
        );
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            expected.as_slice()
        );

        // 404 is also a sealed response: it must carry the same no-store set.
        let response = get(&client, &access, "/not-in-container", None).await;
        assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
        assert_sealed_headers(&response);

        // 416 must include Content-Range and the sealed header set.
        let response = get(
            &client,
            &access,
            binary_url,
            Some(&format!("bytes={}-", raw_len + 1)),
        )
        .await;
        assert_eq!(
            response.status(),
            reqwest::StatusCode::RANGE_NOT_SATISFIABLE
        );
        assert_sealed_headers(&response);
        assert_eq!(
            response
                .headers()
                .get("content-range")
                .unwrap()
                .to_str()
                .unwrap(),
            format!("bytes */{raw_len}")
        );

        // Explicit lock scatters the DEK + index; the old cookie is refused.
        server.gateway.lock_session(&server.container_id).await;
        assert!(!server.gateway.is_unlocked(&server.container_id).await);
        let response = get(&client, &access, html_url, None).await;
        assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
        assert_sealed_headers(&response);
    }

    fn sha_hex(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(bytes))
    }

    /// The path a user takes with a saved sealed Vault: unlock, open the root
    /// page, load the snapshot it fetches, then pull the media it points at with
    /// a Range request. Every URL is taken from the data, never hardcoded, so a
    /// root that is not in the container (the original bug) fails here.
    #[tokio::test]
    async fn sealed_vault_container_opens_root_page_items_and_media() {
        let all = vectors();
        let v = &all["vault"];
        let passphrase = v["passphrase"].as_str().unwrap();
        let server = start_fixture_server(v["file"].as_str().unwrap()).await;
        let client = http_client();

        let access = server
            .gateway
            .activate_sealed(server.container_id.clone(), passphrase.to_owned())
            .await
            .unwrap();
        assert_eq!(access.root_url, v["root_url"].as_str().unwrap());
        assert_eq!(access.url, format!("{}{}", access.origin, access.root_url));

        // 1. The page the app navigates to.
        let response = get(&client, &access, &access.root_url, None).await;
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_sealed_headers(&response);
        assert!(
            response
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        let html = response.bytes().await.unwrap();
        assert_eq!(sha_hex(&html), v["dashboard_sha256"].as_str().unwrap());

        // 2. What that page links and fetches: the two static assets, then the
        //    package-mode data URLs the dashboard builds with packageUrl().
        for (url, digest) in v["static"].as_object().unwrap() {
            let response = get(&client, &access, url, None).await;
            assert_eq!(response.status(), reqwest::StatusCode::OK, "{url}");
            assert_sealed_headers(&response);
            let body = response.bytes().await.unwrap();
            assert_eq!(sha_hex(&body), digest.as_str().unwrap(), "{url}");
        }
        for key in ["stats_url", "collections_url"] {
            let response = get(&client, &access, v[key].as_str().unwrap(), None).await;
            assert_eq!(response.status(), reqwest::StatusCode::OK, "{key}");
            assert_sealed_headers(&response);
            let body = response.bytes().await.unwrap();
            serde_json::from_slice::<serde_json::Value>(&body).unwrap();
        }
        let response = get(&client, &access, v["items_url"].as_str().unwrap(), None).await;
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_sealed_headers(&response);
        let body = response.bytes().await.unwrap();
        assert_eq!(sha_hex(&body), v["items_sha256"].as_str().unwrap());
        let cards: serde_json::Value = serde_json::from_slice(&body).unwrap();
        // A card only claims a file the container holds: the page asks for a
        // picture exactly when `has_image` is set.
        let claimed: Vec<i64> = cards
            .as_array()
            .unwrap()
            .iter()
            .filter(|card| card["has_image"] == true || card["has_media"] == true)
            .map(|card| card["id"].as_i64().unwrap())
            .collect();
        assert_eq!(claimed, vec![40]);
        let advertised = [v["media_url"].as_str().unwrap()];

        // 3. The advertised card file is served; a blind card claimed none.
        let media_url = advertised[0];
        let media_len = v["media_len"].as_u64().unwrap();
        let response = get(&client, &access, media_url, None).await;
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_sealed_headers(&response);
        assert_eq!(response.headers().get("content-type").unwrap(), "image/png");
        let whole = response.bytes().await.unwrap();
        assert_eq!(whole.len() as u64, media_len);
        assert_eq!(sha_hex(&whole), v["media_sha256"].as_str().unwrap());

        // 4. Range reads across 64 KiB chunk boundaries (what <video> does).
        for probe in v["ranges"].as_array().unwrap() {
            let start = probe["start"].as_u64().unwrap();
            let length = probe["length"].as_u64().unwrap();
            let end = start + length - 1;
            let response = get(
                &client,
                &access,
                media_url,
                Some(&format!("bytes={start}-{end}")),
            )
            .await;
            assert_eq!(response.status(), reqwest::StatusCode::PARTIAL_CONTENT);
            assert_sealed_headers(&response);
            assert_eq!(
                response
                    .headers()
                    .get("content-range")
                    .unwrap()
                    .to_str()
                    .unwrap(),
                format!("bytes {start}-{end}/{media_len}")
            );
            let part = response.bytes().await.unwrap();
            assert_eq!(part.len() as u64, length);
            assert_eq!(sha_hex(&part), probe["sha256"].as_str().unwrap());
        }

        // 5. Locking kills the session: the same cookie is refused.
        server.gateway.lock_session(&server.container_id).await;
        let response = get(&client, &access, &access.root_url, None).await;
        assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn container_gateway_prefers_exact_path_and_query() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("query.nsp");
        let mut writer = crate::nsp2::NspWriter::with_options(
            &source,
            false,
            None,
            None,
            16_384,
            1,
            1,
            Some([42; 16]),
        )
        .unwrap();
        writer
            .add_bytes(
                "/items?package_id=exact",
                b"exact-query-body",
                "text/plain",
                "asset",
                "content",
            )
            .unwrap();
        writer
            .add_bytes(
                "/items",
                b"clean-path-body",
                "text/plain",
                "asset",
                "content",
            )
            .unwrap();
        writer
            .finish(serde_json::json!({"package_id": "query", "root_url": "/items"}))
            .unwrap();
        let record = crate::nsp_store::register_nsp(directory.path(), &source, None, None).unwrap();
        let gateway = OfflineGateway::start(directory.path()).await.unwrap();
        let access = gateway
            .activate_unsealed(record.container_id)
            .await
            .unwrap();
        let client = http_client();

        let response = get(&client, &access, "/items?package_id=exact", None).await;
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            b"exact-query-body"
        );
        let response = get(&client, &access, "/items?package_id=extra", None).await;
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"clean-path-body");
        let response = get(&client, &access, "/items", None).await;
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"clean-path-body");
    }

    #[tokio::test]
    async fn rejects_unauthenticated_requests() {
        let server = start_fixture_server("unsealed_sample.nsp").await;
        let client = http_client();
        let response = client
            .get(format!("{}/fixture/index.html", server.gateway.origin))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
    }
}
