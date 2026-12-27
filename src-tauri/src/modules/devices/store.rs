//! What this device keeps about itself and the ones it trusts: `devices.json`,
//! readable by the user alone. The private key is in it: the vault may be
//! locked when a trusted device calls.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{AppError, AppResult};
use crate::modules::lan::channel;

/// What a trusted device may do here. Each is given on this device, to one
/// device, and everything is off until it is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Right {
    /// See the battery, the free space and the model.
    Info,
    /// See what is playing and control it, the volume included.
    Media,
    /// See the open tabs with all that is in them, and use them.
    Tabs,
    /// Hear what is around it, to find it.
    Microphone,
    /// See what is around it.
    Camera,
    /// Ring and speak out loud here.
    Speaker,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Trusted {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub allows: BTreeSet<Right>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Stored {
    /// The person left it running: it starts with the client.
    #[serde(default)]
    on: bool,
    #[serde(default)]
    name: Option<String>,
    private: String,
    public: String,
    #[serde(default)]
    trusted: Vec<Trusted>,
    /// Where this one listens, kept so the others find it again after a restart.
    #[serde(default)]
    port: Option<u16>,
    /// Where each trusted device was last.
    #[serde(default)]
    places: BTreeMap<String, (String, u16)>,
}

pub struct Store {
    path: PathBuf,
    stored: Mutex<Stored>,
}

/// The id of a device is the hash of its public key: whoever proves to hold the
/// key is the device, so the id is all there is to remember.
pub fn id_of(public: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"netsanctum-device-id");
    hash.update(public);
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

impl Store {
    /// A missing or damaged file is a device that trusts nobody.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("devices.json");
        let stored = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            stored: Mutex::new(stored),
        }
    }

    fn read<T>(&self, get: impl FnOnce(&Stored) -> T) -> T {
        get(&self.stored.lock().expect("devices store lock"))
    }

    /// Nothing changes unless it reached the disk.
    fn change(&self, change: impl FnOnce(&mut Stored)) -> AppResult<()> {
        let mut stored = self.stored.lock().expect("devices store lock");
        let mut next = stored.clone();
        change(&mut next);
        let bytes =
            serde_json::to_vec_pretty(&next).map_err(|e| AppError::Storage(e.to_string()))?;
        crate::atomic_file::write(&self.path, &bytes)?;
        *stored = next;
        Ok(())
    }

    /// The private key and this device's id; made at the first use.
    pub fn identity(&self) -> AppResult<(Vec<u8>, String)> {
        let kept = self.read(|stored| {
            let private = BASE64.decode(&stored.private).ok()?;
            let public = BASE64.decode(&stored.public).ok()?;
            (private.len() == 32 && public.len() == 32).then(|| (private, id_of(&public)))
        });
        if let Some(kept) = kept {
            return Ok(kept);
        }
        let (private, public) = channel::generate_keys()?;
        self.change(|stored| {
            stored.private = BASE64.encode(&private);
            stored.public = BASE64.encode(&public);
        })?;
        Ok((private, id_of(&public)))
    }

    pub fn is_on(&self) -> bool {
        self.read(|stored| stored.on)
    }

    pub fn set_on(&self, on: bool) -> AppResult<()> {
        self.change(|stored| stored.on = on)
    }

    pub fn name(&self) -> Option<String> {
        self.read(|stored| stored.name.clone())
    }

    pub fn set_name(&self, name: String) -> AppResult<()> {
        self.change(|stored| stored.name = Some(name))
    }

    pub fn port(&self) -> Option<u16> {
        self.read(|stored| stored.port)
    }

    pub fn set_port(&self, port: u16) -> AppResult<()> {
        self.change(|stored| stored.port = Some(port))
    }

    pub fn place(&self, id: &str) -> Option<(String, u16)> {
        self.read(|stored| stored.places.get(id).cloned())
    }

    /// Of a trusted device only; written when it has changed.
    pub fn set_place(&self, id: &str, address: &str, port: u16) -> AppResult<()> {
        let place = (address.to_owned(), port);
        if self.find(id).is_none() || self.place(id).as_ref() == Some(&place) {
            return Ok(());
        }
        self.change(|stored| {
            stored.places.insert(id.into(), place);
        })
    }

    pub fn trusted(&self) -> Vec<Trusted> {
        self.read(|stored| stored.trusted.clone())
    }

    /// Some device has this right.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub fn gives(&self, right: Right) -> bool {
        self.read(|stored| stored.trusted.iter().any(|one| one.allows.contains(&right)))
    }

    pub fn find(&self, id: &str) -> Option<Trusted> {
        self.read(|stored| stored.trusted.iter().find(|one| one.id == id).cloned())
    }

    /// Trust a device, with nothing allowed. One known already keeps its rights.
    pub fn trust(&self, id: &str, name: &str) -> AppResult<()> {
        self.change(
            |stored| match stored.trusted.iter_mut().find(|one| one.id == id) {
                Some(known) => known.name = name.into(),
                None => stored.trusted.push(Trusted {
                    id: id.into(),
                    name: name.into(),
                    allows: BTreeSet::new(),
                }),
            },
        )
    }

    pub fn forget(&self, id: &str) -> AppResult<()> {
        self.change(|stored| {
            stored.trusted.retain(|one| one.id != id);
            stored.places.remove(id);
        })
    }

    pub fn allow(&self, id: &str, right: Right, allowed: bool) -> AppResult<()> {
        self.change(|stored| {
            if let Some(known) = stored.trusted.iter_mut().find(|one| one.id == id) {
                if allowed {
                    known.allows.insert(right);
                } else {
                    known.allows.remove(&right);
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_and_the_trust_outlive_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::load(data.path());
        let (private, id) = store.identity().unwrap();
        store.trust("a", "Планшет").unwrap();
        assert!(store.find("a").unwrap().allows.is_empty());
        store.allow("a", Right::Media, true).unwrap();
        // Paired again, it keeps what it was allowed.
        store.trust("a", "Планшет 2").unwrap();

        let again = Store::load(data.path());
        assert_eq!(again.identity().unwrap(), (private, id));
        let known = again.find("a").unwrap();
        assert_eq!(known.name, "Планшет 2");
        assert_eq!(known.allows, BTreeSet::from([Right::Media]));

        again.allow("a", Right::Media, false).unwrap();
        assert!(again.find("a").unwrap().allows.is_empty());
        again.forget("a").unwrap();
        assert!(Store::load(data.path()).find("a").is_none());
    }

    #[test]
    fn a_damaged_file_trusts_nobody() {
        let data = tempfile::tempdir().unwrap();
        std::fs::write(data.path().join("devices.json"), b"{").unwrap();
        let store = Store::load(data.path());
        assert!(store.trusted().is_empty() && !store.is_on());
        store.identity().unwrap();
    }
}
