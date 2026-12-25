//! What a page of an installed module can ask the client for, over the same
//! loopback gateway that serves its files. Described in `docs/client-modules.md`.
//!
//! The session cookie says which module is asking, so a request never names
//! one and cannot reach the records of another.

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, Response, StatusCode, header};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::grants::Grants;
use super::package::{Manifest, Permission};
use super::records::{self, RecordStore};
use crate::error::{AppError, AppResult};

pub const PREFIX: &str = "/_client/";

/// A module's pages reach the gateway and nothing else: no other site, no new
/// window, no download.
pub const CSP: &str = "sandbox allow-scripts allow-same-origin allow-forms allow-modals; default-src 'self' data: blob:; connect-src 'self'; img-src 'self' data: blob:; media-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; font-src 'self' data:; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'";

/// Refused by the engine itself where it knows the header, whatever the
/// client's own window or app has been allowed.
pub const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=(), display-capture=(), clipboard-read=(), usb=(), serial=(), hid=(), bluetooth=(), midi=()";

pub struct ModuleApi {
    pub manifest: Manifest,
    pub fingerprint: String,
    pub grants: Arc<Grants>,
    pub database: PathBuf,
    /// Opened by the first allowed request, so a module that was never allowed
    /// to keep anything leaves no file.
    pub records: Mutex<Option<Arc<RecordStore>>>,
}

impl ModuleApi {
    /// Asked anew for every request: a switch in the settings works at once.
    fn allows(&self, permission: Permission) -> bool {
        self.manifest.permissions.contains(&permission)
            && self
                .grants
                .allows(&self.manifest.id, &self.fingerprint, permission)
    }

    fn granted(&self) -> Vec<Permission> {
        let asked = self.manifest.permissions.iter().copied();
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

/// What a method needs. The one place that decides it: `handle` asks before
/// anything of the request is looked at, and a method missing here is unknown.
fn needs(parts: &[&str]) -> Option<Option<Permission>> {
    match parts {
        ["v1", "module"] => Some(None),
        ["v1", "records", ..] => Some(Some(Permission::Storage)),
        _ => None,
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
    match needs(&parts) {
        None => return refuse(StatusCode::NOT_FOUND, "no such client method"),
        Some(Some(permission)) if !api.allows(permission) => {
            return answer(
                StatusCode::FORBIDDEN,
                &json!({ "error": "not allowed by the person", "permission": permission }),
            );
        }
        Some(_) => {}
    }
    match parts.as_slice() {
        ["v1", "module"] if request.method() == Method::GET => answer(
            StatusCode::OK,
            &json!({
                "id": api.manifest.id,
                "version": api.manifest.version,
                "permissions": api.manifest.permissions,
                "granted": api.granted(),
                "client_version": env!("CARGO_PKG_VERSION"),
            }),
        ),
        ["v1", "records", collection] => handle_records(api, request, collection, None).await,
        ["v1", "records", collection, id] => {
            handle_records(api, request, collection, Some(id)).await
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
    let method = request.method().clone();
    match (method, id.map(str::to_owned)) {
        (Method::GET, None) => {
            let after = request
                .uri()
                .query()
                .and_then(|query| {
                    url::form_urlencoded::parse(query.as_bytes())
                        .find(|(key, _)| key == "after")
                        .map(|(_, value)| value.into_owned())
                })
                .unwrap_or_default();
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
            respond(run(move || store.put(&collection, &id, data)).await)
        }
        (Method::DELETE, Some(id)) => match run(move || store.delete(&collection, &id)).await {
            Ok(false) => refuse(StatusCode::NOT_FOUND, "no such record"),
            Ok(true) => answer(StatusCode::OK, &json!({})),
            Err(error) => respond::<()>(Err(error)),
        },
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    }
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
