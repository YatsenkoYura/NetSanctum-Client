use std::time::Duration;

mod atomic_file;
mod config;
mod credentials;
mod downloads;
mod drive_mirror;
mod drive_sync;
mod error;
mod library;
#[cfg(target_os = "android")]
mod mobile_node;
mod modules;
mod node;
#[cfg(not(mobile))]
mod node_view;
#[path = "nsp2/mod.rs"]
// A complete container library: the reader and writer expose more than the app
// calls today (builders, raw accessors, the test fixtures' constructors).
#[allow(dead_code)]
mod nsp2;
mod nsp_store;
mod offline_gateway;
#[cfg(not(mobile))]
mod offline_view;
mod passphrase_prompt;
mod state;
mod theme;
#[cfg(not(mobile))]
mod window_chrome;

use state::{AppState, BootstrapState, ConnectRequest, ConnectionState};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::error::AppResult;

#[tauri::command]
fn get_theme(state: State<'_, AppState>) -> theme::Theme {
    theme::ThemeStore::new(state.data_dir()).load()
}

/// The Android node view's theme, relayed by the shell's own webview.
#[tauri::command]
fn report_theme(
    app: AppHandle,
    state: State<'_, AppState>,
    vars: std::collections::BTreeMap<String, String>,
) {
    let store = theme::ThemeStore::new(state.data_dir());
    theme::handle_report(&app, &store, theme::from_report(vars.into_iter()));
}

#[tauri::command]
async fn bootstrap(app: AppHandle, state: State<'_, AppState>) -> AppResult<BootstrapState> {
    let result = state.bootstrap().await?;
    #[cfg(target_os = "android")]
    let result = {
        let mut result = result;
        if result.vault_exists
            && let Some(password) = mobile_node::load_vault_password(&app)?
        {
            result.connection = state.unlock(password).await?;
        }
        result
    };
    #[cfg(not(target_os = "android"))]
    let _ = app;
    Ok(result)
}

#[tauri::command]
async fn diagnose_node(
    state: State<'_, AppState>,
    node_url: String,
    allow_insecure_http: bool,
) -> AppResult<Vec<String>> {
    state.diagnose_node(node_url, allow_insecure_http).await
}

#[tauri::command]
async fn shortcut_online_available(
    state: State<'_, AppState>,
    node_origin: String,
) -> AppResult<bool> {
    state.shortcut_online_available(&node_origin).await
}

#[tauri::command]
fn download_package(
    app: AppHandle,
    manifest_url: String,
    passphrase: Option<String>,
) -> AppResult<bool> {
    downloads::enqueue(&app, manifest_url, passphrase)
}

#[tauri::command]
async fn connect_node(
    app: AppHandle,
    state: State<'_, AppState>,
    request: ConnectRequest,
) -> AppResult<ConnectionState> {
    #[cfg(target_os = "android")]
    let (request, device_password) = {
        let mut request = request;
        let password = if request.remember_without_password {
            let password = mobile_node::new_vault_password()?;
            request.vault_password = password.to_string();
            Some(password)
        } else {
            None
        };
        (request, password)
    };
    let _ = app.emit_to("main", "connection-progress", "Проверяем доступ к узлу…");
    let progress_app = app.clone();
    let connection = tokio::time::timeout(
        Duration::from_secs(20),
        state.connect(request, move || {
            let _ =
                progress_app.emit_to("main", "connection-progress", "Создаём защищённый vault…");
        }),
    )
    .await
    .map_err(|_| {
        crate::error::AppError::NodeUnavailable("превышено время ожидания авторизации".into())
    })??;
    #[cfg(target_os = "android")]
    if let Some(password) = device_password {
        if let Err(error) = mobile_node::store_vault_password(&app, password.as_str()) {
            let _ = state.disconnect();
            return Err(error);
        }
    } else {
        mobile_node::clear_vault_password(&app);
    }
    #[cfg(not(mobile))]
    node_view::open(&app, &state)?;
    #[cfg(target_os = "android")]
    mobile_node::open(&app, &state)?;
    #[cfg(all(mobile, not(target_os = "android")))]
    let _ = app;
    Ok(connection)
}

#[tauri::command]
fn save_mobile_session(
    state: State<'_, AppState>,
    request: ConnectRequest,
    access_token: String,
    expires_in: u64,
) -> AppResult<ConnectionState> {
    state.save_mobile_session(request, access_token, expires_in)
}

#[tauri::command]
async fn unlock_vault(
    app: AppHandle,
    state: State<'_, AppState>,
    password: String,
) -> AppResult<ConnectionState> {
    let connection = state.unlock(password).await?;
    #[cfg(not(mobile))]
    if connection.is_connected() {
        node_view::open(&app, &state)?;
    }
    #[cfg(target_os = "android")]
    if connection.is_connected() {
        mobile_node::open(&app, &state)?;
    }
    #[cfg(all(mobile, not(target_os = "android")))]
    let _ = app;
    Ok(connection)
}

#[tauri::command]
async fn unlock_shortcut(
    state: State<'_, AppState>,
    password: String,
) -> AppResult<ConnectionState> {
    state.unlock(password).await
}

#[tauri::command]
fn open_node(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    #[cfg(not(mobile))]
    {
        node_view::open(&app, &state)
    }
    #[cfg(target_os = "android")]
    {
        mobile_node::open(&app, &state)
    }
    #[cfg(all(mobile, not(target_os = "android")))]
    {
        let _ = (app, state);
        Err(crate::error::AppError::Internal(
            "Live node browsing is not available on this platform yet.".into(),
        ))
    }
}

#[tauri::command]
fn open_node_module(
    app: AppHandle,
    state: State<'_, AppState>,
    module_path: String,
) -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        mobile_node::open_path(&app, &state, Some(&module_path))
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = module_path;
        node_view::open(&app, &state)
    }
}

#[tauri::command]
fn disconnect_node(app: AppHandle, state: State<'_, AppState>) -> AppResult<ConnectionState> {
    let result = state.disconnect();
    #[cfg(target_os = "android")]
    mobile_node::clear_vault_password(&app);
    #[cfg(not(mobile))]
    {
        for label in ["node", "offline"] {
            if let Some(webview) = app.get_webview(label) {
                let _ = webview.clear_all_browsing_data();
                let _ = webview.close();
            }
        }
        window_chrome::show_home(&app);
    }
    #[cfg(mobile)]
    let _ = app;
    result
}

/// Forget the master token and session until the vault password is entered
/// again; the saved node stays. The node's webview goes with the session, so
/// nothing of it is left to show without unlocking.
#[tauri::command]
fn lock_vault(app: AppHandle, state: State<'_, AppState>) -> ConnectionState {
    let connection = state.lock_vault();
    #[cfg(not(mobile))]
    if let Some(webview) = app.get_webview("node") {
        let _ = webview.clear_all_browsing_data();
        let _ = webview.close();
    }
    #[cfg(mobile)]
    let _ = app;
    connection
}

#[tauri::command]
fn reset_connection(app: AppHandle, state: State<'_, AppState>) -> AppResult<ConnectionState> {
    let result = state.disconnect();
    #[cfg(target_os = "android")]
    mobile_node::clear_vault_password(&app);
    #[cfg(not(target_os = "android"))]
    let _ = app;
    result
}

#[derive(serde::Deserialize)]
struct DriveRemoteState {
    head_revision: i64,
    nodes: Vec<crate::drive_sync::RemoteEntry>,
}

#[tauri::command]
fn list_drive_mounts(state: State<'_, AppState>) -> AppResult<Vec<crate::library::DriveMount>> {
    state.library().list_drive_mounts()
}

#[tauri::command]
fn bind_drive_workspace(
    state: State<'_, AppState>,
    workspace_id: i64,
    workspace_title: String,
    local_path: String,
) -> AppResult<()> {
    let session = state.download_session()?;
    let origin = session.node_url.origin().ascii_serialization();
    state
        .library()
        .bind_drive_mount(&origin, workspace_id, &workspace_title, &local_path)
}

#[tauri::command]
fn unlink_drive_workspace(
    state: State<'_, AppState>,
    node_origin: String,
    workspace_id: i64,
) -> AppResult<()> {
    state
        .library()
        .unlink_drive_mount(&node_origin, workspace_id)
}

#[tauri::command]
async fn plan_drive_sync(
    state: State<'_, AppState>,
    node_origin: String,
    workspace_id: i64,
) -> AppResult<crate::drive_sync::SyncPlan> {
    let session = state.download_session()?;
    if session.node_url.origin().ascii_serialization() != node_origin {
        return Err(crate::error::AppError::SessionMissing);
    }
    let mount = state
        .library()
        .list_drive_mounts()?
        .into_iter()
        .find(|m| m.node_origin == node_origin && m.workspace_id == workspace_id)
        .ok_or_else(|| crate::error::AppError::Storage("Drive workspace is not mounted".into()))?;
    let base = state.library().drive_index(&node_origin, workspace_id)?;
    // This is an explicit sync preview: hash every local file so a same-size edit
    // with a preserved mtime cannot make a destructive mirror preview stale.
    let local = crate::drive_sync::scan_local_dir(std::path::Path::new(&mount.local_path), &[])
        .map_err(crate::error::AppError::Storage)?;
    let path = format!("/api/drive/workspaces/{workspace_id}/sync/state?since_revision=0");
    let response = state
        .node_client()
        .get_authenticated(&session.node_url, &path, &session.credential)
        .await?;
    if !response.status().is_success() {
        return Err(crate::error::AppError::NodeUnavailable(format!(
            "Drive sync state returned HTTP {}",
            response.status()
        )));
    }
    let remote: DriveRemoteState = response
        .json()
        .await
        .map_err(|e| crate::error::AppError::InvalidNodeResponse(e.to_string()))?;
    Ok(crate::drive_sync::plan_diff(
        &base,
        &local,
        &remote.nodes,
        remote.head_revision,
    ))
}

#[tauri::command]
async fn execute_drive_sync(
    app: AppHandle,
    state: State<'_, AppState>,
    node_origin: String,
    workspace_id: i64,
    resolutions: std::collections::HashMap<String, crate::drive_sync::ConflictResolution>,
) -> AppResult<crate::drive_sync::SyncSummary> {
    let session = state.download_session()?;
    if session.node_url.origin().ascii_serialization() != node_origin {
        return Err(crate::error::AppError::SessionMissing);
    }
    let mount = state
        .library()
        .list_drive_mounts()?
        .into_iter()
        .find(|m| m.node_origin == node_origin && m.workspace_id == workspace_id)
        .ok_or_else(|| crate::error::AppError::Storage("Drive workspace is not mounted".into()))?;
    let _ = app.emit(
        "drive-sync-status",
        serde_json::json!({"status":"running","workspace_id":workspace_id}),
    );
    let result = crate::drive_sync::execute_workspace_sync(
        state.node_client(),
        &session,
        state.library(),
        &mount,
        resolutions,
    )
    .await;
    match &result {
        Ok(summary) => {
            let _=app.emit("drive-sync-status",serde_json::json!({"status":"complete","workspace_id":workspace_id,"head_revision":summary.head_revision}));
        }
        Err(error) => {
            let _=app.emit("drive-sync-status",serde_json::json!({"status":"error","workspace_id":workspace_id,"message":error.to_string()}));
        }
    }
    result
}

#[tauri::command]
async fn mirror_drive_workspace(
    app: AppHandle,
    state: State<'_, AppState>,
    node_origin: String,
    workspace_id: i64,
    direction: crate::drive_mirror::MirrorDirection,
    expected_snapshot: String,
) -> AppResult<crate::drive_mirror::MirrorSummary> {
    let session = state.download_session()?;
    if session.node_url.origin().ascii_serialization() != node_origin {
        return Err(crate::error::AppError::SessionMissing);
    }
    let mount = state
        .library()
        .list_drive_mounts()?
        .into_iter()
        .find(|m| m.node_origin == node_origin && m.workspace_id == workspace_id)
        .ok_or_else(|| crate::error::AppError::Storage("Drive workspace is not mounted".into()))?;
    let _ = app.emit(
        "drive-sync-status",
        serde_json::json!({"status":"running","workspace_id":workspace_id,"direction":direction}),
    );
    let result = crate::drive_mirror::mirror_workspace(
        state.node_client(),
        &session,
        state.library(),
        &mount,
        direction,
        &expected_snapshot,
    )
    .await;
    match &result {
        Ok(summary) => {
            let _=app.emit("drive-sync-status",serde_json::json!({"status":"complete","workspace_id":workspace_id,"direction":summary.direction,"head_revision":summary.head_revision}));
        }
        Err(error) => {
            let _=app.emit("drive-sync-status",serde_json::json!({"status":"error","workspace_id":workspace_id,"message":error.to_string()}));
        }
    }
    result
}

#[tauri::command]
fn is_mobile() -> bool {
    cfg!(mobile)
}

#[tauri::command]
fn create_module_shortcut(
    app: AppHandle,
    node_origin: String,
    module_id: String,
    module_title: String,
    module_path: String,
    name: String,
    icon_text: String,
) -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        return mobile_node::create_shortcut(
            &app,
            &node_origin,
            &module_id,
            &module_title,
            &module_path,
            &name,
            &icon_text,
        );
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (
            app,
            node_origin,
            module_id,
            module_title,
            module_path,
            name,
            icon_text,
        );
        Err(crate::error::AppError::Internal(
            "Module shortcuts are only available on Android.".into(),
        ))
    }
}

#[tauri::command]
#[cfg(target_os = "android")]
fn take_mobile_shortcut(app: AppHandle) -> AppResult<Option<mobile_node::ShortcutTarget>> {
    mobile_node::take_shortcut(&app)
}

#[tauri::command]
#[cfg(not(target_os = "android"))]
fn take_mobile_shortcut(_app: AppHandle) -> AppResult<Option<serde_json::Value>> {
    Ok(None)
}

#[tauri::command]
fn show_home(app: AppHandle) {
    #[cfg(not(mobile))]
    window_chrome::show_home(&app);
    #[cfg(mobile)]
    let _ = app;
}

#[tauri::command]
fn navigate_back(app: AppHandle) {
    #[cfg(not(mobile))]
    window_chrome::navigate_back(&app);
    #[cfg(mobile)]
    let _ = app;
}

#[tauri::command]
fn hide_to_tray(app: AppHandle) {
    #[cfg(not(mobile))]
    window_chrome::hide_or_close(&app);
    #[cfg(mobile)]
    let _ = app;
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "android")]
    let builder = builder.plugin(mobile_node::init());
    // The client's own commands. A module's are listed in the module.
    let core: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        modules::list_modules,
        modules::set_module_enabled,
        modules::installed::offer_module,
        modules::installed::answer_module_offer,
        modules::installed::uninstall_module,
        modules::installed::set_module_permission,
        modules::installed::open_module,
        bootstrap,
        get_theme,
        report_theme,
        diagnose_node,
        shortcut_online_available,
        download_package,
        downloads::list_nsp_packages,
        downloads::open_nsp_offline,
        downloads::open_sealed_nsp_offline,
        downloads::lock_nsp_session,
        downloads::import_nsp,
        downloads::export_nsp,
        downloads::export_nsp_package,
        downloads::import_nsp_from_device,
        downloads::take_incoming_nsp,
        downloads::export_nsp_to_device,
        downloads::open_sealed_nsp_prompted,
        passphrase_prompt::passphrase_prompt_spec,
        passphrase_prompt::passphrase_prompt_submit,
        passphrase_prompt::passphrase_prompt_cancel,
        downloads::rekey_nsp,
        downloads::rename_sealed_alias,
        downloads::rename_nsp_package,
        downloads::set_nsp_package_group,
        downloads::rename_nsp_group,
        downloads::delete_nsp_package,
        downloads::rescan_nsp_library,
        connect_node,
        save_mobile_session,
        unlock_vault,
        unlock_shortcut,
        open_node,
        open_node_module,
        disconnect_node,
        lock_vault,
        reset_connection,
        list_drive_mounts,
        bind_drive_workspace,
        unlink_drive_workspace,
        plan_drive_sync,
        execute_drive_sync,
        mirror_drive_workspace,
        is_mobile,
        create_module_shortcut,
        take_mobile_shortcut,
        show_home,
        navigate_back,
        hide_to_tray,
    ];
    builder
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            modules::prepare(&data_dir);
            let state = AppState::new(&data_dir).map_err(|error| error.to_string())?;
            app.manage(state);
            app.manage(passphrase_prompt::PassphrasePrompter::default());
            modules::setup(app.handle(), &data_dir);
            #[cfg(not(mobile))]
            {
                let tray_available = window_chrome::install_tray(app).is_ok();
                app.state::<AppState>().set_tray_available(tray_available);
                let app_handle = app.handle().clone();
                let window = app
                    .get_window("main")
                    .ok_or_else(|| "main window is missing".to_owned())?;
                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        if app_handle.state::<AppState>().tray_available() {
                            api.prevent_close();
                            if let Some(window) = app_handle.get_window("main") {
                                let _ = window.hide();
                            }
                        }
                    }
                    tauri::WindowEvent::Resized(size) => {
                        window_chrome::resize_content_webviews(&app_handle, *size);
                    }
                    tauri::WindowEvent::ScaleFactorChanged { new_inner_size, .. } => {
                        window_chrome::resize_content_webviews(&app_handle, *new_inner_size);
                    }
                    _ => {}
                });
            }
            Ok(())
        })
        .invoke_handler(move |invoke| modules::route(invoke, core))
        .run(tauri::generate_context!())
        .expect("Netsanctum Client runtime failed");
}
