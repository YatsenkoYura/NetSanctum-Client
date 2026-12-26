use cookie::SameSite;
use std::sync::Arc;
use tauri::{AppHandle, Manager, WebviewBuilder, WebviewUrl, webview::Cookie};

use crate::error::{AppError, AppResult};
use crate::modules::installed::View;
use crate::modules::installed::grants::Grants;
use crate::modules::installed::permissions::Permission;
use crate::offline_gateway::{OfflineAccess, SESSION_COOKIE};
use crate::state::AppState;

const OFFLINE_WEBVIEW_LABEL: &str = "offline";
const HOME_NAVIGATION_HOST: &str = "desktop.invalid";

/// Turn off in the engine what an installed module must not have. Its page
/// loads only after this.
#[cfg(target_os = "linux")]
pub(crate) fn restrict(webview: &tauri::Webview, devices: Devices) -> AppResult<()> {
    let media = devices.microphone || devices.camera;
    webview
        .with_webview(move |platform| {
            use webkit2gtk::{SettingsExt, WebViewExt};
            let view = platform.inner();
            if let Some(settings) = WebViewExt::settings(&view) {
                settings.set_enable_media_stream(media);
                settings.set_enable_webrtc(false);
                settings.set_enable_dns_prefetching(false);
                settings.set_enable_html5_local_storage(false);
                settings.set_enable_html5_database(false);
            }
        })
        .map_err(|error| AppError::Internal(error.to_string()))?;
    answer_devices(webview, devices)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn restrict(webview: &tauri::Webview, devices: Devices) -> AppResult<()> {
    answer_devices(webview, devices)
}

/// Called with what a page was given.
pub type Used = Box<dyn Fn(&[Permission]) + Send>;

/// The devices a view may use. None by default.
#[derive(Default)]
pub struct Devices {
    pub microphone: bool,
    pub camera: bool,
    pub location: bool,
    pub used: Option<Used>,
}

impl Devices {
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    fn allowed(&self) -> Vec<Permission> {
        [
            (self.microphone, Permission::Microphone),
            (self.camera, Permission::Camera),
            (self.location, Permission::Location),
        ]
        .into_iter()
        .filter_map(|(allowed, permission)| allowed.then_some(permission))
        .collect()
    }
}

/// Answer no to what is not allowed: a request for the camera and the
/// microphone together is refused whole unless both are. Windows and macOS ask
/// the person themselves.
pub fn answer_devices(webview: &tauri::Webview, devices: Devices) -> AppResult<()> {
    #[cfg(target_os = "linux")]
    webview
        .with_webview(move |platform| {
            use webkit2gtk::glib::prelude::Cast;
            use webkit2gtk::{
                GeolocationPermissionRequest, PermissionRequestExt, UserMediaPermissionRequest,
                UserMediaPermissionRequestExt, WebViewExt,
            };
            platform
                .inner()
                .connect_permission_request(move |_, request| {
                    let given =
                        if let Some(media) = request.downcast_ref::<UserMediaPermissionRequest>() {
                            let (audio, video) =
                                (media.is_for_audio_device(), media.is_for_video_device());
                            let allowed = (audio || video)
                                && (!audio || devices.microphone)
                                && (!video || devices.camera);
                            let mut given = Vec::new();
                            if audio {
                                given.push(Permission::Microphone);
                            }
                            if video {
                                given.push(Permission::Camera);
                            }
                            allowed.then_some(given)
                        } else if request
                            .downcast_ref::<GeolocationPermissionRequest>()
                            .is_some()
                        {
                            devices.location.then(|| vec![Permission::Location])
                        } else {
                            None
                        };
                    match given {
                        Some(given) => {
                            if let Some(used) = &devices.used {
                                used(&given);
                            }
                            request.allow();
                        }
                        None => request.deny(),
                    }
                    true
                });
        })
        .map_err(|error| AppError::Internal(error.to_string()))?;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = webview;
        // There is no telling when: count it from the opening.
        let allowed = devices.allowed();
        if let Some(used) = &devices.used
            && !allowed.is_empty()
        {
            used(&allowed);
        }
    }
    Ok(())
}

/// Open an already-activated NSP2 container in the isolated offline webview.
/// The caller owns the gateway session; this function only installs the
/// capability cookie and shows the encrypted-at-rest container's root page.
pub async fn open_access(
    app: &AppHandle,
    access: OfflineAccess,
    module_id: &str,
    label: &str,
    view: View,
) -> AppResult<()> {
    let restricted = view != View::Package;
    let root_url = access.root_url.clone();
    if !root_url.starts_with('/') || root_url.starts_with("//") || root_url.contains('#') {
        return Err(AppError::InvalidPackage("invalid offline root URL".into()));
    }
    let target = format!("{}{}", access.origin, root_url)
        .parse()
        .map_err(|error: url::ParseError| AppError::Internal(error.to_string()))?;
    let allowed_origin = access.origin.clone();
    // The content policy does not cover everything that opens a connection
    // (`<link rel="preconnect">`). With the module's own address as the proxy,
    // the view has nowhere else to connect to. Android does the same.
    #[cfg(target_os = "linux")]
    let own_address: tauri::Url = access
        .origin
        .parse()
        .map_err(|error: url::ParseError| AppError::Internal(error.to_string()))?;
    let main_window = app
        .get_window("main")
        .ok_or_else(|| AppError::Internal("главное окно не найдено".into()))?;
    if let Some(existing) = app.get_webview(OFFLINE_WEBVIEW_LABEL) {
        existing
            .close()
            .map_err(|error| AppError::Internal(error.to_string()))?;
    }
    let navigation_app = app.clone();
    let theme = crate::theme::ThemeStore::new(app.state::<AppState>().data_dir()).load();
    let theme_json =
        serde_json::to_string(&theme).map_err(|error| AppError::Internal(error.to_string()))?;
    let label_json =
        serde_json::to_string(label).map_err(|error| AppError::Internal(error.to_string()))?;
    let initialization_script = r#"
      (() => {
        addEventListener("DOMContentLoaded", () => {
          // Wear the theme the node last had, not the one saved with the package.
          const theme = __THEME__;
          const root = document.documentElement;
          if (theme.id) root.setAttribute("data-theme", theme.id);
          for (const [name, value] of Object.entries(theme.vars)) root.style.setProperty(name, value);
          const serverNav = document.querySelector("body > nav");
          if (serverNav) serverNav.style.display = "none";
          const style = document.createElement("style");
          style.textContent = `
            #netsanctum-desktop-chrome { height:40px;display:flex;align-items:stretch;position:sticky;top:0;z-index:2147483647;border-bottom:1px solid rgb(var(--ns-zinc-800, 31 52 49));background:rgb(var(--ns-zinc-950, 5 8 7));color:rgb(var(--ns-zinc-500, 116 130 127));font:700 var(--ns-text-9, 9px)/1 var(--ns-font-system-mono, ui-monospace, monospace);letter-spacing:calc(.09em * var(--ns-tracking-scale, 1));user-select:none }
            #netsanctum-desktop-chrome button { min-width:40px;padding:0 11px;border:0;border-right:1px solid rgb(var(--ns-zinc-800, 22 40 37));background:transparent;color:rgb(var(--ns-zinc-500, 119 133 130));font:inherit;text-transform:var(--ns-uppercase, uppercase);cursor:pointer;box-shadow:none }
            #netsanctum-desktop-chrome button:hover { color:rgb(var(--ns-teal-400, 45 212 191));background:rgb(var(--ns-zinc-900, 13 28 25)) }
            #netsanctum-desktop-chrome .nsd-label { display:flex;align-items:center;padding:0 14px;border-right:1px solid rgb(var(--ns-zinc-800, 22 40 37));color:rgb(var(--ns-teal-400, 45 212 191));letter-spacing:calc(.14em * var(--ns-tracking-scale, 1)) }
            #netsanctum-desktop-chrome .nsd-drag { flex:1 }
            #netsanctum-desktop-chrome .nsd-controls { display:flex }
            #netsanctum-desktop-chrome .nsd-controls button { border-right:0;border-left:1px solid rgb(var(--ns-zinc-800, 22 40 37)) }
            #netsanctum-desktop-chrome .nsd-close:hover { color:#fb7185;background:#211011 }
            :fullscreen #netsanctum-desktop-chrome, :-webkit-full-screen #netsanctum-desktop-chrome, :fullscreen ~ #netsanctum-desktop-chrome { display:none !important }
          `;
          document.head.appendChild(style);
          const chrome = document.createElement("div");
          chrome.id = "netsanctum-desktop-chrome";
          const action = (name) => location.href = `https://desktop.invalid/chrome-action?action=${encodeURIComponent(name)}`;
          const button = (text, title, callback, className = "") => {
            const element = document.createElement("button");
            element.type = "button";
            element.textContent = text;
            element.title = title;
            element.className = className;
            element.addEventListener("click", callback);
            return element;
          };
          chrome.append(button("←", "__TIP_BACK__", () => action("back")));
          chrome.append(button("NC", "Client Home", () => action("home")));
          if (__LOCKABLE__) chrome.append(button("LOCK", "__TIP_FORGET__", () => action("lock-sealed")));
          const label = document.createElement("div");
          label.className = "nsd-label";
          label.textContent = __LABEL__;
          chrome.append(label);
          const drag = document.createElement("div");
          drag.className = "nsd-drag";
          drag.addEventListener("mousedown", (event) => { if (event.button === 0) action("drag"); });
          drag.addEventListener("dblclick", () => action("maximize"));
          chrome.append(drag);
          const controls = document.createElement("div");
          controls.className = "nsd-controls";
          controls.append(button("−", "__TIP_MINIMIZE__", () => action("minimize")));
          controls.append(button("□", "__TIP_MAXIMIZE__", () => action("maximize")));
          controls.append(button("×", "__TIP_HIDE__", () => action("hide"), "nsd-close"));
          chrome.append(controls);
          document.body.prepend(chrome);
        }, { once: true });
      })();
    "#
    .replace("__LOCKABLE__", if restricted { "false" } else { "true" })
    .replace("__THEME__", &theme_json)
    .replace("__TIP_BACK__", crate::i18n::tr("Назад", "Back"))
    .replace("__TIP_MINIMIZE__", crate::i18n::tr("Свернуть", "Minimize"))
    .replace("__TIP_MAXIMIZE__", crate::i18n::tr("Развернуть", "Maximize"))
    .replace("__TIP_HIDE__", crate::i18n::tr("Скрыть в tray", "Hide to tray"))
    .replace("__TIP_FORGET__", crate::i18n::tr("Забыть ключи sealed-пакетов", "Forget the keys of sealed packages"))
    // Last: the label is the only text that came from a package.
    .replace("__LABEL__", &label_json);
    let builder = WebviewBuilder::new(
        OFFLINE_WEBVIEW_LABEL,
        WebviewUrl::External("about:blank".parse().expect("valid static URL")),
    )
    .incognito(true)
    .initialization_script(&initialization_script)
    .on_navigation(move |url| {
        if url.host_str() == Some(HOME_NAVIGATION_HOST) {
            if url.path() == "/chrome-action"
                && let Some(action) = url
                    .query_pairs()
                    .find_map(|(key, value)| (key == "action").then(|| value.into_owned()))
            {
                crate::window_chrome::handle_chrome_action(&navigation_app, &action);
            } else {
                crate::window_chrome::show_home(&navigation_app);
            }
            return false;
        }
        url.as_str() == "about:blank" || url.origin().ascii_serialization() == allowed_origin
    });
    let builder = if restricted {
        // The page's own policy says the same; this holds without it.
        builder
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .on_download(|_, _| false)
    } else {
        builder
    };
    #[cfg(target_os = "linux")]
    let builder = if restricted {
        builder.proxy_url(own_address)
    } else {
        builder
    };
    let offline_webview = main_window
        .add_child(
            builder,
            tauri::LogicalPosition::new(0, 0),
            tauri::LogicalSize::new(1, 1),
        )
        .map_err(|error| AppError::Internal(error.to_string()))?;
    if restricted {
        let devices = match view {
            View::Module {
                microphone,
                camera,
                location,
                ..
            } => {
                let (app, id) = (app.clone(), module_id.to_owned());
                Devices {
                    microphone,
                    camera,
                    location,
                    used: Some(Box::new(move |given: &[Permission]| {
                        app.state::<Arc<Grants>>().used(&id, given);
                    })),
                }
            }
            View::Package => Devices::default(),
        };
        restrict(&offline_webview, devices)?;
    }
    let cookie = Cookie::build((SESSION_COOKIE, access.token))
        .domain("127.0.0.1")
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .build();
    offline_webview
        .set_cookie(cookie)
        .map_err(|error| AppError::Internal(error.to_string()))?;
    offline_webview
        .navigate(target)
        .map_err(|error| AppError::Internal(error.to_string()))?;
    if let Some(node) = app.get_webview("node") {
        let _ = node.hide();
    }
    crate::window_chrome::show_content(app, crate::state::ActiveView::Offline)?;
    Ok(())
}

/// The hidden copy of a module (`background`): a view of its own that is never
/// shown, with no device, no new window, no download and, on Linux, its own
/// address as the proxy, like the page on the screen.
pub fn open_background(app: &AppHandle, label: &str, access: OfflineAccess) -> AppResult<()> {
    fn internal(error: impl std::fmt::Display) -> AppError {
        AppError::Internal(error.to_string())
    }
    let root_url = access.root_url.clone();
    if !root_url.starts_with('/') || root_url.starts_with("//") || root_url.contains('#') {
        return Err(AppError::InvalidPackage("invalid offline root URL".into()));
    }
    let target = format!("{}{}", access.origin, root_url)
        .parse::<tauri::Url>()
        .map_err(internal)?;
    let allowed_origin = access.origin.clone();
    let main_window = app
        .get_window("main")
        .ok_or_else(|| AppError::Internal("главное окно не найдено".into()))?;
    if let Some(existing) = app.get_webview(label) {
        existing.close().map_err(internal)?;
    }
    let builder = WebviewBuilder::new(
        label,
        WebviewUrl::External("about:blank".parse().expect("valid static URL")),
    )
    .incognito(true)
    .on_navigation(move |url| {
        url.as_str() == "about:blank" || url.origin().ascii_serialization() == allowed_origin
    })
    .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
    .on_download(|_, _| false);
    #[cfg(target_os = "linux")]
    let builder = builder.proxy_url(access.origin.parse::<tauri::Url>().map_err(internal)?);
    let view = main_window
        .add_child(
            builder,
            tauri::LogicalPosition::new(0, 0),
            tauri::LogicalSize::new(1, 1),
        )
        .map_err(internal)?;
    view.hide().map_err(internal)?;
    restrict(&view, Devices::default())?;
    // Not the cookie of the page on the screen, which it would replace.
    let cookie = Cookie::build((crate::offline_gateway::BACKGROUND_COOKIE, access.token))
        .domain("127.0.0.1")
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .build();
    view.set_cookie(cookie).map_err(internal)?;
    view.navigate(target).map_err(internal)
}
