use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Manager, Runtime,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

use crate::modules::installed::View;
use crate::{
    error::{AppError, AppResult},
    state::AppState,
};

struct MobileNodePlugin<R: Runtime>(PluginHandle<R>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenNodePayload<'a> {
    node_url: &'a str,
    node_origin: &'a str,
    module_id: &'a str,
    module_title: &'a str,
    module_path: &'a str,
    cookie_name: &'a str,
    cookie_value: &'a str,
    /// The theme an offline package is shown in; empty for the live node.
    theme_id: &'a str,
    theme_vars: String,
    /// An installed module: the view gives it nothing beyond its own pages.
    restricted: bool,
    /// It may open web pages, so its own page is not held to the client's
    /// address.
    web: bool,
    microphone: bool,
    camera: bool,
    location: bool,
    /// A tab of its own even if one with the same page is open.
    new_tab: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadNotificationPayload<'a> {
    status: &'a str,
    progress: f64,
    message: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateShortcutPayload<'a> {
    node_origin: &'a str,
    module_id: &'a str,
    module_title: &'a str,
    module_path: &'a str,
    name: &'a str,
    icon_text: &'a str,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutTarget {
    pub node_origin: String,
    pub module_id: String,
    pub module_title: String,
    pub module_path: String,
}

#[derive(Serialize)]
struct VaultKeyPayload<'a> {
    value: &'a str,
}

#[derive(Deserialize)]
struct VaultKeyResponse {
    value: String,
}

#[derive(Serialize)]
struct LanguagePayload<'a> {
    language: &'a str,
}

/// The menus, notices and notifications of the native side.
pub fn set_language<R: Runtime>(app: &AppHandle<R>, language: &str) -> AppResult<()> {
    let plugin = app.state::<MobileNodePlugin<R>>();
    plugin
        .0
        .run_mobile_plugin::<()>("setLanguage", LanguagePayload { language })
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("mobile-node")
        .setup(|app, api| {
            let handle = api.register_android_plugin("dev.netsanctum.desktop", "NodeViewPlugin")?;
            app.manage(MobileNodePlugin(handle));
            Ok(())
        })
        .build()
}

pub fn open<R: Runtime>(app: &AppHandle<R>, state: &AppState) -> AppResult<()> {
    open_path(app, state, None, false)
}

pub fn open_path<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    module_path: Option<&str>,
    new_tab: bool,
) -> AppResult<()> {
    let session = state.node_view_session()?;
    if session.cookie_value.is_empty() {
        return Err(AppError::SessionMissing);
    }
    let target = match module_path {
        Some(path) => {
            if !path.starts_with('/') || path.starts_with("//") || path.contains('#') {
                return Err(AppError::InvalidPackage("invalid module path".into()));
            }
            let target = session
                .node_url
                .join(path)
                .map_err(|error| AppError::InvalidNodeUrl(error.to_string()))?;
            if target.origin() != session.node_url.origin() {
                return Err(AppError::InvalidNodeUrl(
                    "module path leaves the node origin".into(),
                ));
            }
            target.to_string()
        }
        None => session.node_url.to_string(),
    };
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin::<()>(
            "open",
            OpenNodePayload {
                node_url: &target,
                node_origin: session.node_url.as_str(),
                module_id: "",
                module_title: "",
                module_path: module_path.unwrap_or(""),
                cookie_name: "access_token",
                cookie_value: session.cookie_value.as_str(),
                theme_id: "",
                theme_vars: String::new(),
                restricted: false,
                web: false,
                microphone: false,
                camera: false,
                location: false,
                new_tab,
            },
        )
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn open_offline<R: Runtime>(
    app: &AppHandle<R>,
    url: &str,
    node_origin: &str,
    module_id: &str,
    module_title: &str,
    module_path: &str,
    cookie_value: &str,
    view: View,
    theme: &crate::theme::Theme,
) -> AppResult<()> {
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin::<()>(
            "open",
            OpenNodePayload {
                node_url: url,
                node_origin,
                module_id,
                module_title,
                module_path,
                cookie_name: crate::offline_gateway::SESSION_COOKIE,
                cookie_value,
                theme_id: &theme.id,
                theme_vars: serde_json::to_string(&theme.vars)
                    .map_err(|error| AppError::Internal(error.to_string()))?,
                restricted: view != View::Package,
                web: matches!(view, View::Module { web: true, .. }),
                microphone: matches!(
                    view,
                    View::Module {
                        microphone: true,
                        ..
                    }
                ),
                camera: matches!(view, View::Module { camera: true, .. }),
                location: matches!(view, View::Module { location: true, .. }),
                new_tab: false,
            },
        )
        .map_err(|error| AppError::Internal(error.to_string()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebPayload {
    /// The installed module whose tabs these are.
    module: String,
    /// `modules::installed::web::Command` in JSON; empty only asks for the tabs.
    command: String,
    max_tabs: usize,
    /// A removed module, whose sites are to be forgotten.
    forget: String,
    /// Where files from the sites go; empty when they are refused.
    downloads: String,
}

/// Carry out a command of the web window and return its tabs.
pub async fn web<R: Runtime>(
    app: &AppHandle<R>,
    module: &str,
    command: Option<&crate::modules::installed::web::Command>,
    max_tabs: usize,
    forget: &str,
    downloads: String,
) -> AppResult<crate::modules::installed::web::Tabs> {
    let command = command
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| AppError::Internal(error.to_string()))?
        .unwrap_or_default();
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin_async(
            "web",
            WebPayload {
                module: module.to_owned(),
                command,
                max_tabs,
                forget: forget.to_owned(),
                downloads,
            },
        )
        .await
        .map_err(|error| AppError::Internal(error.to_string()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TabPayload<'a> {
    key: &'a str,
    prefix: &'a str,
    id: u32,
}

#[derive(Deserialize)]
struct Focused {
    focused: bool,
}

#[derive(Deserialize)]
struct ShownTab {
    shown: bool,
}

/// The tab of an installed module, for `module:<id>` keys.
pub fn module_tab(id: &str) -> String {
    format!("module:{id}")
}

/// Bring a tab to the front, by key or by number. False if there is none.
pub fn focus_tab<R: Runtime>(app: &AppHandle<R>, key: &str, id: u32) -> bool {
    let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() else {
        return false;
    };
    plugin
        .0
        .run_mobile_plugin::<Focused>(
            "focusTab",
            TabPayload {
                key,
                prefix: "",
                id,
            },
        )
        .is_ok_and(|answer| answer.focused)
}

/// Close the tab with this key, or every tab whose key starts with `prefix`.
pub fn close_tabs<R: Runtime>(app: &AppHandle<R>, key: &str, prefix: &str) {
    if let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() {
        let _ = plugin
            .0
            .run_mobile_plugin::<()>("closeTabs", TabPayload { key, prefix, id: 0 });
    }
}

/// Close a tab by the number the shell got.
pub fn close_tab_id<R: Runtime>(app: &AppHandle<R>, id: u32) {
    if let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() {
        let _ = plugin.0.run_mobile_plugin::<()>(
            "closeTabs",
            TabPayload {
                key: "",
                prefix: "",
                id,
            },
        );
    }
}

/// Whether the tab is in front of the person now.
pub fn tab_shown<R: Runtime>(app: &AppHandle<R>, key: &str) -> bool {
    let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() else {
        return false;
    };
    plugin
        .0
        .run_mobile_plugin::<ShownTab>(
            "isShown",
            TabPayload {
                key,
                prefix: "",
                id: 0,
            },
        )
        .is_ok_and(|answer| answer.shown)
}

pub fn show_tabs<R: Runtime>(app: &AppHandle<R>) -> AppResult<()> {
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin::<()>("showTabs", ())
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn notify_download<R: Runtime>(app: &AppHandle<R>, status: &str, progress: f64, message: &str) {
    let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() else {
        return;
    };
    let _ = plugin.0.run_mobile_plugin::<()>(
        "notifyDownload",
        DownloadNotificationPayload {
            status,
            progress,
            message,
        },
    );
}

pub fn create_shortcut<R: Runtime>(
    app: &AppHandle<R>,
    node_origin: &str,
    module_id: &str,
    module_title: &str,
    module_path: &str,
    name: &str,
    icon_text: &str,
) -> AppResult<()> {
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin::<()>(
            "createShortcut",
            CreateShortcutPayload {
                node_origin,
                module_id,
                module_title,
                module_path,
                name,
                icon_text,
            },
        )
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn take_shortcut<R: Runtime>(app: &AppHandle<R>) -> AppResult<Option<ShortcutTarget>> {
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin("takeShortcut", ())
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn new_vault_password() -> AppResult<zeroize::Zeroizing<String>> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| AppError::Internal(error.to_string()))?;
    Ok(zeroize::Zeroizing::new(
        bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
    ))
}

pub fn store_vault_password<R: Runtime>(app: &AppHandle<R>, password: &str) -> AppResult<()> {
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin::<()>("storeVaultKey", VaultKeyPayload { value: password })
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn load_vault_password<R: Runtime>(app: &AppHandle<R>) -> AppResult<Option<String>> {
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin::<Option<VaultKeyResponse>>("loadVaultKey", ())
        .map(|value| value.map(|value| value.value))
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn clear_vault_password<R: Runtime>(app: &AppHandle<R>) {
    if let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() {
        let _ = plugin.0.run_mobile_plugin::<()>("clearVaultKey", ());
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BackgroundPayload<'a> {
    id: &'a str,
    title: &'a str,
    url: &'a str,
    origin: &'a str,
    cookie_value: &'a str,
}

#[derive(Serialize)]
struct CloseBackgroundPayload<'a> {
    id: &'a str,
}

/// A hidden copy of an installed module (`background`), in a view of its own
/// that outlives the activity, with the service that keeps the process.
pub fn open_background<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    title: &str,
    access: &crate::offline_gateway::OfflineAccess,
) -> AppResult<()> {
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin::<()>(
            "openBackground",
            BackgroundPayload {
                id,
                title,
                url: &access.url,
                origin: &access.origin,
                cookie_value: &access.token,
            },
        )
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn close_background<R: Runtime>(app: &AppHandle<R>, id: &str) {
    if let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() {
        let _ = plugin
            .0
            .run_mobile_plugin::<()>("closeBackground", CloseBackgroundPayload { id });
    }
}

#[derive(Serialize)]
struct MulticastLockPayload {
    held: bool,
}

/// Who needs the lock now: the exchange (`"lan"`) and installed modules with
/// `lan`, by id. The lock itself is one for the app.
static MULTICAST_HOLDERS: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Without the lock the phone's Wi-Fi drops broadcasts before any app sees
/// them. Discovery still half-works then, so a failure is only logged. It is
/// let go when the last of the holders no longer needs it.
pub fn set_multicast_lock<R: Runtime>(app: &AppHandle<R>, holder: &str, held: bool) {
    let held = {
        let mut holders = MULTICAST_HOLDERS.lock().expect("multicast holders lock");
        if held {
            holders.insert(holder.to_owned());
        } else {
            holders.remove(holder);
        }
        !holders.is_empty()
    };
    if let Some(plugin) = app.try_state::<MobileNodePlugin<R>>()
        && let Err(error) = plugin
            .0
            .run_mobile_plugin::<()>("setMulticastLock", MulticastLockPayload { held })
    {
        eprintln!("multicast lock: {error}");
    }
}

#[derive(Deserialize)]
struct DeviceFile {
    path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveNspPayload<'a> {
    path: &'a str,
    file_name: &'a str,
}

#[derive(Deserialize)]
struct SavedLocation {
    location: String,
}

/// Show the system file picker and return a private copy of the chosen file,
/// or `None` when the user dismissed the picker.
pub async fn pick_nsp_file<R: Runtime>(
    app: &AppHandle<R>,
) -> AppResult<Option<std::path::PathBuf>> {
    let picked: Option<DeviceFile> = app
        .state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin_async("pickNspFile", ())
        .await
        .map_err(|error| AppError::Storage(error.to_string()))?;
    Ok(picked.map(|file| std::path::PathBuf::from(file.path)))
}

/// The private copy of an `.nsp` another app asked us to open, handed out once.
pub fn take_incoming_nsp<R: Runtime>(app: &AppHandle<R>) -> AppResult<Option<std::path::PathBuf>> {
    let taken: Option<DeviceFile> = app
        .state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin("takeIncomingNsp", ())
        .map_err(|error| AppError::Internal(error.to_string()))?;
    Ok(taken.map(|file| std::path::PathBuf::from(file.path)))
}

/// Publish a file from app storage to Download/NetSanctum (or, on Android 9
/// and older, wherever the user saves it). `None` means the user cancelled.
pub async fn save_nsp_to_device<R: Runtime>(
    app: &AppHandle<R>,
    path: &std::path::Path,
    file_name: &str,
) -> AppResult<Option<String>> {
    let path = path.to_string_lossy();
    let saved: Option<SavedLocation> = app
        .state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin_async(
            "saveNspToDevice",
            SaveNspPayload {
                path: &path,
                file_name,
            },
        )
        .await
        .map_err(|error| AppError::Storage(error.to_string()))?;
    Ok(saved.map(|saved| saved.location))
}

#[derive(Deserialize)]
struct PickedFiles {
    files: Vec<PickedFile>,
}

/// A document from the picker: an open descriptor this process now owns, or,
/// when the provider cannot tell its size, a private copy in the cache.
#[derive(Deserialize)]
struct PickedFile {
    name: String,
    size: i64,
    fd: Option<i32>,
    path: Option<String>,
}

/// Let the user pick any number of documents to send over the LAN. Nothing is
/// copied when the provider gives an ordinary file: its descriptor is read as
/// is. An empty list means the picker was dismissed.
pub async fn pick_files<R: Runtime>(
    app: &AppHandle<R>,
) -> AppResult<Vec<crate::modules::lan::files::Outgoing>> {
    use crate::modules::lan::files::{Entry, Outgoing, Source, clean_component, unique};
    use std::os::fd::FromRawFd;

    let picked: Option<PickedFiles> = app
        .state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin_async("pickFiles", ())
        .await
        .map_err(|error| AppError::Storage(error.to_string()))?;
    let Some(picked) = picked else {
        return Ok(Vec::new());
    };
    // Take ownership of every descriptor first, so each is closed on any way out.
    let mut out = Vec::new();
    let mut taken = std::collections::HashSet::new();
    for file in picked.files {
        let source = match (file.fd, file.path) {
            // SAFETY: the plugin detached this descriptor for us and keeps no copy.
            (Some(fd), _) if fd >= 0 => Source::Open(unsafe { std::fs::File::from_raw_fd(fd) }),
            (_, Some(path)) => Source::Temporary(tempfile::TempPath::from_path(path)),
            _ => continue,
        };
        let size = match &source {
            Source::Open(open) => open
                .metadata()
                .map(|meta| meta.len())
                .unwrap_or(file.size.max(0) as u64),
            _ => file.size.max(0) as u64,
        };
        let name = unique(&clean_component(&file.name), |candidate| {
            !taken.contains(candidate)
        });
        taken.insert(name.clone());
        out.push(Outgoing {
            entry: Entry { path: name, size },
            source: Some(source),
        });
    }
    if out.len() > crate::modules::lan::files::MAX_FILES {
        return Err(AppError::Internal(format!(
            "За раз можно передать не больше {} файлов",
            crate::modules::lan::files::MAX_FILES
        )));
    }
    Ok(out)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PublishFilePayload<'a> {
    path: &'a str,
    relative_path: &'a str,
}

/// Put one received file into Download/NetSanctum/<its folders>. Blocks until
/// it is written; returns where it went.
pub fn publish_received_file<R: Runtime>(
    app: &AppHandle<R>,
    path: &std::path::Path,
    relative_path: &str,
) -> AppResult<String> {
    let path = path.to_string_lossy();
    let saved: SavedLocation = app
        .state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin(
            "publishReceivedFile",
            PublishFilePayload {
                path: &path,
                relative_path,
            },
        )
        .map_err(|error| AppError::Storage(error.to_string()))?;
    Ok(saved.location)
}

#[derive(Serialize)]
struct HoldDevicesPayload {
    held: bool,
    stopped: Option<tauri::ipc::Channel<serde_json::Value>>,
}

/// The service that keeps the process and the Wi-Fi awake for `devices`.
/// `stopped` runs when the person ends it from the notification.
pub fn hold_devices<R: Runtime>(
    app: &AppHandle<R>,
    held: bool,
    stopped: impl Fn() + Clone + Send + Sync + 'static,
) {
    let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() else {
        return;
    };
    let stopped = held.then(|| {
        tauri::ipc::Channel::new(move |_| {
            // Called on Android's main thread, which the work itself waits for.
            let stopped = stopped.clone();
            std::thread::spawn(move || stopped());
            Ok(())
        })
    });
    if let Err(error) = plugin
        .0
        .run_mobile_plugin::<()>("holdDevices", HoldDevicesPayload { held, stopped })
    {
        eprintln!("devices service: {error}");
    }
}

fn ask_device<R: Runtime, T: serde::de::DeserializeOwned>(
    app: &AppHandle<R>,
    command: &str,
    payload: impl Serialize,
) -> AppResult<T> {
    app.state::<MobileNodePlugin<R>>()
        .0
        .run_mobile_plugin(command, payload)
        .map_err(|error| AppError::Internal(error.to_string()))
}

pub fn device_info<R: Runtime>(app: &AppHandle<R>) -> AppResult<crate::modules::devices::Info> {
    ask_device(app, "deviceInfo", ())
}

pub fn device_media<R: Runtime>(
    app: &AppHandle<R>,
) -> AppResult<Option<crate::modules::devices::Media>> {
    ask_device(app, "deviceMedia", ()).map(Some)
}

pub fn device_media_command<R: Runtime>(
    app: &AppHandle<R>,
    command: crate::modules::devices::MediaCommand,
) -> AppResult<()> {
    ask_device::<_, serde_json::Value>(app, "deviceMediaCommand", command).map(drop)
}

#[derive(Serialize)]
struct DeviceSettingsPayload<'a> {
    open: Option<&'a str>,
}

pub fn device_settings<R: Runtime>(
    app: &AppHandle<R>,
    open: Option<&str>,
) -> AppResult<crate::modules::devices::Needs> {
    ask_device(app, "deviceSettings", DeviceSettingsPayload { open })
}

#[derive(Deserialize)]
struct DeviceTabs {
    tabs: Vec<crate::modules::devices::Tab>,
}

#[derive(Serialize)]
struct DeviceTabPayload<'a> {
    id: u32,
    command: Option<crate::modules::devices::TabCommand>,
    script: &'a str,
    viewer: &'a str,
}

#[derive(Deserialize)]
struct ScriptValue {
    /// JSON, as the engine gives it.
    value: String,
}

pub fn device_tabs<R: Runtime>(app: &AppHandle<R>) -> AppResult<Vec<crate::modules::devices::Tab>> {
    ask_device::<_, DeviceTabs>(app, "deviceTabs", ()).map(|answer| answer.tabs)
}

pub fn device_tab_command<R: Runtime>(
    app: &AppHandle<R>,
    id: u32,
    command: crate::modules::devices::TabCommand,
) -> AppResult<()> {
    let payload = DeviceTabPayload {
        id,
        command: Some(command),
        script: "",
        viewer: "",
    };
    ask_device::<_, serde_json::Value>(app, "deviceTabCommand", payload).map(drop)
}

/// The value of `script` in the page of a tab.
pub fn device_tab_run<R: Runtime>(
    app: &AppHandle<R>,
    id: u32,
    script: &str,
    viewer: &str,
) -> AppResult<serde_json::Value> {
    let payload = DeviceTabPayload {
        id,
        command: None,
        script,
        viewer,
    };
    let answer: ScriptValue = ask_device(app, "deviceTabRun", payload)?;
    serde_json::from_str(&answer.value).map_err(|error| AppError::Internal(error.to_string()))
}

/// Which of the two some device is allowed; the plugin keeps them ready.
pub fn hold_senses<R: Runtime>(app: &AppHandle<R>, wanted: crate::modules::devices::Senses) {
    let Some(plugin) = app.try_state::<MobileNodePlugin<R>>() else {
        return;
    };
    if let Err(error) = plugin.0.run_mobile_plugin::<()>("holdSenses", wanted) {
        eprintln!("device senses: {error}");
    }
}

pub fn device_senses<R: Runtime>(app: &AppHandle<R>) -> AppResult<crate::modules::devices::Senses> {
    ask_device(app, "deviceSenses", ())
}

#[derive(Serialize)]
struct DeviceSensePayload<'a> {
    #[serde(flatten)]
    question: crate::modules::devices::Sense,
    viewer: &'a str,
}

pub fn device_sense<R: Runtime>(
    app: &AppHandle<R>,
    question: crate::modules::devices::Sense,
    viewer: &str,
) -> AppResult<serde_json::Value> {
    ask_device(app, "deviceSense", DeviceSensePayload { question, viewer })
}

#[derive(Serialize)]
struct DeviceVoicePayload<'a> {
    #[serde(flatten)]
    voice: crate::modules::devices::Voice,
    viewer: &'a str,
}

pub fn device_voice<R: Runtime>(
    app: &AppHandle<R>,
    voice: crate::modules::devices::Voice,
    viewer: &str,
) -> AppResult<()> {
    ask_device::<_, serde_json::Value>(app, "deviceVoice", DeviceVoicePayload { voice, viewer })
        .map(drop)
}
