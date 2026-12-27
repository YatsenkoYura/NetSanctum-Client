//! Client modules: optional features that the rest of the client does not know
//! by name. This file is about the ones compiled in; the ones installed from a
//! file are in `installed`.
//!
//! A module lives in its own directory, implements [`ClientModule`] and is
//! listed once in [`MODULES`]. Its commands are named `<id>_*` and reach it
//! through [`route`], which refuses them while the module is switched off, so
//! no module has to check that itself. See `docs/client-modules.md`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::ipc::Invoke;
use tauri::{AppHandle, Manager, State, Wry};

use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub mod devices;
pub mod installed;
pub mod lan;

/// Every module of this build. The order is not shown anywhere: the interface
/// has its own list in `src/modules/index.ts`, with the same ids.
static MODULES: &[&dyn ClientModule] = &[&lan::LanModule, &devices::DevicesModule];

pub trait ClientModule: Sync {
    /// Lowercase letters and digits; also the prefix of the module's commands.
    fn id(&self) -> &'static str;

    /// Runs at every start, enabled or not, before anything else touches the
    /// data directory: clear what an interrupted run left behind.
    fn prepare(&self, _data_dir: &Path) {}

    /// Put the module's state into the app. Nothing may start working here: a
    /// module begins when the person asks it to.
    fn setup(&self, app: &AppHandle);

    /// The client started with the module on, or it was switched on again: go on
    /// with what the person left running, if the module has such a thing.
    fn resume(&self, _app: &AppHandle) {}

    /// Run one of the module's commands; `false` if there is no such command.
    fn handle(&self, invoke: Invoke<Wry>) -> bool;

    /// The module was switched off: end everything it is doing.
    fn stop(&self, app: &AppHandle);
}

/// Which modules are switched off. Only those are stored, so a module that
/// arrives with an update is on.
#[derive(Debug, Default, Deserialize, Serialize)]
struct Stored {
    disabled: BTreeSet<String>,
}

pub struct ModuleSettings {
    path: PathBuf,
    stored: Mutex<Stored>,
}

impl ModuleSettings {
    /// A missing or damaged file means the defaults, never an error.
    fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("modules.json");
        let stored = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            stored: Mutex::new(stored),
        }
    }

    fn is_enabled(&self, id: &str) -> bool {
        !self
            .stored
            .lock()
            .expect("module settings lock")
            .disabled
            .contains(id)
    }

    fn set_enabled(&self, id: &str, enabled: bool) -> AppResult<()> {
        let mut stored = self.stored.lock().expect("module settings lock");
        let mut disabled = stored.disabled.clone();
        if enabled {
            disabled.remove(id);
        } else {
            disabled.insert(id.to_owned());
        }
        let next = Stored { disabled };
        let payload = serde_json::to_vec_pretty(&next)
            .map_err(|error| AppError::Storage(error.to_string()))?;
        crate::atomic_file::write(&self.path, &payload)?;
        *stored = next;
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct ModuleState {
    id: String,
    enabled: bool,
    /// Absent for a module compiled into the client.
    installed: Option<installed::Installed>,
}

fn find(id: &str) -> Option<&'static dyn ClientModule> {
    MODULES.iter().copied().find(|module| module.id() == id)
}

/// The module a command belongs to, by the part before the first `_`.
fn owner(command: &str) -> Option<&'static dyn ClientModule> {
    find(command.split_once('_')?.0)
}

pub fn prepare(data_dir: &Path) {
    installed::prepare(data_dir);
    for module in MODULES {
        module.prepare(data_dir);
    }
}

pub fn setup(app: &AppHandle, data_dir: &Path) {
    app.manage(ModuleSettings::load(data_dir));
    app.manage(installed::Installer::default());
    app.manage(installed::Shown::default());
    #[cfg(not(mobile))]
    app.manage(installed::web::WebWindow::default());
    app.manage(installed::saved::Arriving::default());
    app.manage(Arc::new(installed::grants::Grants::load(data_dir)));
    app.manage(Arc::new(installed::sync::Syncing::default()));
    tauri::async_runtime::spawn(installed::sync::run(app.clone()));
    tauri::async_runtime::spawn(installed::background::start_all(app.clone()));
    for module in MODULES {
        module.setup(app);
        if is_enabled(app, module.id()) {
            module.resume(app);
        }
    }
}

/// Send a command to its module, or to the client's own handler.
pub fn route(invoke: Invoke<Wry>, core: impl Fn(Invoke<Wry>) -> bool) -> bool {
    let Some(module) = owner(invoke.message.command()) else {
        return core(invoke);
    };
    let enabled = invoke
        .message
        .webview_ref()
        .state::<ModuleSettings>()
        .is_enabled(module.id());
    if !enabled {
        invoke.resolver.reject(AppError::ModuleDisabled);
        return true;
    }
    module.handle(invoke)
}

/// For a module whose start takes time: whether it was switched off meanwhile.
pub fn is_enabled(app: &AppHandle, id: &str) -> bool {
    app.state::<ModuleSettings>().is_enabled(id)
}

#[tauri::command]
pub fn list_modules(
    state: State<'_, AppState>,
    settings: State<'_, ModuleSettings>,
    grants: State<'_, Arc<installed::grants::Grants>>,
    syncing: State<'_, Arc<installed::sync::Syncing>>,
) -> Vec<ModuleState> {
    MODULES
        .iter()
        .map(|module| (module.id().to_owned(), None))
        .chain(
            installed::list(state.data_dir(), &grants)
                .into_iter()
                .map(|(id, mut installed)| {
                    installed.sync_error = syncing.status(&id).error;
                    (id, Some(installed))
                }),
        )
        .map(|(id, installed)| ModuleState {
            enabled: settings.is_enabled(&id),
            id,
            installed,
        })
        .collect()
}

#[tauri::command]
pub async fn set_module_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: State<'_, ModuleSettings>,
    id: String,
    enabled: bool,
) -> AppResult<()> {
    let module = find(&id);
    if module.is_none() && !installed::exists(state.data_dir(), &id) {
        return Err(AppError::ModuleMissing);
    }
    settings.set_enabled(&id, enabled)?;
    match (module, enabled) {
        (Some(module), false) => module.stop(&app),
        (None, false) => {
            installed::close(&app, &state, &id).await;
            installed::background::stop(&app, &id).await;
        }
        (None, true) => installed::background::start(&app, &id).await,
        (Some(module), true) => module.resume(&app),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_usable_as_a_command_prefix() {
        let ids: BTreeSet<_> = MODULES.iter().map(|module| module.id()).collect();
        assert_eq!(ids.len(), MODULES.len());
        for id in ids {
            assert!(!id.is_empty());
            assert!(
                id.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            );
        }
    }

    #[test]
    fn commands_go_to_their_module_and_the_rest_to_the_client() {
        assert_eq!(owner("lan_start").map(|module| module.id()), Some("lan"));
        for command in ["bootstrap", "language_set", "list_modules", "lan", "_lan"] {
            assert!(owner(command).is_none(), "{command}");
        }
    }

    #[test]
    fn a_module_is_on_until_switched_off_and_the_choice_is_kept() {
        let data = tempfile::tempdir().unwrap();
        let settings = ModuleSettings::load(data.path());
        assert!(settings.is_enabled("lan"));

        settings.set_enabled("lan", false).unwrap();
        assert!(!settings.is_enabled("lan"));
        let reloaded = ModuleSettings::load(data.path());
        assert!(!reloaded.is_enabled("lan"));
        assert!(reloaded.is_enabled("new"));

        reloaded.set_enabled("lan", true).unwrap();
        assert!(ModuleSettings::load(data.path()).is_enabled("lan"));
    }

    #[test]
    fn a_damaged_settings_file_means_the_defaults() {
        let data = tempfile::tempdir().unwrap();
        std::fs::write(data.path().join("modules.json"), b"{").unwrap();
        assert!(ModuleSettings::load(data.path()).is_enabled("lan"));
    }
}
