use cookie::SameSite;
use tauri::{AppHandle, Emitter, Manager, WebviewBuilder, WebviewUrl, webview::Cookie};

use crate::error::{AppError, AppResult};
use crate::state::{AppState, NodeViewSession};

const HOME_NAVIGATION_HOST: &str = "desktop.invalid";

/// Show the node: its tab if one is open, at `path` if given, or a new tab.
pub fn open(app: &AppHandle, state: &AppState, path: Option<&str>, new_tab: bool) -> AppResult<()> {
    let NodeViewSession {
        node_url,
        cookie_value,
    } = state.node_view_session()?;
    let target = match path {
        Some(path) => {
            if !path.starts_with('/') || path.starts_with("//") || path.contains('#') {
                return Err(AppError::InvalidPackage("invalid module path".into()));
            }
            let target = node_url
                .join(path)
                .map_err(|error| AppError::InvalidNodeUrl(error.to_string()))?;
            if target.origin() != node_url.origin() {
                return Err(AppError::InvalidNodeUrl(
                    "module path leaves the node origin".into(),
                ));
            }
            Some(target)
        }
        None => None,
    };
    if !new_tab
        && let Some(label) = crate::window_chrome::node_label(app)
        && let Some(existing) = app.get_webview(&label)
    {
        if let Some(target) = target {
            existing
                .navigate(target)
                .map_err(|error| AppError::Internal(error.to_string()))?;
        }
        return crate::window_chrome::show(app, &label);
    }
    let label = crate::window_chrome::new_node_label(app);
    let main_window = app
        .get_window("main")
        .ok_or_else(|| AppError::Internal("главное окно не найдено".into()))?;

    let allowed_origin = node_url.origin().ascii_serialization();
    let script_origin = serde_json::to_string(&allowed_origin)
        .map_err(|error| AppError::Internal(error.to_string()))?;
    let tab_keys = crate::window_chrome::TAB_KEYS_SCRIPT;
    let tip_language = crate::i18n::tr("Сменить язык", "Change the node's language");
    let initialization_script = format!(
        r#"
        (() => {{
          if (location.origin !== {script_origin}) return;
          {tab_keys}
          Object.defineProperty(window, "__NETSANCTUM_DESKTOP__", {{
            value: Object.freeze({{
              version: 1,
              requestDownload(manifestUrl) {{
                const manifest = new URL(manifestUrl, location.href);
                if (manifest.origin !== location.origin) throw new Error("Manifest must use the node origin");
                const bridge = new URL("https://desktop.invalid/download-package");
                bridge.searchParams.set("manifest", manifest.pathname + manifest.search);
                location.href = bridge.href;
              }},
              bindDriveWorkspace(workspaceId, title) {{
                const id = Number(workspaceId);
                if (!Number.isSafeInteger(id) || id < 1 || typeof title !== "string") throw new Error("Invalid Drive workspace");
                const bridge = new URL("https://desktop.invalid/drive-bind");
                bridge.searchParams.set("workspace", String(id));
                bridge.searchParams.set("title", title.slice(0, 128));
                location.href = bridge.href;
              }}
            }}),
            configurable: false,
            writable: false
          }});
          Object.defineProperty(window, "NetOutpost", {{ value: Object.freeze({{ bindDriveWorkspace: (id, title) => window.__NETSANCTUM_DESKTOP__.bindDriveWorkspace(id, title) }}), configurable: false, writable: false }});
          addEventListener("DOMContentLoaded", () => {{
            document.documentElement.classList.add("has-outpost-bridge");
            window.sendToOutpost = (manifestUrl) => {{
              window.__NETSANCTUM_DESKTOP__.requestDownload(manifestUrl);
              alert("Package sync requested.");
            }};
            {{
              // Tell the shell which theme this node wears, so the window around
              // the page can match it. Colours and header style only; the shell checks them again.
              const root = document.documentElement;
              const id = root.getAttribute("data-theme");
              if (id) {{
                const bridge = new URL("https://desktop.invalid/theme");
                bridge.searchParams.set("theme", id);
                const computed = getComputedStyle(root);
                const steps = [50, 100, 200, 300, 400, 500, 600, 700, 800, 900, 950];
                const names = ["black", "white", ...steps.map((n) => "zinc-" + n), ...steps.map((n) => "teal-" + n)];
                names.push("font-system-mono", "uppercase", "tracking-scale", "radius");
                for (const name of names) {{
                  const value = computed.getPropertyValue("--ns-" + name).trim();
                  if (value) bridge.searchParams.set("--ns-" + name, value);
                }}
                location.href = bridge.href;
              }}
            }}
            const serverNav = document.querySelector("body > nav");
            {{
              const selects = serverNav ? [...serverNav.querySelectorAll("select")] : [];
              const moduleSelect = selects.find((select) =>
                [...select.options].some((option) => option.value.startsWith("/") && !option.value.startsWith("/set-language"))
              );
              const languageSelect = selects.find((select) =>
                [...select.options].some((option) => option.value.startsWith("/set-language"))
              );
              if (serverNav) serverNav.style.display = "none";
              const style = document.createElement("style");
              style.textContent = `
                #netsanctum-desktop-chrome {{ height:34px;display:flex;align-items:stretch;position:sticky;top:0;z-index:2147483647;border-bottom:1px solid rgb(var(--ns-zinc-800, 31 52 49));background:rgb(var(--ns-zinc-950, 5 8 7));color:rgb(var(--ns-zinc-500, 116 130 127));font:700 var(--ns-text-9, 9px)/1 var(--ns-font-system-mono, ui-monospace, monospace);letter-spacing:calc(.09em * var(--ns-tracking-scale, 1));user-select:none }}
                #netsanctum-desktop-chrome button {{ min-width:40px;padding:0 11px;border:0;border-right:1px solid rgb(var(--ns-zinc-800, 22 40 37));background:transparent;color:rgb(var(--ns-zinc-500, 119 133 130));font:inherit;text-transform:var(--ns-uppercase, uppercase);white-space:nowrap;cursor:pointer;box-shadow:none }}
                #netsanctum-desktop-chrome button:hover,#netsanctum-desktop-chrome button.active {{ color:rgb(var(--ns-teal-400, 45 212 191));background:rgb(var(--ns-zinc-900, 13 28 25)) }}
                #netsanctum-desktop-chrome .nsd-brand {{ display:flex;align-items:center;padding:0 14px;border-right:1px solid rgb(var(--ns-zinc-800, 22 40 37));color:rgb(var(--ns-teal-400, 45 212 191));letter-spacing:calc(.14em * var(--ns-tracking-scale, 1));text-transform:var(--ns-uppercase, uppercase);white-space:nowrap }}
                #netsanctum-desktop-chrome .nsd-modules {{ display:flex;min-width:0;overflow-x:auto;scrollbar-width:none }}
                #netsanctum-desktop-chrome .nsd-drag {{ flex:1;min-width:24px }}
                #netsanctum-desktop-chrome .nsd-controls {{ display:flex;margin-left:auto }}
                #netsanctum-desktop-chrome .nsd-controls button {{ border-right:0;border-left:1px solid rgb(var(--ns-zinc-800, 22 40 37)) }}
                #netsanctum-desktop-chrome select {{ align-self:center;margin:0 8px;padding:4px 6px;border:1px solid rgb(var(--ns-zinc-800, 22 40 37));border-radius:var(--ns-radius, 0px);background:rgb(var(--ns-zinc-950, 5 8 7));color:rgb(var(--ns-zinc-400, 119 133 130));font:inherit;text-transform:var(--ns-uppercase, uppercase);cursor:pointer }}
                #netsanctum-desktop-chrome .nsd-close:hover {{ color:#fb7185;background:#211011 }}
                :fullscreen #netsanctum-desktop-chrome, :-webkit-full-screen #netsanctum-desktop-chrome, :fullscreen ~ #netsanctum-desktop-chrome {{ display:none !important }}
              `;
              document.head.appendChild(style);
              const chrome = document.createElement("div");
              chrome.id = "netsanctum-desktop-chrome";
              const action = (name) => {{
                location.href = `https://desktop.invalid/chrome-action?action=${{encodeURIComponent(name)}}`;
              }};
              const addButton = (parent, text, title, callback, className = "") => {{
                const button = document.createElement("button");
                button.type = "button";
                button.textContent = text;
                button.title = title;
                button.className = className;
                button.addEventListener("click", callback);
                parent.appendChild(button);
                return button;
              }};
              const modules = document.createElement("div");
              modules.className = "nsd-modules";
              if (moduleSelect) {{
                [...moduleSelect.options]
                  .filter((option) => option.value.startsWith("/") && !option.value.startsWith("/set-language"))
                  .forEach((option) => {{
                    const button = addButton(modules, option.textContent.trim(), option.textContent.trim(), () => location.href = option.value);
                    if (location.pathname.startsWith(option.value)) button.classList.add("active");
                  }});
              }}
              chrome.appendChild(modules);
              const controls = document.createElement("div");
              controls.className = "nsd-controls";
              if (languageSelect) {{
                const language = languageSelect.selectedOptions[0]?.textContent.trim().toUpperCase() || "EN";
                addButton(controls, language, "{tip_language}", () => {{
                  languageSelect.value = language === "RU" ? "en" : "ru";
                  languageSelect.form?.requestSubmit();
                }});
              }}
              // The server's navigation is hidden here, and its theme picker with
              // it: offer the same choices and submit the node's own form.
              const themeSelect = serverNav?.querySelector('select[name="theme"]');
              if (themeSelect) {{
                const picker = themeSelect.cloneNode(true);
                picker.removeAttribute("class");
                picker.removeAttribute("data-net-action");
                picker.value = themeSelect.value;
                picker.addEventListener("change", () => {{
                  themeSelect.value = picker.value;
                  themeSelect.form?.requestSubmit();
                }});
                controls.appendChild(picker);
              }}
              chrome.appendChild(controls);
              document.body.prepend(chrome);
            }}
          }}, {{ once: true }});
        }})();
        "#
    );

    let navigation_app = app.clone();
    let navigation_origin = allowed_origin.clone();
    let (from, titles, title_label) = (label.clone(), app.clone(), label.clone());
    let builder = WebviewBuilder::new(
        &label,
        WebviewUrl::External("about:blank".parse().expect("valid static URL")),
    )
    .initialization_script(initialization_script)
    .on_document_title_changed(move |_, title| {
        crate::window_chrome::retitle(&titles, &title_label, &title);
    })
    .on_navigation(move |url| {
        if url.host_str() == Some(HOME_NAVIGATION_HOST) {
            if url.path() == "/chrome-action" {
                if let Some(action) = url
                    .query_pairs()
                    .find_map(|(key, value)| (key == "action").then(|| value.into_owned()))
                {
                    crate::window_chrome::chrome_action_later(
                        &navigation_app,
                        action,
                        Some(from.clone()),
                    );
                }
                return false;
            }
            if url.path() == "/theme" {
                let report = crate::theme::from_report(
                    url.query_pairs()
                        .map(|(key, value)| (key.into_owned(), value.into_owned())),
                );
                let store =
                    crate::theme::ThemeStore::new(navigation_app.state::<AppState>().data_dir());
                crate::theme::handle_report(&navigation_app, &store, report);
                return false;
            }
            if url.path() == "/drive-bind" {
                let workspace_id = url
                    .query_pairs()
                    .find_map(|(k, v)| (k == "workspace").then(|| v.parse::<i64>().ok()).flatten());
                let title = url
                    .query_pairs()
                    .find_map(|(k, v)| (k == "title").then(|| v.into_owned()));
                if let (Some(id), Some(title)) = (workspace_id, title) {
                    open_drive(&navigation_app, id, title);
                }
                return false;
            }
            if url.path() == "/download-package" {
                let manifest_url = url
                    .query_pairs()
                    .find_map(|(key, value)| (key == "manifest").then(|| value.into_owned()));
                if let Some(manifest_url) = manifest_url {
                    match crate::downloads::enqueue(&navigation_app, manifest_url, None) {
                        Ok(true) => {}
                        Ok(false) => eprintln!("[downloads] package request is already active"),
                        Err(error) => eprintln!("[downloads] could not queue package: {error}"),
                    }
                }
                return false;
            }
            crate::window_chrome::chrome_action_later(&navigation_app, "home".to_owned(), None);
            return false;
        }
        let is_node_origin = url.origin().ascii_serialization() == navigation_origin;
        if is_node_origin && url.path().ends_with("/auth/login-page") {
            expire_session(&navigation_app);
            return false;
        }
        url.as_str() == "about:blank" || is_node_origin
    });

    let node_webview = main_window
        .add_child(
            builder,
            tauri::LogicalPosition::new(0, 0),
            tauri::LogicalSize::new(1, 1),
        )
        .map_err(|error| AppError::Internal(error.to_string()))?;
    allow_microphone(&node_webview);
    let host = node_url
        .host_str()
        .ok_or_else(|| AppError::InvalidNodeUrl("адрес не содержит host".into()))?;
    let cookie = Cookie::build(("access_token", cookie_value.as_str()))
        .domain(host)
        .path("/")
        .http_only(true)
        .secure(node_url.scheme() == "https")
        .same_site(SameSite::Lax)
        .build();
    node_webview
        .set_cookie(cookie)
        .map_err(|error| AppError::Internal(error.to_string()))?;
    let title = node_url.host_str().unwrap_or("node").to_owned();
    node_webview
        .navigate(target.unwrap_or(node_url))
        .map_err(|error| AppError::Internal(error.to_string()))?;
    crate::window_chrome::add(app, &label, crate::window_chrome::Kind::Node, &title, false)
}

/// The node sent a page to its login: the session is over, for every tab of it.
/// Called from a page's navigation, so its view is closed a moment later.
fn expire_session(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let connection = app.state::<AppState>().lock_vault();
        crate::window_chrome::close_kind(&app, &crate::window_chrome::Kind::Node);
        crate::window_chrome::show_home(&app);
        let _ = app.emit_to("main", "node-session-expired", connection);
    });
}

/// The node's Drive page asks to bind one of its workspaces to a folder: that is
/// for the Drive module, if the person has it.
fn open_drive(app: &AppHandle, workspace_id: i64, title: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let request = serde_json::json!({
            "action": "bind", "workspace_id": workspace_id, "workspace_title": title,
        });
        if let Err(error) = crate::modules::installed::open_for(&app, "drive", request).await {
            crate::window_chrome::show_home(&app);
            let _ = app.emit_to("main", "drive-module-needed", error.to_string());
        }
    });
}

/// Let the node's pages use the microphone — voice notes in Vault —
/// and nothing else. Only the node's own origin ever loads in this webview
/// (`on_navigation` refuses the rest), and only an audio-only request is let
/// through: a page asking for the camera, or for both, is refused.
///
/// WebKitGTK needs both halves: media streams are off by default, and a
/// permission request nobody answers is denied. WebView2 (Windows) prompts on
/// its own and needs nothing here.
#[cfg(target_os = "linux")]
fn allow_microphone(webview: &tauri::Webview) {
    let _ = webview.with_webview(|platform| {
        use webkit2gtk::{SettingsExt, WebViewExt};
        if let Some(settings) = WebViewExt::settings(&platform.inner()) {
            settings.set_enable_media_stream(true);
        }
    });
    let _ = crate::offline_view::answer_devices(
        webview,
        crate::offline_view::Devices {
            microphone: true,
            ..Default::default()
        },
    );
}

#[cfg(not(target_os = "linux"))]
fn allow_microphone(_webview: &tauri::Webview) {}
