//! The language of the client. The interface translates itself (`src/lib/i18n.ts`),
//! messages of the core included: they stay Russian here and are looked up in
//! `src/lib/en.json`. Only what the core shows by itself, such as the tray and
//! the bars above a page, is chosen with `tr`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, State};

use crate::error::{AppError, AppResult};
use crate::state::AppState;

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn tr(russian: &'static str, english: &'static str) -> &'static str {
    if ENGLISH.load(Ordering::Relaxed) {
        english
    } else {
        russian
    }
}

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("language.json")
}

/// The saved choice; a missing or damaged file is none, never an error.
fn load(data_dir: &Path) -> Option<String> {
    let bytes = std::fs::read(path(data_dir)).ok()?;
    serde_json::from_slice::<String>(&bytes)
        .ok()
        .filter(|language| is_known(language))
}

fn save(data_dir: &Path, language: &str) -> AppResult<()> {
    let payload =
        serde_json::to_vec(language).map_err(|error| AppError::Storage(error.to_string()))?;
    crate::atomic_file::write(&path(data_dir), &payload)
}

fn is_known(language: &str) -> bool {
    matches!(language, "ru" | "en")
}

/// Before the first window: the tray is made by then.
pub fn setup(data_dir: &Path) {
    ENGLISH.store(load(data_dir).as_deref() == Some("en"), Ordering::Relaxed);
}

#[tauri::command]
pub fn get_language(state: State<'_, AppState>) -> Option<String> {
    load(state.data_dir())
}

#[tauri::command]
pub fn set_language(app: AppHandle, state: State<'_, AppState>, language: String) -> AppResult<()> {
    if !is_known(&language) {
        return Err(AppError::Internal("unknown language".into()));
    }
    if load(state.data_dir()).as_deref() != Some(language.as_str()) {
        save(state.data_dir(), &language)?;
    }
    ENGLISH.store(language == "en", Ordering::Relaxed);
    #[cfg(not(mobile))]
    crate::window_chrome::translate_tray(&app);
    #[cfg(target_os = "android")]
    crate::mobile_node::set_language(&app, &language)?;
    #[cfg(all(mobile, not(target_os = "android")))]
    let _ = app;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_known_choice_and_ignores_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), None);
        save(dir.path(), "en").unwrap();
        assert_eq!(load(dir.path()).as_deref(), Some("en"));
        std::fs::write(path(dir.path()), "\"de\"").unwrap();
        assert_eq!(load(dir.path()), None);
        std::fs::write(path(dir.path()), "{").unwrap();
        assert_eq!(load(dir.path()), None);
    }
}
