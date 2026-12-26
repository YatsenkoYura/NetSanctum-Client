//! The desktop window: the tabs of pages under the shell's strip, the buttons
//! of the header and the tray.

use std::sync::Mutex;

use serde::Serialize;
use tauri::{
    App, AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalSize, Rect,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

use crate::error::{AppError, AppResult};
use crate::i18n::tr;
use crate::modules::installed::web;
use crate::state::{ActiveView, AppState};

/// The height of the shell's tab strip over a page, in CSS pixels.
pub const STRIP: f64 = 40.0;

const MAX_TABS: usize = 12;

/// What a tab holds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Kind {
    Node,
    Package,
    /// An installed module, by id.
    Module(String),
}

#[derive(Clone, Debug)]
struct Entry {
    id: u32,
    /// The webview's label.
    label: String,
    kind: Kind,
    title: String,
    /// It may use the microphone, the camera or the location: it ends when
    /// left, so that it never listens from behind.
    ends_when_left: bool,
}

/// The pages open in the window, each a webview of its own under the shell's
/// tab strip. The shell itself is the home screen.
#[derive(Default)]
pub struct Tabs(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    tabs: Vec<Entry>,
    active: Option<u32>,
    last: u32,
}

#[derive(Clone, Serialize)]
struct Listed {
    id: u32,
    title: String,
    kind: &'static str,
    shown: bool,
    asleep: bool,
}

#[derive(Clone, Serialize)]
struct Listing {
    tabs: Vec<Listed>,
    /// The tab in front, if a page is shown and not the home screen.
    active: Option<u32>,
}

fn with<T>(app: &AppHandle, work: impl FnOnce(&mut Inner) -> T) -> T {
    work(&mut app.state::<Tabs>().0.lock().expect("tabs lock"))
}

/// The label a module's page has.
pub fn module_label(id: &str) -> String {
    format!("module-{id}")
}

/// A label for a node tab that is not open yet.
pub fn new_node_label(app: &AppHandle) -> String {
    with(app, |inner| {
        (1..)
            .map(|n| {
                if n == 1 {
                    "node".to_owned()
                } else {
                    format!("node-{n}")
                }
            })
            .find(|label| inner.tabs.iter().all(|tab| &tab.label != label))
            .expect("a free label")
    })
}

/// The first node tab, if one is open.
pub fn node_label(app: &AppHandle) -> Option<String> {
    with(app, |inner| {
        inner
            .tabs
            .iter()
            .find(|tab| tab.kind == Kind::Node)
            .map(|tab| tab.label.clone())
    })
}

/// The label of the page in front, if one is.
pub fn active_label(app: &AppHandle) -> Option<String> {
    with(app, |inner| {
        let active = inner.active?;
        inner
            .tabs
            .iter()
            .find(|tab| tab.id == active)
            .map(|tab| tab.label.clone())
    })
}

pub fn has(app: &AppHandle, label: &str) -> bool {
    with(app, |inner| inner.tabs.iter().any(|tab| tab.label == label))
}

/// A webview was made for `label`: list it, or keep its place if it is there
/// already (a package opened again), and show it.
pub fn add(
    app: &AppHandle,
    label: &str,
    kind: Kind,
    title: &str,
    ends_when_left: bool,
) -> AppResult<()> {
    #[cfg(target_os = "linux")]
    if let Some(webview) = app.get_webview(label) {
        let _ = webview.with_webview(|platform| {
            gtk::prelude::WidgetExt::set_widget_name(&platform.inner(), PAGE);
        });
    }
    let oldest = with(app, |inner| {
        let title: String = title.chars().take(80).collect();
        if let Some(tab) = inner.tabs.iter_mut().find(|tab| tab.label == label) {
            tab.kind = kind;
            tab.title = title;
            tab.ends_when_left = ends_when_left;
            return None;
        }
        inner.last += 1;
        inner.tabs.push(Entry {
            id: inner.last,
            label: label.to_owned(),
            kind,
            title,
            ends_when_left,
        });
        (inner.tabs.len() > MAX_TABS).then(|| {
            let active = inner.active;
            inner
                .tabs
                .iter()
                .find(|tab| Some(tab.id) != active && tab.label != label)
                .map(|tab| tab.id)
        })?
    });
    if let Some(oldest) = oldest {
        close(app, oldest);
    }
    show(app, label)
}

/// The page asked for another title, or the node's page has one.
pub fn retitle(app: &AppHandle, label: &str, title: &str) {
    let changed = with(app, |inner| {
        let tab = inner.tabs.iter_mut().find(|tab| tab.label == label)?;
        let title: String = title.trim().chars().take(80).collect();
        (!title.is_empty() && tab.title != title).then(|| tab.title = title)
    });
    if changed.is_some() {
        publish(app);
    }
}

/// Bring a tab to the front.
pub fn show(app: &AppHandle, label: &str) -> AppResult<()> {
    let (id, left) = with(app, |inner| {
        let id = inner
            .tabs
            .iter()
            .find(|tab| tab.label == label)
            .map(|tab| tab.id);
        let left = inner.active.filter(|active| Some(*active) != id);
        (id, left)
    });
    let id = id.ok_or_else(|| AppError::Internal(format!("no tab {label}")))?;
    with(app, |inner| inner.active = Some(id));
    if let Some(left) = left {
        leave(app, left);
    }
    set_view(app, label);
    layout(app);
    if let Some(webview) = app.get_webview(label) {
        let _ = webview.set_focus();
    }
    publish(app);
    Ok(())
}

pub fn show_id(app: &AppHandle, id: u32) -> bool {
    let label = with(app, |inner| {
        inner
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| tab.label.clone())
    });
    label.is_some_and(|label| show(app, &label).is_ok())
}

/// The tab beside the one in front, or the n-th one (from 0); `None` past the end.
fn step(app: &AppHandle, by: isize) {
    let label = with(app, |inner| {
        let count = inner.tabs.len() as isize;
        if count == 0 {
            return None;
        }
        let place = inner
            .active
            .and_then(|active| inner.tabs.iter().position(|tab| tab.id == active))
            .map(|place| place as isize)
            .unwrap_or(if by > 0 { -1 } else { 0 });
        let next = (place + by).rem_euclid(count) as usize;
        Some(inner.tabs[next].label.clone())
    });
    if let Some(label) = label {
        let _ = show(app, &label);
    }
}

fn nth(app: &AppHandle, place: usize) {
    let label = with(app, |inner| {
        // Like a browser: 9 is the last.
        let place = if place >= 8 {
            inner.tabs.len().checked_sub(1)?
        } else {
            place
        };
        inner.tabs.get(place).map(|tab| tab.label.clone())
    });
    if let Some(label) = label {
        let _ = show(app, &label);
    }
}

/// A tab out of sight. One that may use a device does not stay behind.
fn leave(app: &AppHandle, id: u32) {
    let ends = with(app, |inner| {
        inner
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .is_some_and(|tab| tab.ends_when_left)
    });
    if ends {
        close(app, id);
    }
}

/// Close a tab and its page. The one in front gives way to its neighbour.
pub fn close(app: &AppHandle, id: u32) {
    let closed = with(app, |inner| {
        let place = inner.tabs.iter().position(|tab| tab.id == id)?;
        let tab = inner.tabs.remove(place);
        // The node's tabs share one store: it is emptied with the last of them.
        let last_of_node =
            tab.kind == Kind::Node && inner.tabs.iter().all(|other| other.kind != Kind::Node);
        let next = if inner.active == Some(id) {
            inner.active = None;
            let next = inner.tabs.get(place).or(inner.tabs.last());
            Some(next.map(|tab| tab.label.clone()))
        } else {
            None
        };
        Some((tab, next, last_of_node))
    });
    let Some((tab, next, last_of_node)) = closed else {
        return;
    };
    if let Kind::Module(module) = &tab.kind {
        crate::modules::installed::tab_closed(app, module);
    }
    if let Some(webview) = app.get_webview(&tab.label) {
        if last_of_node {
            let _ = webview.clear_all_browsing_data();
        }
        let _ = webview.close();
    }
    match next {
        Some(Some(label)) => {
            let _ = show(app, &label);
        }
        Some(None) => show_home(app),
        None => publish(app),
    }
}

pub fn close_label(app: &AppHandle, label: &str) {
    let id = with(app, |inner| {
        inner
            .tabs
            .iter()
            .find(|tab| tab.label == label)
            .map(|tab| tab.id)
    });
    if let Some(id) = id {
        close(app, id);
    }
}

/// Close every tab of this kind: the node's when its session ends.
pub fn close_kind(app: &AppHandle, kind: &Kind) {
    let ids: Vec<u32> = with(app, |inner| {
        inner
            .tabs
            .iter()
            .filter(|tab| &tab.kind == kind)
            .map(|tab| tab.id)
            .collect()
    });
    for id in ids {
        close(app, id);
    }
}

fn set_view(app: &AppHandle, label: &str) {
    let view = with(app, |inner| {
        match inner
            .tabs
            .iter()
            .find(|tab| tab.label == label)
            .map(|tab| &tab.kind)
        {
            Some(Kind::Node) => ActiveView::Node,
            Some(_) => ActiveView::Offline,
            None => ActiveView::Desktop,
        }
    });
    app.state::<AppState>().set_active_view(view);
}

/// Tell the shell what is open, for its strip and its home screen.
fn publish(app: &AppHandle) {
    let listing = with(app, |inner| Listing {
        active: inner.active,
        tabs: inner
            .tabs
            .iter()
            .map(|tab| Listed {
                id: tab.id,
                title: tab.title.clone(),
                kind: match tab.kind {
                    Kind::Node => "node",
                    Kind::Package => "package",
                    Kind::Module(_) => "module",
                },
                shown: inner.active == Some(tab.id),
                asleep: false,
            })
            .collect(),
    });
    let _ = app.emit_to("main", "tabs-changed", listing);
}

fn logical_size(app: &AppHandle) -> Option<LogicalSize<f64>> {
    let window = app.get_window("main")?;
    let (size, scale) = (window.inner_size().ok()?, window.scale_factor().ok()?);
    Some(size.to_logical(scale))
}

/// Put every view where it belongs: the shell over the whole window at home,
/// or as the strip over the page in front, which alone is shown.
pub fn layout(app: &AppHandle) {
    let Some(size) = logical_size(app) else {
        return;
    };
    let active = active_label(app);
    let labels: Vec<String> = with(app, |inner| {
        inner.tabs.iter().map(|tab| tab.label.clone()).collect()
    });
    let shell = app.get_webview("main");
    match &active {
        Some(active) => {
            let page = Rect {
                position: LogicalPosition::new(0.0, STRIP).into(),
                size: LogicalSize::new(size.width, (size.height - STRIP).max(1.0)).into(),
            };
            if let Some(webview) = app.get_webview(active) {
                let _ = webview.set_bounds(page);
                let _ = webview.show();
            }
            if let Some(shell) = &shell {
                let _ = shell.set_bounds(Rect {
                    position: LogicalPosition::new(0.0, 0.0).into(),
                    size: LogicalSize::new(size.width, STRIP).into(),
                });
                let _ = shell.show();
            }
        }
        None => {
            if let Some(shell) = &shell {
                let _ = shell.set_bounds(Rect {
                    position: LogicalPosition::new(0.0, 0.0).into(),
                    size: LogicalSize::new(size.width, size.height).into(),
                });
                let _ = shell.show();
                let _ = shell.set_focus();
            }
        }
    }
    for label in labels {
        if Some(&label) != active.as_ref()
            && let Some(webview) = app.get_webview(&label)
        {
            let _ = webview.hide();
        }
    }
    web::arrange(app);
    #[cfg(target_os = "linux")]
    lay_out(app);
}

#[cfg(target_os = "linux")]
const SHELL: &str = "netsanctum-shell";
#[cfg(target_os = "linux")]
const PAGE: &str = "netsanctum-page";
#[cfg(target_os = "linux")]
pub const WEB: &str = "netsanctum-web";

/// On Linux the views of a window are packed one under another and share its
/// height, whatever bounds they are given. So once the box has laid them out,
/// the shell, the page in front and a module's web tab are put where they
/// belong. They are told apart by their names; the box needs this only once.
#[cfg(target_os = "linux")]
fn lay_out(app: &AppHandle) {
    use gtk::prelude::*;
    let Some(shell) = app.get_webview("main") else {
        return;
    };
    let app = app.clone();
    let _ = shell.with_webview(move |platform| {
        let shell = platform.inner();
        let Some(stack) = shell
            .parent()
            .and_then(|parent| parent.downcast::<gtk::Box>().ok())
        else {
            return;
        };
        shell.set_widget_name(SHELL);
        if stack.widget_name() != SHELL {
            stack.set_widget_name(SHELL);
            stack.connect_size_allocate(move |stack, area| {
                let seen = |name: &str| {
                    let mut children = stack.children().into_iter();
                    children.find(|child| child.is_visible() && child.widget_name() == name)
                };
                let (x, y, width, height) = (area.x(), area.y(), area.width(), area.height());
                let Some(page) = seen(PAGE) else {
                    if let Some(shell) = seen(SHELL) {
                        shell.size_allocate(&gtk::Allocation::new(x, y, width, height));
                    }
                    return;
                };
                let strip = (STRIP as i32).min(height - 1).max(1);
                if let Some(shell) = seen(SHELL) {
                    shell.size_allocate(&gtk::Allocation::new(x, y, width, strip));
                }
                page.size_allocate(&gtk::Allocation::new(
                    x,
                    y + strip,
                    width,
                    (height - strip).max(1),
                ));
                if let Some(tab) = seen(WEB) {
                    let top = (web::top(&app).round() as i32).clamp(1, (height - strip - 1).max(1));
                    tab.size_allocate(&gtk::Allocation::new(
                        x,
                        y + strip + top,
                        width,
                        (height - strip - top).max(1),
                    ));
                    // Over the page, which goes on under it.
                    if let Some(window) = tab.window() {
                        window.raise();
                    }
                }
            });
        }
        stack.queue_resize();
    });
}

pub fn resize_content_webviews(app: &AppHandle, _size: PhysicalSize<u32>) {
    layout(app);
}

/// The home screen, with every tab kept.
pub fn show_home(app: &AppHandle) {
    let left = with(app, |inner| inner.active.take());
    app.state::<AppState>().set_active_view(ActiveView::Desktop);
    if let Some(left) = left {
        leave(app, left);
    }
    layout(app);
    publish(app);
}

pub fn navigate_back(app: &AppHandle) {
    if let Some(label) = active_label(app)
        && let Some(webview) = app.get_webview(&label)
    {
        let _ = webview.eval("history.back()");
    }
}

/// A button of the strip or of a page, or a key pressed in a page. `from` is
/// the label of the page that asked, if one did.
pub fn handle_chrome_action(app: &AppHandle, action: &str, from: Option<&str>) {
    let Some(window) = app.get_window("main") else {
        return;
    };
    match action {
        "home" | "new-tab" => show_home(app),
        "lock-sealed" => {
            lock_sealed_best_effort(app);
            close_kind(app, &Kind::Package);
        }
        "back" => navigate_back(app),
        "next-tab" => step(app, 1),
        "previous-tab" => step(app, -1),
        "close-tab" => {
            if let Some(label) = from.map(str::to_owned).or_else(|| active_label(app)) {
                close_label(app, &label);
            }
        }
        "minimize" => {
            let _ = window.minimize();
        }
        "maximize" => {
            if window.is_maximized().unwrap_or(false) {
                let _ = window.unmaximize();
            } else {
                let _ = window.maximize();
            }
        }
        "hide" => {
            hide_or_close(app);
        }
        "drag" => {
            let _ = window.start_dragging();
        }
        other => {
            if let Some(place) = other
                .strip_prefix("tab-")
                .and_then(|n| n.parse::<usize>().ok())
                && (1..=9).contains(&place)
            {
                nth(app, place - 1);
            }
        }
    }
}

/// A chrome action asked by a page from its navigation callback, where its own
/// webview must not be closed: carried out a moment later, except the drag,
/// which needs the mouse button still down.
pub fn chrome_action_later(app: &AppHandle, action: String, from: Option<String>) {
    if action == "drag" {
        handle_chrome_action(app, &action, from.as_deref());
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        handle_chrome_action(&app, &action, from.as_deref());
    });
}

/// Keys of the tabs, for the pages: the shell has its own. Sent as chrome
/// actions, which a page could send anyway.
pub const TAB_KEYS_SCRIPT: &str = r#"
  addEventListener("keydown", (event) => {
    if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
    let name = "";
    if (event.key === "Tab") name = event.shiftKey ? "previous-tab" : "next-tab";
    else if (event.key === "PageDown") name = "next-tab";
    else if (event.key === "PageUp") name = "previous-tab";
    else if (event.key === "w" || event.key === "W") name = "close-tab";
    else if (event.key === "t" || event.key === "T") name = "new-tab";
    else if (/^[1-9]$/.test(event.key)) name = "tab-" + event.key;
    if (!name) return;
    event.preventDefault();
    event.stopPropagation();
    location.href = "https://desktop.invalid/chrome-action?action=" + name;
  }, true);
"#;

pub fn hide_or_close(app: &AppHandle) {
    lock_sealed_best_effort(app);
    // A page that may listen does not stay behind a hidden window.
    let listening = with(app, |inner| {
        let active = inner.active?;
        inner
            .tabs
            .iter()
            .find(|tab| tab.id == active && tab.ends_when_left)
            .map(|tab| tab.id)
    });
    if let Some(id) = listening {
        close(app, id);
    }
    let Some(window) = app.get_window("main") else {
        return;
    };
    if app.state::<AppState>().tray_available() {
        let _ = window.hide();
    } else {
        let _ = window.close();
    }
}

/// Forget the gateway's sealed keys without touching anything else. Fired
/// whenever the content views hide, so a sealed package left open does not
/// stay unlocked behind a hidden window — the idle timeout remains as the
/// backstop. Best-effort by design: locking is idempotent, and a missed lock
/// only shortens nothing (the timeout still applies).
fn lock_sealed_best_effort(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(gateway) = app.state::<AppState>().offline_gateway().await {
            gateway.lock_sealed().await;
        }
    });
}

pub fn install_tray(app: &App) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "tray-show", tray_show(), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray-quit", tray_quit(), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let icon = app
        .default_window_icon()
        .expect("default window icon is configured")
        .clone();
    TrayIconBuilder::new()
        .icon(icon)
        .tooltip("Netsanctum Client")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "tray-show" => restore_window(app),
            "tray-quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                restore_window(tray.app_handle());
            }
        })
        .build(app)?;
    app.manage(TrayItems { show, quit });
    Ok(())
}

struct TrayItems {
    show: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

fn tray_show() -> &'static str {
    tr("Открыть", "Open")
}

fn tray_quit() -> &'static str {
    tr("Выйти", "Quit")
}

/// The language was changed while the tray is there.
pub fn translate_tray(app: &AppHandle) {
    if let Some(items) = app.try_state::<TrayItems>() {
        let _ = items.show.set_text(tray_show());
        let _ = items.quit.set_text(tray_quit());
    }
}

fn restore_window(app: &AppHandle) {
    if let Some(window) = app.get_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        match active_label(app) {
            Some(label) => {
                let _ = show(app, &label);
            }
            None => show_home(app),
        }
        let _ = window.set_focus();
    }
}
