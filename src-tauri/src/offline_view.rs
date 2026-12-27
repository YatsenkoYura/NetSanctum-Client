use cookie::SameSite;
use std::sync::Arc;
use tauri::{AppHandle, Manager, WebviewBuilder, WebviewUrl, webview::Cookie};

use crate::error::{AppError, AppResult};
use crate::modules::installed::View;
use crate::modules::installed::grants::Grants;
use crate::modules::installed::permissions::Permission;
use crate::offline_gateway::{OfflineAccess, SESSION_COOKIE};
use crate::state::AppState;

const PACKAGE_WEBVIEW_LABEL: &str = "offline";
static NEXT_COOKIE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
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

/// The client's own page may use the microphone: to speak out loud on another
/// device, see `modules/devices`. The other systems ask the person themselves.
#[cfg(target_os = "linux")]
pub fn allow_microphone(shell: &tauri::Webview) -> AppResult<()> {
    shell
        .with_webview(|platform| {
            use webkit2gtk::{SettingsExt, WebViewExt};
            if let Some(settings) = WebViewExt::settings(&platform.inner()) {
                settings.set_enable_media_stream(true);
            }
        })
        .map_err(|error| AppError::Internal(error.to_string()))?;
    let devices = Devices {
        microphone: true,
        ..Devices::default()
    };
    answer_devices(shell, devices)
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
    title: &str,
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
    // A module has a tab of its own; packages share one, as one is open at a time.
    let webview_label = match view {
        View::Module { .. } => crate::window_chrome::module_label(module_id),
        View::Package => PACKAGE_WEBVIEW_LABEL.to_owned(),
    };
    if let Some(existing) = app.get_webview(&webview_label) {
        existing
            .close()
            .map_err(|error| AppError::Internal(error.to_string()))?;
    }
    let navigation_app = app.clone();
    let theme = crate::theme::ThemeStore::new(app.state::<AppState>().data_dir()).load();
    let theme_json =
        serde_json::to_string(&theme).map_err(|error| AppError::Internal(error.to_string()))?;
    // The shell's strip is the header now: the page keeps the theme and the keys.
    let initialization_script = r#"
      (() => {
        __TAB_KEYS__
        addEventListener("DOMContentLoaded", () => {
          // Wear the theme the node last had, not the one saved with the package.
          const theme = __THEME__;
          const root = document.documentElement;
          if (theme.id) root.setAttribute("data-theme", theme.id);
          for (const [name, value] of Object.entries(theme.vars)) root.style.setProperty(name, value);
          const serverNav = document.querySelector("body > nav");
          if (serverNav) serverNav.style.display = "none";
        }, { once: true });
      })();
    "#
    .replace("__TAB_KEYS__", crate::window_chrome::TAB_KEYS_SCRIPT)
    .replace("__THEME__", &theme_json);
    let from = webview_label.clone();
    let builder = WebviewBuilder::new(
        &webview_label,
        WebviewUrl::External("about:blank".parse().expect("valid static URL")),
    )
    .incognito(true)
    .initialization_script(&initialization_script)
    .on_navigation(move |url| {
        if url.host_str() == Some(HOME_NAVIGATION_HOST) {
            let action = (url.path() == "/chrome-action")
                .then(|| {
                    url.query_pairs()
                        .find_map(|(key, value)| (key == "action").then(|| value.into_owned()))
                })
                .flatten()
                .unwrap_or_else(|| "home".to_owned());
            crate::window_chrome::chrome_action_later(&navigation_app, action, Some(from.clone()));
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
    // Cookies tell neither ports nor, on Windows, private views apart: each
    // opening names its own (see `offline_gateway::is_session_cookie`).
    let cookie_name = format!(
        "{SESSION_COOKIE}_t{}",
        NEXT_COOKIE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let cookie = Cookie::build((cookie_name, access.token))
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
    let (kind, ends_when_left) = match view {
        View::Module {
            microphone,
            camera,
            location,
            ..
        } => (
            crate::window_chrome::Kind::Module(module_id.to_owned()),
            microphone || camera || location,
        ),
        View::Package => (crate::window_chrome::Kind::Package, false),
    };
    crate::window_chrome::add(app, &webview_label, kind, title, ends_when_left)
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
