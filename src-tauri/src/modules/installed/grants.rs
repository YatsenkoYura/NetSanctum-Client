//! What the person has allowed each installed module. Nothing is allowed until
//! they switch it on, and every request of a module is checked against this.
//!
//! A grant is for one exact package. Packages are not signed, so a file with
//! the same id may come from anyone: after an update everything is off again.
//!
//! Whatever cannot be read or matched counts as "not allowed".

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::package::Permission;
use crate::error::{AppError, AppResult};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Grant {
    fingerprint: String,
    allowed: BTreeSet<Permission>,
}

pub struct Grants {
    path: PathBuf,
    modules: Mutex<BTreeMap<String, Grant>>,
}

impl Grants {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("module-grants.json");
        let modules = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            modules: Mutex::new(modules),
        }
    }

    pub fn allows(&self, id: &str, fingerprint: &str, permission: Permission) -> bool {
        self.modules
            .lock()
            .expect("module grants lock")
            .get(id)
            .is_some_and(|grant| {
                grant.fingerprint == fingerprint && grant.allowed.contains(&permission)
            })
    }

    pub fn set(
        &self,
        id: &str,
        fingerprint: &str,
        permission: Permission,
        allowed: bool,
    ) -> AppResult<()> {
        self.change(!allowed, |modules| {
            let grant = modules.entry(id.to_owned()).or_default();
            if grant.fingerprint != fingerprint {
                *grant = Grant {
                    fingerprint: fingerprint.to_owned(),
                    allowed: BTreeSet::new(),
                };
            }
            if allowed {
                grant.allowed.insert(permission);
            } else {
                grant.allowed.remove(&permission);
            }
        })
    }

    pub fn forget(&self, id: &str) -> AppResult<()> {
        self.change(true, |modules| {
            modules.remove(id);
        })
    }

    /// Taking away works at once, even if it cannot be saved; giving works only
    /// once it is saved.
    fn change(
        &self,
        takes_away: bool,
        edit: impl FnOnce(&mut BTreeMap<String, Grant>),
    ) -> AppResult<()> {
        let mut modules = self.modules.lock().expect("module grants lock");
        let mut next = modules.clone();
        edit(&mut next);
        if takes_away {
            *modules = next.clone();
        }
        let payload = serde_json::to_vec_pretty(&next)
            .map_err(|error| AppError::Storage(error.to_string()))?;
        crate::atomic_file::write(&self.path, &payload)?;
        *modules = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORAGE: Permission = Permission::Storage;

    #[test]
    fn nothing_is_allowed_until_switched_on_and_the_choice_is_kept() {
        let data = tempfile::tempdir().unwrap();
        let grants = Grants::load(data.path());
        assert!(!grants.allows("a", "one", STORAGE));
        grants.set("a", "one", STORAGE, true).unwrap();
        let grants = Grants::load(data.path());
        assert!(grants.allows("a", "one", STORAGE));
        assert!(!grants.allows("b", "one", STORAGE));
        grants.set("a", "one", STORAGE, false).unwrap();
        assert!(!Grants::load(data.path()).allows("a", "one", STORAGE));
    }

    #[test]
    fn a_grant_is_for_one_package_only() {
        let data = tempfile::tempdir().unwrap();
        let grants = Grants::load(data.path());
        grants.set("a", "one", STORAGE, true).unwrap();
        assert!(!grants.allows("a", "two", STORAGE));
        // Touching the new package does not carry the old choice over.
        grants.set("a", "two", STORAGE, false).unwrap();
        assert!(!grants.allows("a", "one", STORAGE));
        assert!(!grants.allows("a", "two", STORAGE));
    }

    #[test]
    fn a_damaged_file_allows_nothing() {
        let data = tempfile::tempdir().unwrap();
        for damaged in [
            "{",
            r#"{"a": true}"#,
            r#"{"a": {"fingerprint": "one", "allowed": ["storage", "everything"]}}"#,
        ] {
            std::fs::write(data.path().join("module-grants.json"), damaged).unwrap();
            assert!(!Grants::load(data.path()).allows("a", "one", STORAGE));
        }
    }

    #[test]
    fn without_a_disk_access_can_be_taken_away_but_not_given() {
        let data = tempfile::tempdir().unwrap();
        let grants = Grants::load(data.path());
        grants.set("a", "one", STORAGE, true).unwrap();
        // A directory in place of the file: replacing it fails.
        std::fs::remove_file(&grants.path).unwrap();
        std::fs::create_dir_all(grants.path.join("busy")).unwrap();
        assert!(grants.set("b", "one", STORAGE, true).is_err());
        assert!(!grants.allows("b", "one", STORAGE));
        assert!(grants.set("a", "one", STORAGE, false).is_err());
        assert!(!grants.allows("a", "one", STORAGE));
    }
}
