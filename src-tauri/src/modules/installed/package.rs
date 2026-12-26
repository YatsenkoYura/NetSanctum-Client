//! A module package: an unsealed NSP2 container whose index carries a
//! `client_module` object. Everything in it is checked before it is installed.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::permissions::Permission;
use crate::error::{AppError, AppResult};
use crate::nsp2::{NspReader, UnlockedNsp};

/// Goes up when a package needs something an older client would get wrong.
const FORMAT: u32 = 1;
pub const MAX_PACKAGE: u64 = 64 * 1024 * 1024;
const MAX_UNPACKED: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Manifest {
    format: u32,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub version: String,
    /// The page the module opens with.
    pub entry: String,
    /// What it asks for, and in its own words why.
    #[serde(default)]
    pub permissions: BTreeMap<Permission, String>,
    /// Where on the node it goes with `node.read` and `node.write`: `/api/drive/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node: Vec<String>,
    /// The collections of records that `sync` is about; the others stay here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sync: Vec<String>,
    /// The sites `internet` reaches, each an origin: `https://api.example.com`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internet: Vec<String>,
}

fn refuse(reason: impl std::fmt::Display) -> AppError {
    AppError::InvalidModule(reason.to_string())
}

pub fn is_valid_id(id: &str) -> bool {
    (2..=32).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && !id.ends_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn is_text(value: &str, max: usize) -> bool {
    value.chars().count() <= max && !value.chars().any(char::is_control)
}

impl Manifest {
    fn check(&self) -> AppResult<()> {
        if !is_valid_id(&self.id) {
            return Err(refuse("id: строчные латинские буквы, цифры и дефис"));
        }
        if self.title.trim().is_empty() || !is_text(&self.title, 60) {
            return Err(refuse("нет названия, или оно слишком длинное"));
        }
        if !is_text(&self.description, 300) {
            return Err(refuse("слишком длинное описание"));
        }
        if self.version.trim().is_empty() || !is_text(&self.version, 32) {
            return Err(refuse("нет версии"));
        }
        if !self.entry.starts_with('/')
            || self.entry.starts_with("//")
            || self.entry.contains(['#', '\\'])
        {
            return Err(refuse("неверный адрес начальной страницы"));
        }
        for (permission, reason) in &self.permissions {
            if reason.trim().is_empty() || !is_text(reason, 200) {
                let title = permission.about().title;
                return Err(refuse(format!("«{title}»: не сказано, зачем")));
            }
        }
        let node = [Permission::NodeRead, Permission::NodeWrite];
        let asks = node.iter().any(|one| self.permissions.contains_key(one));
        if asks == self.node.is_empty()
            || self.node.len() > 8
            || !self
                .node
                .iter()
                .all(|prefix| super::node::is_prefix(prefix))
        {
            return Err(refuse("доступ к узлу и список его адресов не сходятся"));
        }
        let asks = self.permissions.contains_key(&Permission::Sync);
        if asks == self.sync.is_empty()
            || (asks && !self.permissions.contains_key(&Permission::Storage))
            || self.sync.len() > 16
            || !self.sync.iter().all(|name| super::records::is_name(name))
        {
            return Err(refuse(
                "для синхронизации нужны список коллекций и разрешение хранить данные",
            ));
        }
        let asks = self.permissions.contains_key(&Permission::Internet);
        if asks == self.internet.is_empty()
            || self.internet.len() > 8
            || !self
                .internet
                .iter()
                .all(|origin| super::internet::is_origin(origin))
        {
            return Err(refuse("доступ в интернет и список его адресов не сходятся"));
        }
        Ok(())
    }
}

fn open(path: &Path) -> AppResult<UnlockedNsp> {
    let reader = NspReader::open(path).map_err(refuse)?;
    if reader.inspect().sealed {
        return Err(refuse("пакет с паролем не может быть модулем"));
    }
    reader.unlock(None).map_err(refuse)
}

/// Whether the file says it is a module, valid or not.
pub fn is_module(path: &Path) -> bool {
    open(path).is_ok_and(|package| package.index.package.0.get("client_module").is_some())
}

pub fn read_manifest(path: &Path) -> AppResult<Manifest> {
    manifest_of(&open(path)?)
}

/// Stands for the exact contents: the index holds the hash of every file, and
/// `verify` has compared them.
pub fn fingerprint(path: &Path) -> AppResult<String> {
    let hash = open(path)?.footer.index_hash_or_salt;
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn manifest_of(package: &UnlockedNsp) -> AppResult<Manifest> {
    let value = package
        .index
        .package
        .0
        .get("client_module")
        .ok_or_else(|| refuse("это офлайн-пакет, а не модуль"))?;
    // Checked first: a newer format may not parse at all.
    if value.get("format").and_then(|format| format.as_u64()) != Some(FORMAT.into()) {
        return Err(refuse("нужна другая версия клиента"));
    }
    let manifest: Manifest = serde_json::from_value(value.clone()).map_err(refuse)?;
    manifest.check()?;
    Ok(manifest)
}

/// The full check before installing: every file is read and matches its hash.
pub fn verify(path: &Path) -> AppResult<Manifest> {
    let mut package = open(path)?;
    let manifest = manifest_of(&package)?;
    let unpacked = package
        .index
        .blobs
        .iter()
        .try_fold(0_u64, |sum, blob| sum.checked_add(blob.raw_len));
    if unpacked.is_none_or(|size| size > MAX_UNPACKED) {
        return Err(refuse("слишком большой"));
    }
    let entries: Vec<(String, String)> = package
        .index
        .entries
        .iter()
        .map(|entry| (entry.url.clone(), entry.mime.clone()))
        .collect();
    if !entries
        .iter()
        .any(|(url, mime)| *url == manifest.entry && mime.starts_with("text/html"))
    {
        return Err(refuse("нет начальной страницы"));
    }
    for (url, _) in entries {
        if url.starts_with(super::api::PREFIX) {
            return Err(refuse("файл занимает адрес клиента"));
        }
        package.read_blob(&url).map_err(refuse)?;
    }
    Ok(manifest)
}
