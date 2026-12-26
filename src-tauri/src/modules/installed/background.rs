//! `background`: a hidden copy of a module that runs while the client does,
//! whether its page is on the screen or not. It is the same module at an
//! address of its own, opened with `request: {"background": true}`, and it has
//! what the module was allowed except what only the screen may have: no
//! microphone, camera, location, clipboard reading, web window or folder dialog.
//!
//! It starts with the client and when the person allows it, and ends when they
//! take it away, switch the module off, update or remove it. On Android a
//! foreground service with a notification keeps the process while one runs
//! (`BackgroundModules.kt`); its button stops them until the next start.

use std::sync::Arc;

use serde_json::json;
use tauri::{AppHandle, Manager};

use super::{Permission, blocking, grants::Grants, load, node, sync};
use crate::error::AppResult;
use crate::modules::ModuleSettings;
use crate::state::AppState;

/// Its place in the gateway, next to the page on the screen.
pub fn key(id: &str) -> String {
    format!("{id}:background")
}

pub async fn start(app: &AppHandle, id: &str) {
    if let Err(error) = try_start(app, id).await {
        eprintln!("background of {id}: {error}");
    }
}

async fn try_start(app: &AppHandle, id: &str) -> AppResult<()> {
    if !app.state::<ModuleSettings>().is_enabled(id) {
        return Ok(());
    }
    let state = app.state::<AppState>();
    let data_dir = state.data_dir().to_owned();
    let grants = app.state::<Arc<Grants>>().inner().clone();
    let module = id.to_owned();
    let (path, mut api) = blocking(move || load(&data_dir, &grants, &module)).await?;
    if !api.allows(Permission::Background) {
        return Ok(());
    }
    api.background = true;
    let session = app.clone();
    api.node = node::NodeAccess::new(Box::new(move || {
        session.state::<AppState>().download_session()
    }))?;
    api.syncing = app.state::<Arc<sync::Syncing>>().inner().clone();
    api.request = Some(json!({ "background": true }));
    api.app = Some(app.clone());
    let title = api.manifest.title.clone();
    let gateway = state.offline_gateway().await?;
    let access = gateway.activate_module(path, api).await?;
    let opened = platform::open(app, id, &title, access);
    if opened.is_err() {
        gateway.close_module(&key(id)).await;
    }
    opened
}

pub async fn stop(app: &AppHandle, id: &str) {
    platform::close(app, id);
    if let Ok(gateway) = app.state::<AppState>().offline_gateway().await {
        gateway.close_module(&key(id)).await;
    }
}

/// At the start of the client: every module that may.
pub async fn start_all(app: AppHandle) {
    // After the client's own window has come up.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let data_dir = app.state::<AppState>().data_dir().to_owned();
    let grants = app.state::<Arc<Grants>>().inner().clone();
    let found = blocking(move || Ok(super::list(&data_dir, &grants))).await;
    for (id, installed) in found.unwrap_or_default() {
        let allowed = installed
            .permissions
            .iter()
            .any(|asked| asked.id == Permission::Background && asked.granted);
        if allowed {
            start(&app, &id).await;
        }
    }
}

#[cfg(not(mobile))]
mod platform {
    use tauri::{AppHandle, Manager};

    use crate::error::AppResult;
    use crate::offline_gateway::OfflineAccess;

    fn label(id: &str) -> String {
        format!("background-{id}")
    }

    pub fn open(app: &AppHandle, id: &str, _title: &str, access: OfflineAccess) -> AppResult<()> {
        crate::offline_view::open_background(app, &label(id), access)
    }

    pub fn close(app: &AppHandle, id: &str) {
        if let Some(view) = app.get_webview(&label(id)) {
            let _ = view.close();
        }
    }
}

#[cfg(target_os = "android")]
mod platform {
    use tauri::AppHandle;

    use crate::error::AppResult;
    use crate::offline_gateway::OfflineAccess;

    pub fn open(app: &AppHandle, id: &str, title: &str, access: OfflineAccess) -> AppResult<()> {
        crate::mobile_node::open_background(app, id, title, &access)
    }

    pub fn close(app: &AppHandle, id: &str) {
        crate::mobile_node::close_background(app, id);
    }
}

#[cfg(all(mobile, not(target_os = "android")))]
mod platform {
    use tauri::AppHandle;

    use crate::error::{AppError, AppResult};
    use crate::offline_gateway::OfflineAccess;

    pub fn open(_: &AppHandle, _: &str, _: &str, _: OfflineAccess) -> AppResult<()> {
        Err(AppError::Internal("not supported on this platform".into()))
    }

    pub fn close(_: &AppHandle, _: &str) {}
}
