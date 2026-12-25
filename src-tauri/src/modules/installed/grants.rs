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

use super::permissions::Permission;
use crate::error::{AppError, AppResult};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Grant {
    fingerprint: String,
    allowed: BTreeSet<Permission>,
}

pub struct Grants {
    path: PathBuf,
    modules: Mutex<BTreeMap<String, Grant>>,
    usage: Usage,
}

/// When each module last used each permission, for the person to see. In a file
/// of its own: losing it takes nothing away and gives nothing.
struct Usage {
    path: PathBuf,
    modules: Mutex<BTreeMap<String, BTreeMap<Permission, u64>>>,
}

/// How far behind the file may be, in seconds. A page may ask many times a second.
const USAGE_STEP: u64 = 60;

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

fn read<T: Default + serde::de::DeserializeOwned>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

impl Grants {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("module-grants.json");
        let modules = Mutex::new(read(&path));
        let usage = data_dir.join("module-usage.json");
        Self {
            path,
            modules,
            usage: Usage {
                modules: Mutex::new(read(&usage)),
                path: usage,
            },
        }
    }

    /// The module has just used what it was allowed.
    pub fn used(&self, id: &str, permissions: &[Permission]) {
        let mut modules = self.usage.modules.lock().expect("module usage lock");
        let (known, now) = (modules.entry(id.to_owned()).or_default(), now());
        let mut stale = false;
        for permission in permissions {
            let last = known.entry(*permission).or_default();
            // The clock may have been set back.
            if now.abs_diff(*last) >= USAGE_STEP {
                *last = now;
                stale = true;
            }
        }
        if stale && let Ok(payload) = serde_json::to_vec_pretty(&*modules) {
            let _ = crate::atomic_file::write(&self.usage.path, &payload);
        }
    }

    /// Seconds since 1970, to within a minute.
    pub fn last_used(&self, id: &str, permission: Permission) -> Option<u64> {
        let modules = self.usage.modules.lock().expect("module usage lock");
        modules.get(id)?.get(&permission).copied()
    }

    pub fn allows(&self, id: &str, fingerprint: &str, permission: Permission) -> bool {
        permission.about().supported && self.is_set(id, fingerprint, permission)
    }

    fn is_set(&self, id: &str, fingerprint: &str, permission: Permission) -> bool {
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
