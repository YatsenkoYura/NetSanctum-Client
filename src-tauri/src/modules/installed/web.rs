//! The web window: ordinary web pages below the page of a module that may open
//! them. The module says what to open and where the window begins, and learns
//! the addresses and titles. It does not see the pages, and they reach neither
//! the module nor the client. Cookies and the rest are kept apart from the node
//! in `modules/<id>/web`.
//!
//! On Android the same commands are carried out by `NodeViewPlugin.kt`.

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use url::Url;

use super::saved;
use crate::error::{AppError, AppResult};

const MAX_TABS: usize = 20;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    Open {
        url: String,
    },
    Go {
        tab: u32,
        url: String,
    },
    Back {
        tab: u32,
    },
    Forward {
        tab: u32,
    },
    Reload {
        tab: u32,
    },
    Close {
        tab: u32,
    },
    /// Which tab is seen, and how far below the top of the module's page it
    /// begins, in CSS pixels. No tab: the module has the whole window.
    Show {
        tab: Option<u32>,
        top: f64,
    },
    /// Forget cookies and everything else the sites have stored.
    Clear,
    /// Stop a file that is arriving, or take a failed one off the list.
    Dismiss {
        download: String,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Tab {
    id: u32,
    url: String,
    title: String,
    loading: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Tabs {
    active: Option<u32>,
    tabs: Vec<Tab>,
    /// Files on their way from the sites, see `saved`.
    #[serde(default)]
    downloads: Vec<saved::Item>,
    /// Grows when a file has come into a package.
    #[serde(default)]
    saved: u64,
}

/// An address a tab may open: the web, and not the client's own pages, which
/// on some systems have an http address too.
fn web_url(url: &str) -> AppResult<Url> {
    let refuse = || AppError::InvalidModule(format!("этот адрес не открыть: {url}"));
    let parsed = Url::parse(url).map_err(|_| refuse())?;
    let own = parsed
        .host_str()
        .is_none_or(|host| host.ends_with("localhost") && host != "localhost");
    if !matches!(parsed.scheme(), "http" | "https") || own {
        return Err(refuse());
    }
    Ok(parsed)
}

impl Command {
    fn check(&self) -> AppResult<()> {
        match self {
            Self::Open { url } | Self::Go { url, .. } => web_url(url).map(|_| ()),
            Self::Show { top, .. } if !(0.0..=10_000.0).contains(top) => {
                Err(AppError::InvalidModule("неверное место окна".into()))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(target_os = "android")]
mod platform {
    use super::*;

    pub async fn run(app: &AppHandle, module: &str, command: Command) -> AppResult<Tabs> {
        crate::mobile_node::web(
            app,
            module,
            Some(&command),
            MAX_TABS,
            "",
            place(app, module),
        )
        .await
    }

    pub async fn tabs(app: &AppHandle, module: &str) -> AppResult<Tabs> {
        crate::mobile_node::web(app, module, None, MAX_TABS, "", place(app, module)).await
    }

    /// Where the plugin writes files, empty when it may not.
    fn place(app: &AppHandle, module: &str) -> String {
        saved::place(app, module)
            .map(|place| place.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The view closes its tabs with itself, and it covers the settings: no
    /// switch can be touched while it is open.
    pub fn close_all(_app: &AppHandle) {}
}

#[cfg(all(mobile, not(target_os = "android")))]
mod platform {
    use super::*;

    pub async fn run(_: &AppHandle, _: &str, _: Command) -> AppResult<Tabs> {
        Err(AppError::Internal("not supported on this platform".into()))
    }

    pub async fn tabs(_: &AppHandle, _: &str) -> AppResult<Tabs> {
        Ok(Tabs::default())
    }

    pub fn close_all(_: &AppHandle) {}
}

#[cfg(not(mobile))]
mod platform {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use tauri::webview::{NewWindowResponse, PageLoadEvent};
    use tauri::{LogicalPosition, LogicalSize, Manager, Rect, Webview, WebviewBuilder, WebviewUrl};

    use super::*;
    use crate::state::{ActiveView, AppState};

    #[derive(Default)]
    struct State {
        /// Whose tabs these are.
        module: String,
        /// Never used twice, so a late event of a closed tab finds nothing.
        last: u32,
        top: f64,
        shown: Tabs,
    }

    #[derive(Default)]
    pub struct WebWindow(Mutex<State>);

    fn internal(error: impl std::fmt::Display) -> AppError {
        AppError::Internal(error.to_string())
    }

    fn label(tab: u32) -> String {
        format!("web-{tab}")
    }

    fn with<T>(app: &AppHandle, work: impl FnOnce(&mut State) -> T) -> T {
        work(&mut app.state::<WebWindow>().0.lock().expect("web window lock"))
    }

    fn webview(app: &AppHandle, module: &str, tab: u32) -> AppResult<Webview> {
        let known = with(app, |state| {
            state.module == module && state.shown.tabs.iter().any(|known| known.id == tab)
        });
        known
            .then(|| app.get_webview(&label(tab)))
            .flatten()
            .ok_or_else(|| AppError::InvalidModule("нет такой вкладки".into()))
    }

    fn update(app: &AppHandle, tab: u32, change: impl FnOnce(&mut Tab)) {
        with(app, |state| {
            if let Some(known) = state.shown.tabs.iter_mut().find(|known| known.id == tab) {
                change(known);
            }
        });
    }

    #[cfg(target_os = "linux")]
    const PAGE: &str = "netsanctum-module";
    #[cfg(target_os = "linux")]
    const TAB: &str = "netsanctum-web";

    /// On Linux the views of a window are packed one under another and share its
    /// height, whatever bounds they are given. So once the box has laid them
    /// out, the module's page and the seen tab are put where they belong. The
    /// two are told apart by their names; the box needs this only once.
    #[cfg(target_os = "linux")]
    fn lay_out(app: &AppHandle) {
        use gtk::prelude::*;
        let Some(page) = app.get_webview("offline") else {
            return;
        };
        let app = app.clone();
        let _ = page.with_webview(move |platform| {
            let page = platform.inner();
            let stack = page
                .parent()
                .and_then(|parent| parent.downcast::<gtk::Box>().ok());
            let Some(stack) = stack else {
                return;
            };
            page.set_widget_name(PAGE);
            if stack.widget_name() != PAGE {
                stack.set_widget_name(PAGE);
                stack.connect_size_allocate(move |stack, area| {
                    let seen = |name: &str| {
                        let mut children = stack.children().into_iter();
                        children.find(|child| child.is_visible() && child.widget_name() == name)
                    };
                    let (Some(page), Some(tab)) = (seen(PAGE), seen(TAB)) else {
                        return;
                    };
                    let top = with(&app, |state| state.top).round() as i32;
                    let top = top.clamp(1, (area.height() - 1).max(1));
                    let (x, y, width) = (area.x(), area.y(), area.width());
                    page.size_allocate(&gtk::Allocation::new(x, y, width, area.height()));
                    tab.size_allocate(&gtk::Allocation::new(
                        x,
                        y + top,
                        width,
                        (area.height() - top).max(1),
                    ));
                    // Over the page, which goes on under it.
                    if let Some(window) = tab.window() {
                        window.raise();
                    }
                });
            }
            stack.queue_resize();
        });
    }

    /// Put the seen tab in its place and hide the others. Outside the module's
    /// own view all are hidden.
    pub fn arrange(app: &AppHandle) {
        let open = app.state::<AppState>().active_view() == ActiveView::Offline;
        let (top, shown) = with(app, |state| (state.top, state.shown.clone()));
        let Some(window) = app.get_window("main") else {
            return;
        };
        let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) else {
            return;
        };
        let size = size.to_logical::<f64>(scale);
        for tab in &shown.tabs {
            let Some(webview) = app.get_webview(&label(tab.id)) else {
                continue;
            };
            if open && shown.active == Some(tab.id) && top < size.height {
                let _ = webview.set_bounds(Rect {
                    position: LogicalPosition::new(0.0, top).into(),
                    size: LogicalSize::new(size.width, size.height - top).into(),
                });
                let _ = webview.show();
            } else {
                let _ = webview.hide();
            }
        }
        #[cfg(target_os = "linux")]
        lay_out(app);
    }

    pub fn close_all(app: &AppHandle) {
        let tabs = with(app, |state| {
            state.module.clear();
            state.top = 0.0;
            std::mem::take(&mut state.shown)
        });
        for tab in tabs.tabs {
            if let Some(webview) = app.get_webview(&label(tab.id)) {
                let _ = webview.close();
            }
        }
    }

    /// What a site is told the browser is, where the engine's own words would
    /// not do. WebView2 names itself Edge, which is what it is. A bare WKWebView
    /// leaves out the browser, and sites take it for a broken one: the engine is
    /// Safari's, so it says so.
    fn agent() -> Option<&'static str> {
        cfg!(target_os = "macos").then_some(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
             (KHTML, like Gecko) Version/26.1 Safari/605.1.15",
        )
    }

    /// The name in `destination` is the site's; the place is ours. How it ended
    /// is told by the engine itself on Linux, see `linux`.
    fn save_files<R: tauri::Runtime>(
        builder: WebviewBuilder<R>,
        app: &AppHandle,
        module: &str,
    ) -> WebviewBuilder<R> {
        use tauri::webview::DownloadEvent;
        let (app, module) = (app.clone(), module.to_owned());
        // Finished ones are told apart by the place, and by the address on
        // macOS, which does not say the place.
        let known = Mutex::new(Vec::<(String, PathBuf, String)>::new());
        builder.on_download(move |_, event| {
            let mut known = known.lock().expect("downloads of a tab lock");
            match event {
                DownloadEvent::Requested { url, destination } => {
                    let name = destination.file_name().unwrap_or_default();
                    let name = name.to_string_lossy();
                    let Some((id, place)) = saved::begin(&app, &module, &name, url.as_str()) else {
                        return false;
                    };
                    if cfg!(not(target_os = "linux")) {
                        known.push((id, place.clone(), url.to_string()));
                    }
                    *destination = place;
                    true
                }
                DownloadEvent::Finished { url, path, success }
                    if cfg!(not(target_os = "linux")) =>
                {
                    let same = |(_, place, address): &(String, PathBuf, String)| match &path {
                        Some(path) => path == place,
                        None => address == url.as_str(),
                    };
                    if let Some(found) = known.iter().position(same) {
                        saved::finish(&app, &module, &known.remove(found).0, success);
                    }
                    true
                }
                _ => true,
            }
        })
    }

    /// What wry does not do for a file: how much of it has arrived, stopping it,
    /// and how it ended. The views here share one context, and after one failure
    /// in it wry calls every later file failed. Which file it is shows in the
    /// place `save_files` has given it.
    #[cfg(target_os = "linux")]
    mod linux {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        use gtk::prelude::*;
        use webkit2gtk::{
            Download, DownloadExt, PolicyDecisionExt, PolicyDecisionType, ResponsePolicyDecision,
            ResponsePolicyDecisionExt, URIResponseExt, WebContext, WebContextExt, WebView,
            WebViewExt,
        };

        use super::*;

        thread_local! {
            static CONTEXTS: RefCell<Vec<gtk::glib::WeakRef<WebContext>>> =
                const { RefCell::new(Vec::new()) };
            static ARRIVING: RefCell<Vec<Download>> = const { RefCell::new(Vec::new()) };
        }

        fn id(download: &Download) -> Option<String> {
            let place = PathBuf::from(download.destination()?.as_str());
            Some(place.file_stem()?.to_str()?.to_owned())
        }

        pub fn stop(wanted: &str) {
            let all = ARRIVING.with_borrow(Clone::clone);
            for download in all {
                if id(&download).as_deref() == Some(wanted) {
                    download.cancel();
                }
            }
        }

        /// The system's languages, and English after them, the way browsers ask
        /// for pages. The engine by itself names only the first one.
        fn languages() -> Vec<String> {
            let mut asked = Vec::<String>::new();
            let system = gtk::glib::language_names();
            for name in system.iter().map(|name| name.as_str()).chain(["en_US"]) {
                if name == "C" || name.contains(['.', '@']) {
                    continue;
                }
                let name = name.replace('_', "-");
                let short = name.split('-').next().unwrap_or_default().to_owned();
                for one in [name, short] {
                    if !asked.contains(&one) {
                        asked.push(one);
                    }
                }
            }
            asked
        }

        /// What the page cannot show, or the site calls an attachment.
        fn is_file(decision: &ResponsePolicyDecision) -> bool {
            let attached = decision.response().and_then(|response| {
                let headers = response.http_headers()?;
                let value = headers.one("Content-Disposition")?;
                Some(
                    value
                        .trim_start()
                        .to_ascii_lowercase()
                        .starts_with("attachment"),
                )
            });
            attached.unwrap_or(false) || !decision.is_mime_type_supported()
        }

        pub fn save_files(view: &WebView, app: &AppHandle, module: &str) {
            view.connect_decide_policy(|_, decision, kind| {
                let response = decision.dynamic_cast_ref::<ResponsePolicyDecision>();
                match response {
                    Some(response) if kind == PolicyDecisionType::Response && is_file(response) => {
                        decision.download();
                        true
                    }
                    _ => false,
                }
            });
            let Some(context) = view.context() else {
                return;
            };
            let known = CONTEXTS.with_borrow_mut(|all| {
                all.retain(|known| known.upgrade().is_some());
                let known = all
                    .iter()
                    .any(|known| known.upgrade().as_ref() == Some(&context));
                if !known {
                    all.push(context.downgrade());
                }
                known
            });
            if known {
                return;
            }
            let languages = languages();
            let languages: Vec<&str> = languages.iter().map(String::as_str).collect();
            context.set_preferred_languages(&languages);
            let (app, module) = (app.clone(), module.to_owned());
            context.connect_download_started(move |context, download| {
                follow(context, download, &app, &module);
            });
        }

        fn follow(context: &WebContext, download: &Download, app: &AppHandle, module: &str) {
            ARRIVING.with_borrow_mut(|all| all.push(download.clone()));
            let (receiver, owner) = (app.clone(), module.to_owned());
            download.connect_received_data(move |download, _| {
                if let Some(id) = id(download) {
                    let total = download.response().map_or(0, |r| r.content_length());
                    let received = download.received_data_length();
                    saved::progress(&receiver, &owner, &id, received, total);
                }
            });
            let failed = Rc::new(Cell::new(false));
            let broken = failed.clone();
            download.connect_failed(move |_, _| broken.set(true));
            // The context is kept until the end, though the tab may close before.
            let context = context.clone();
            let (app, module) = (app.clone(), module.to_owned());
            download.connect_finished(move |download| {
                let _ = &context;
                ARRIVING.with_borrow_mut(|all| all.retain(|known| known != download));
                if let Some(id) = id(download) {
                    saved::finish(&app, &module, &id, !failed.get());
                }
            });
        }
    }

    fn open(app: &AppHandle, module: &str, url: &str) -> AppResult<()> {
        let url = web_url(url)?;
        let window = app
            .get_window("main")
            .ok_or_else(|| internal("главное окно не найдено"))?;
        let profile: PathBuf =
            super::super::directory(app.state::<AppState>().data_dir(), module)?.join("web");
        let id = with(app, |state| {
            if state.module != module {
                // Tabs of another module are closed when that one is.
                state.module = module.to_owned();
            }
            if state.shown.tabs.len() >= MAX_TABS {
                return Err(AppError::InvalidModule("слишком много вкладок".into()));
            }
            state.last += 1;
            state.shown.tabs.push(Tab {
                id: state.last,
                url: url.to_string(),
                title: String::new(),
                loading: true,
            });
            state.shown.active = Some(state.last);
            Ok(state.last)
        })?;
        let (loads, titles, windows) = (app.clone(), app.clone(), app.clone());
        let owner = module.to_owned();
        let builder = WebviewBuilder::new(label(id), WebviewUrl::External(url));
        let builder = match agent() {
            Some(agent) => builder.user_agent(agent),
            None => builder,
        };
        let builder = save_files(builder, app, module);
        let builder = builder
            .data_directory(profile)
            .on_navigation(|url| {
                web_url(url.as_str()).is_ok() || matches!(url.scheme(), "about" | "blob" | "data")
            })
            .on_new_window(move |url, _| {
                let (app, owner) = (windows.clone(), owner.clone());
                // Not from inside the callback of another view.
                tauri::async_runtime::spawn(async move {
                    let current = with(&app, |state| state.module == owner);
                    if current && open(&app, &owner, url.as_str()).is_ok() {
                        arrange(&app);
                    }
                });
                NewWindowResponse::Deny
            })
            .on_document_title_changed(move |_, title| {
                update(&titles, id, |tab| {
                    tab.title = title.chars().take(200).collect()
                });
            })
            .on_page_load(move |_, load| {
                let started = load.event() == PageLoadEvent::Started;
                update(&loads, id, |tab| {
                    tab.loading = started;
                    tab.url = load.url().to_string();
                    if started {
                        tab.title.clear();
                    }
                });
            });
        let added = window
            .add_child(builder, LogicalPosition::new(0, 0), LogicalSize::new(1, 1))
            .map_err(internal)
            .and_then(|webview| {
                #[cfg(target_os = "linux")]
                webview
                    .with_webview({
                        let (app, module) = (app.clone(), module.to_owned());
                        move |platform| {
                            let view = platform.inner();
                            gtk::prelude::WidgetExt::set_widget_name(&view, TAB);
                            linux::save_files(&view, &app, &module);
                        }
                    })
                    .map_err(internal)?;
                crate::offline_view::answer_devices(&webview, Default::default())
            });
        if added.is_err() {
            close(app, id);
        }
        added
    }

    fn close(app: &AppHandle, tab: u32) {
        with(app, |state| {
            let shown = &mut state.shown;
            let Some(place) = shown.tabs.iter().position(|known| known.id == tab) else {
                return;
            };
            shown.tabs.remove(place);
            if shown.active == Some(tab) {
                let next = shown.tabs.get(place).or(shown.tabs.last());
                shown.active = next.map(|tab| tab.id);
            }
        });
        if let Some(webview) = app.get_webview(&label(tab)) {
            let _ = webview.close();
        }
    }

    pub async fn run(app: &AppHandle, module: &str, command: Command) -> AppResult<Tabs> {
        match command {
            Command::Open { url } => open(app, module, &url)?,
            Command::Go { tab, url } => {
                let url = web_url(&url)?;
                webview(app, module, tab)?.navigate(url).map_err(internal)?;
            }
            Command::Back { tab } => webview(app, module, tab)?
                .eval("history.back()")
                .map_err(internal)?,
            Command::Forward { tab } => webview(app, module, tab)?
                .eval("history.forward()")
                .map_err(internal)?,
            Command::Reload { tab } => webview(app, module, tab)?.reload().map_err(internal)?,
            Command::Close { tab } => {
                webview(app, module, tab)?;
                close(app, tab);
            }
            Command::Show { tab, top } => {
                if let Some(tab) = tab {
                    webview(app, module, tab)?;
                }
                with(app, |state| {
                    state.top = top;
                    if state.module == module {
                        state.shown.active = tab;
                    }
                });
            }
            Command::Dismiss { download } => {
                if saved::forget(app, module, &download) {
                    #[cfg(target_os = "linux")]
                    let _ = app.run_on_main_thread(move || linux::stop(&download));
                }
            }
            Command::Clear => {
                let any = with(app, |state| state.shown.tabs.first().map(|tab| tab.id));
                let tab = any.ok_or_else(|| {
                    AppError::InvalidModule("откройте вкладку, чтобы очистить данные".into())
                })?;
                webview(app, module, tab)?
                    .clear_all_browsing_data()
                    .map_err(internal)?;
            }
        }
        arrange(app);
        tabs(app, module).await
    }

    pub async fn tabs(app: &AppHandle, module: &str) -> AppResult<Tabs> {
        Ok(with(app, |state| {
            if state.module == module {
                state.shown.clone()
            } else {
                Tabs::default()
            }
        }))
    }
}

pub use platform::close_all;
#[cfg(not(mobile))]
pub use platform::{WebWindow, arrange};

pub async fn run(app: &AppHandle, module: &str, command: Command) -> AppResult<Tabs> {
    command.check()?;
    platform::run(app, module, command)
        .await
        .map(|tabs| with_downloads(app, module, tabs))
}

pub async fn tabs(app: &AppHandle, module: &str) -> AppResult<Tabs> {
    platform::tabs(app, module)
        .await
        .map(|tabs| with_downloads(app, module, tabs))
}

fn with_downloads(app: &AppHandle, module: &str, mut tabs: Tabs) -> Tabs {
    (tabs.downloads, tabs.saved) = saved::status(app, module, tabs.downloads);
    tabs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_opens_the_web_and_nothing_of_the_client() {
        for url in ["https://example.com/a?b#c", "http://192.168.1.2:8080/"] {
            assert!(web_url(url).is_ok(), "{url}");
        }
        for url in [
            "file:///etc/passwd",
            "tauri://localhost/",
            "http://tauri.localhost/",
            "https://ipc.localhost/x",
            "javascript:alert(1)",
            "data:text/html,x",
            "about:blank",
            "example.com",
            "",
        ] {
            assert!(web_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn commands_are_checked_before_they_run() {
        let parse = |text: &str| serde_json::from_str::<Command>(text);
        assert!(
            parse(r#"{"do":"open","url":"https://a.b/"}"#)
                .unwrap()
                .check()
                .is_ok()
        );
        assert!(
            parse(r#"{"do":"go","tab":1,"url":"file:///"}"#)
                .unwrap()
                .check()
                .is_err()
        );
        assert!(
            parse(r#"{"do":"show","tab":null,"top":-1}"#)
                .unwrap()
                .check()
                .is_err()
        );
        assert!(parse(r#"{"do":"eval","tab":1}"#).is_err());
    }
}
