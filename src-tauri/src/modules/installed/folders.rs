//! Folders the person chose for a module in the system dialog. A page never
//! names a place on the disk: it gets an id and works with paths inside.
//!
//! Symbolic links are neither listed nor followed, so nothing outside a chosen
//! folder is reached through one.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{AppError, AppResult};

fn storage(error: impl std::fmt::Display) -> AppError {
    AppError::Storage(error.to_string())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    File,
    Folder,
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    /// Of the contents; files only.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
    /// False while the disk is not connected or the folder is gone.
    pub available: bool,
}

/// The chosen folders of one module, in `modules/<id>/folders.json`.
pub struct Folders {
    path: PathBuf,
    /// Where the client keeps the token and the packages: never given away.
    private: PathBuf,
    chosen: Mutex<BTreeMap<String, PathBuf>>,
}

impl Folders {
    pub fn load(module_dir: &Path, private: &Path) -> Self {
        let path = module_dir.join("folders.json");
        let chosen = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            private: private.to_owned(),
            chosen: Mutex::new(chosen),
        }
    }

    fn save(&self, chosen: &BTreeMap<String, PathBuf>) -> AppResult<()> {
        let payload = serde_json::to_vec_pretty(chosen).map_err(storage)?;
        crate::atomic_file::write(&self.path, &payload)
    }

    /// Remember a folder the person chose. The same folder keeps its id.
    pub fn add(&self, folder: &Path) -> AppResult<Folder> {
        let folder = folder.canonicalize().map_err(storage)?;
        let private = self.private.canonicalize().map_err(storage)?;
        if !folder.is_dir() || folder.to_str().is_none() {
            return Err(AppError::Storage("это не папка".into()));
        }
        if folder.starts_with(&private) || private.starts_with(&folder) {
            return Err(AppError::Storage(
                "внутри этой папки лежат данные клиента, выберите другую".into(),
            ));
        }
        let mut chosen = self.chosen.lock().expect("module folders lock");
        let known = chosen
            .iter()
            .find(|(_, path)| **path == folder)
            .map(|(id, _)| id.clone());
        let id = match known {
            Some(id) => id,
            None => {
                let mut id = [0u8; 16];
                getrandom::fill(&mut id).map_err(storage)?;
                let id = hex(&id);
                let mut next = chosen.clone();
                next.insert(id.clone(), folder.clone());
                self.save(&next)?;
                *chosen = next;
                id
            }
        };
        Ok(describe(&id, &folder))
    }

    pub fn list(&self) -> Vec<Folder> {
        let chosen = self.chosen.lock().expect("module folders lock");
        chosen.iter().map(|(id, path)| describe(id, path)).collect()
    }

    /// Only the choice is forgotten; the files stay.
    pub fn forget(&self, id: &str) -> AppResult<bool> {
        let mut chosen = self.chosen.lock().expect("module folders lock");
        let mut next = chosen.clone();
        if next.remove(id).is_none() {
            return Ok(false);
        }
        *chosen = next;
        self.save(&chosen)?;
        Ok(true)
    }

    pub fn root(&self, id: &str) -> AppResult<PathBuf> {
        let chosen = self.chosen.lock().expect("module folders lock");
        let path = chosen
            .get(id)
            .ok_or_else(|| AppError::Storage("папка не выбрана".into()))?;
        // The place may have been replaced since: a link would lead elsewhere.
        if path.canonicalize().map_err(storage)? != *path || !path.is_dir() {
            return Err(AppError::Storage("папка перемещена или заменена".into()));
        }
        Ok(path.clone())
    }
}

fn describe(id: &str, path: &Path) -> Folder {
    Folder {
        id: id.to_owned(),
        name: path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned(),
        available: path.is_dir(),
    }
}

/// A place inside `root`, which may not exist yet.
pub fn inside(root: &Path, relative: &str) -> AppResult<PathBuf> {
    let refuse = || AppError::Storage(format!("недопустимый путь: {relative}"));
    if relative.is_empty() || relative.contains(['\\', '\0']) || relative.ends_with('/') {
        return Err(refuse());
    }
    // A stream of a file on Windows.
    if cfg!(windows) && relative.contains(':') {
        return Err(refuse());
    }
    let mut place = root.to_owned();
    for component in Path::new(relative).components() {
        let Component::Normal(part) = component else {
            return Err(refuse());
        };
        place.push(part);
        if std::fs::symlink_metadata(&place).is_ok_and(|meta| meta.is_symlink()) {
            return Err(refuse());
        }
    }
    Ok(place)
}

fn digest(path: &Path) -> AppResult<String> {
    let mut file = std::fs::File::open(path).map_err(storage)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(storage)?;
        if read == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&buffer[..read]);
    }
}

/// Everything in the folder, parents before what is in them.
pub fn scan(root: &Path) -> AppResult<Vec<Entry>> {
    let mut found = Vec::new();
    let mut waiting = vec![(root.to_owned(), String::new())];
    while let Some((directory, prefix)) = waiting.pop() {
        for entry in std::fs::read_dir(directory).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            let kind = entry.file_type().map_err(storage)?;
            let name = entry.file_name();
            // Passing over a name would make it look deleted.
            let name = name.to_str().ok_or_else(|| {
                AppError::Storage(format!("имя не в UTF-8: {}", entry.path().display()))
            })?;
            let path = format!("{prefix}{name}");
            if kind.is_dir() {
                waiting.push((entry.path(), format!("{path}/")));
                found.push(Entry {
                    path,
                    kind: Kind::Folder,
                    size: 0,
                    sha256: None,
                });
            } else if kind.is_file() {
                found.push(Entry {
                    size: entry.metadata().map_err(storage)?.len(),
                    sha256: Some(digest(&entry.path())?),
                    kind: Kind::File,
                    path,
                });
            }
        }
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(found)
}

pub fn make_folder(root: &Path, path: &str) -> AppResult<()> {
    std::fs::create_dir_all(inside(root, path)?).map_err(storage)
}

pub fn remove(root: &Path, path: &str) -> AppResult<()> {
    let place = inside(root, path)?;
    match std::fs::symlink_metadata(&place) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage(error)),
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(place).map_err(storage),
        Ok(_) => std::fs::remove_file(place).map_err(storage),
    }
}

/// Replaces a file at `to`, never a folder.
pub fn rename(root: &Path, from: &str, to: &str) -> AppResult<()> {
    let (from, to) = (inside(root, from)?, inside(root, to)?);
    if to.is_dir() {
        return Err(AppError::Storage("на этом месте папка".into()));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(storage)?;
    }
    std::fs::rename(from, to).map_err(storage)
}

/// A file being received: it appears at its place only complete and with the
/// expected contents.
pub struct Incoming {
    file: tempfile::NamedTempFile,
    hash: Sha256,
    place: PathBuf,
}

impl Incoming {
    pub fn new(root: &Path, path: &str) -> AppResult<Self> {
        let place = inside(root, path)?;
        if place.is_dir() {
            return Err(AppError::Storage("на этом месте папка".into()));
        }
        let parent = place.parent().unwrap_or(root);
        std::fs::create_dir_all(parent).map_err(storage)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(".netsanctum-").suffix(".tmp");
        // An ordinary file of the person, not a private one of the client.
        #[cfg(unix)]
        let file = {
            use std::os::unix::fs::PermissionsExt;
            builder
                .permissions(std::fs::Permissions::from_mode(0o666))
                .tempfile_in(parent)
        };
        #[cfg(not(unix))]
        let file = builder.tempfile_in(parent);
        Ok(Self {
            file: file.map_err(storage)?,
            hash: Sha256::new(),
            place,
        })
    }

    pub fn write(&mut self, bytes: &[u8]) -> AppResult<()> {
        self.hash.update(bytes);
        self.file.write_all(bytes).map_err(storage)
    }

    /// `expected` is the hash the contents must have, if one is known. The
    /// answer is the hash they have.
    pub fn finish(self, expected: Option<&str>) -> AppResult<String> {
        let sha256 = hex(&self.hash.finalize());
        if expected.is_some_and(|expected| expected != sha256) {
            return Err(AppError::Download("содержимое не совпало с хешем".into()));
        }
        self.file.as_file().sync_all().map_err(storage)?;
        self.file.persist(self.place).map_err(storage)?;
        Ok(sha256)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> (tempfile::TempDir, Folders, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let (private, chosen) = (home.path().join("client"), home.path().join("work"));
        std::fs::create_dir_all(private.join("modules/a")).unwrap();
        std::fs::create_dir_all(&chosen).unwrap();
        let folders = Folders::load(&private.join("modules/a"), &private);
        let chosen = chosen.canonicalize().unwrap();
        (home, folders, chosen)
    }

    #[test]
    fn a_chosen_folder_keeps_its_id_until_it_is_forgotten() {
        let (home, folders, chosen) = folders();
        let added = folders.add(&chosen).unwrap();
        assert_eq!(added.name, "work");
        assert_eq!(folders.add(&chosen).unwrap().id, added.id);
        let private = home.path().join("client");
        let again = Folders::load(&private.join("modules/a"), &private);
        assert_eq!(again.root(&added.id).unwrap(), chosen);
        assert!(again.forget(&added.id).unwrap());
        assert!(again.root(&added.id).is_err());
        assert!(chosen.is_dir());
    }

    #[test]
    fn what_holds_the_clients_own_data_cannot_be_chosen() {
        let (home, folders, _) = folders();
        assert!(folders.add(home.path()).is_err());
        assert!(folders.add(&home.path().join("client")).is_err());
        assert!(folders.add(&home.path().join("client/modules")).is_err());
        // The root of the same disk: on Windows "/" may be another one.
        let root = home.path().ancestors().last().unwrap();
        assert!(folders.add(root).is_err());
        assert!(folders.list().is_empty());
    }

    #[test]
    fn paths_stay_inside() {
        let (_home, _, root) = folders();
        for path in [
            "",
            "/etc",
            "..",
            "../a",
            "a/../../b",
            "a\\b",
            "a/",
            "./../a",
            "a\0",
        ] {
            assert!(inside(&root, path).is_err(), "{path:?}");
        }
        assert_eq!(inside(&root, "a/b c.txt").unwrap(), root.join("a/b c.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_listed_or_followed() {
        use std::os::unix::fs::symlink;
        let (home, folders, root) = folders();
        let outside = home.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret"), "x").unwrap();
        symlink(&outside, root.join("dir")).unwrap();
        symlink(outside.join("new"), root.join("dangling")).unwrap();
        assert!(scan(&root).unwrap().is_empty());
        assert!(inside(&root, "dir/secret").is_err());
        assert!(remove(&root, "dir").is_err());
        assert!(Incoming::new(&root, "dangling").is_err());
        assert!(rename(&root, "dir/secret", "got").is_err());
        assert!(outside.join("secret").exists());

        // The chosen folder itself replaced by a link.
        let id = folders.add(&root).unwrap().id;
        std::fs::remove_dir_all(&root).unwrap();
        symlink(&outside, &root).unwrap();
        assert!(folders.root(&id).is_err());
    }

    #[test]
    fn a_file_appears_only_whole_and_right() {
        let (_home, _, root) = folders();
        std::fs::write(root.join("a"), "old").unwrap();
        let right = hex(&Sha256::digest(b"new"));
        let mut wrong = Incoming::new(&root, "a").unwrap();
        wrong.write(b"other").unwrap();
        assert!(wrong.finish(Some(&right)).is_err());
        assert_eq!(std::fs::read(root.join("a")).unwrap(), b"old");
        let mut incoming = Incoming::new(&root, "deep/er/a").unwrap();
        incoming.write(b"new").unwrap();
        incoming.finish(Some(&right)).unwrap();
        let paths: Vec<_> = scan(&root).unwrap().into_iter().map(|e| e.path).collect();
        assert_eq!(paths, ["a", "deep", "deep/er", "deep/er/a"]);
        rename(&root, "deep/er/a", "a").unwrap();
        assert_eq!(std::fs::read(root.join("a")).unwrap(), b"new");
        assert!(rename(&root, "a", "deep").is_err());
    }
}
