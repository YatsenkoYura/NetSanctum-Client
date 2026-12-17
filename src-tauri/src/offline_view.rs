use cookie::SameSite;
use tauri::{AppHandle, Manager, WebviewBuilder, WebviewUrl, webview::Cookie};

use crate::error::{AppError, AppResult};
use crate::offline_gateway::{OfflineAccess, SESSION_COOKIE};
use crate::state::AppState;

const OFFLINE_WEBVIEW_LABEL: &str = "offline";
const HOME_NAVIGATION_HOST: &str = "desktop.invalid";

/// Open an already-activated NSP2 container in the isolated offline webview.
/// The caller owns the gateway session; this function only installs the
/// capability cookie and shows the encrypted-at-rest container's root page.
pub async fn open_access(app: &AppHandle, access: OfflineAccess) -> AppResult<()> {
    let root_url = access.root_url.clone();
    if !root_url.starts_with('/') || root_url.starts_with("//") || root_url.contains('#') {
        return Err(AppError::InvalidPackage("invalid offline root URL".into()));
    }
    let target = format!("{}{}", access.origin, root_url)
        .parse()
        .map_err(|error: url::ParseError| AppError::Internal(error.to_string()))?;
    let allowed_origin = access.origin.clone();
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
          chrome.append(button("←", "Назад", () => action("back")));
          chrome.append(button("NC", "Client Home", () => action("home")));
          chrome.append(button("LOCK", "Забыть ключи sealed-пакетов", () => action("lock-sealed")));
          const label = document.createElement("div");
          label.className = "nsd-label";
          label.textContent = "OFFLINE PACKAGE";
          chrome.append(label);
          const drag = document.createElement("div");
          drag.className = "nsd-drag";
          drag.addEventListener("mousedown", (event) => { if (event.button === 0) action("drag"); });
          drag.addEventListener("dblclick", () => action("maximize"));
          chrome.append(drag);
          const controls = document.createElement("div");
          controls.className = "nsd-controls";
          controls.append(button("−", "Свернуть", () => action("minimize")));
          controls.append(button("□", "Развернуть", () => action("maximize")));
          controls.append(button("×", "Скрыть в tray", () => action("hide"), "nsd-close"));
          chrome.append(controls);
          document.body.prepend(chrome);
        }, { once: true });
      })();
    "#
    .replace("__THEME__", &theme_json);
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
    let offline_webview = main_window
        .add_child(
            builder,
            tauri::LogicalPosition::new(0, 0),
            tauri::LogicalSize::new(1, 1),
        )
        .map_err(|error| AppError::Internal(error.to_string()))?;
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
