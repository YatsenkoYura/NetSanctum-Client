//! The node's interface theme, as the last connected node reported it.
//!
//! A node page carries its theme as `--ns-*` CSS variables on `<html>`. The
//! node webview reads the colour and header-style ones and reports them here; the shell keeps
//! the last report on disk and paints itself with it, so the window around the
//! node matches the node and not a palette of its own.
//!
//! The report comes from a page on the node, so it is data, not trust: only
//! `--ns-black`, `--ns-white`, `--ns-zinc-*` and `--ns-teal-*` are accepted, as
//! three channel numbers, plus the few variables in `is_style_value`, each in
//! its own narrow shape. Anything else is dropped before it can reach a
//! stylesheet.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Runtime};

use crate::error::{AppError, AppResult};

const STEPS: [&str; 11] = [
    "50", "100", "200", "300", "400", "500", "600", "700", "800", "900", "950",
];

/// The node's own default. The shell's palette is already that look, so a node
/// on it clears the override instead of repainting the shell in zinc.
const NATIVE_THEME: &str = "brutal";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Theme {
    pub id: String,
    pub vars: BTreeMap<String, String>,
}

pub struct ThemeStore {
    path: PathBuf,
}

impl ThemeStore {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join("theme.json"),
        }
    }

    /// The saved theme; a missing or damaged file is no theme, never an error.
    pub fn load(&self) -> Theme {
        std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Theme>(&bytes).ok())
            .map(|theme| Theme {
                vars: sanitize(theme.vars),
                ..theme
            })
            .unwrap_or_default()
    }

    pub fn save(&self, theme: &Theme) -> AppResult<()> {
        let payload =
            serde_json::to_vec(theme).map_err(|error| AppError::Storage(error.to_string()))?;
        crate::atomic_file::write(&self.path, &payload)
    }
}

fn is_allowed_name(name: &str) -> bool {
    match name.strip_prefix("--ns-") {
        Some("black" | "white") => true,
        Some(rest) => ["zinc-", "teal-"].iter().any(|prefix| {
            rest.strip_prefix(prefix)
                .is_some_and(|n| STEPS.contains(&n))
        }),
        None => false,
    }
}

fn is_channels(value: &str) -> bool {
    let parts: Vec<&str> = value.split(' ').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| part.parse::<u8>().is_ok() && part.len() <= 3)
}

/// The header's typeface, letter case, tracking and corners.
fn is_style_value(name: &str, value: &str) -> bool {
    let is_number = |text: &str| {
        !text.is_empty() && text.len() <= 6 && text.chars().all(|c| c.is_ascii_digit() || c == '.')
    };
    match name {
        "--ns-font-system-mono" => {
            !value.is_empty()
                && value.len() <= 128
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " ,-\"'".contains(c))
        }
        "--ns-uppercase" => matches!(value, "uppercase" | "none"),
        "--ns-tracking-scale" => is_number(value),
        "--ns-radius" => value.strip_suffix("px").is_some_and(is_number),
        _ => false,
    }
}

pub fn sanitize(vars: BTreeMap<String, String>) -> BTreeMap<String, String> {
    vars.into_iter()
        .filter(|(name, value)| {
            (is_allowed_name(name) && is_channels(value)) || is_style_value(name, value)
        })
        .collect()
}

/// Build the theme a node page reported: `theme=<id>` plus one `--ns-*` pair per variable.
pub fn from_report(pairs: impl Iterator<Item = (String, String)>) -> Theme {
    let mut id = String::new();
    let mut vars = BTreeMap::new();
    for (key, value) in pairs {
        if key == "theme" {
            id = value.chars().take(32).collect();
        } else {
            vars.insert(key, value.trim().to_owned());
        }
    }
    let vars = if id == NATIVE_THEME {
        BTreeMap::new()
    } else {
        sanitize(vars)
    };
    Theme { id, vars }
}

/// Record a report from the node page and tell the shell, if it changed anything.
pub fn handle_report<R: Runtime>(app: &AppHandle<R>, store: &ThemeStore, report: Theme) {
    // A page that reported nothing usable (an old node, a stripped page) must
    // not wipe the theme the last good report left.
    if report.id.is_empty() || (report.id != NATIVE_THEME && report.vars.is_empty()) {
        return;
    }
    if store.load() == report {
        return;
    }
    if let Err(error) = store.save(&report) {
        eprintln!("[theme] could not save the theme: {error}");
        return;
    }
    let _ = app.emit("theme-changed", &report);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(items: &[(&str, &str)]) -> impl Iterator<Item = (String, String)> {
        items
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn keeps_only_known_colour_variables() {
        let theme = from_report(pairs(&[
            ("theme", "nord"),
            ("--ns-zinc-950", "46 52 64"),
            ("--ns-teal-400", "136 192 208"),
            ("--ns-black", "36 41 51"),
            ("--ns-zinc-999", "1 2 3"),
            ("--ns-font-sans", "Inter"),
            ("background", "1 2 3"),
        ]));
        assert_eq!(theme.id, "nord");
        assert_eq!(theme.vars.len(), 3);
    }

    #[test]
    fn refuses_values_that_are_not_three_channels() {
        let theme = from_report(pairs(&[
            ("theme", "nord"),
            ("--ns-zinc-50", "1 2 3; background:url(x)"),
            ("--ns-zinc-100", "1 2 300"),
            ("--ns-zinc-200", "1 2"),
            ("--ns-zinc-300", "1 2 3"),
        ]));
        assert_eq!(theme.vars.keys().collect::<Vec<_>>(), ["--ns-zinc-300"]);
    }

    #[test]
    fn keeps_header_style_only_in_its_own_shape() {
        let theme = from_report(pairs(&[
            ("theme", "nord"),
            ("--ns-font-system-mono", "\"Inter\", system-ui, sans-serif"),
            ("--ns-uppercase", "none"),
            ("--ns-tracking-scale", "0"),
            ("--ns-radius", "8px"),
        ]));
        assert_eq!(theme.vars.len(), 4);
        let theme = from_report(pairs(&[
            ("theme", "nord"),
            ("--ns-font-system-mono", "url(x); color: red"),
            ("--ns-uppercase", "capitalize"),
            ("--ns-tracking-scale", "calc(1)"),
            ("--ns-radius", "8em"),
        ]));
        assert!(theme.vars.is_empty());
    }

    #[test]
    fn the_native_theme_clears_the_override() {
        let theme = from_report(pairs(&[("theme", "brutal"), ("--ns-zinc-950", "9 9 11")]));
        assert_eq!(theme.id, "brutal");
        assert!(theme.vars.is_empty());
    }
}
