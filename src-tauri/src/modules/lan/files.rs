//! Plain files and folders sent between devices, as opposed to library packages.
//!
//! A batch travels as one offer listing every file by its path inside the
//! batch, then as one stream of their contents in that order: many files cost
//! no more than one. The receiver writes them into staging, checks each by its
//! SHA-256, and only then puts them where they belong.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

/// More than this many files in one batch is refused on both sides.
pub const MAX_FILES: usize = 10_000;
const MAX_DEPTH: usize = 32;
const MAX_COMPONENT: usize = 200;
const MAX_PATH: usize = 1_024;

/// One file as the offer lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    /// Its place in the batch: components joined by `/`.
    pub path: String,
    pub size: u64,
}

/// Where an outgoing file's bytes come from.
pub enum Source {
    Path(PathBuf),
    /// Already open: a document the Android picker handed over.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    Open(std::fs::File),
    /// A private copy that is deleted once it is no longer needed.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    Temporary(tempfile::TempPath),
}

pub struct Outgoing {
    pub entry: Entry,
    pub source: Option<Source>,
}

impl Outgoing {
    pub async fn open(&mut self) -> AppResult<tokio::fs::File> {
        let failure = || AppError::Internal(format!("Не удалось открыть «{}»", self.entry.path));
        match self.source.take().ok_or_else(failure)? {
            Source::Path(path) => tokio::fs::File::open(path).await.map_err(|_| failure()),
            Source::Open(file) => Ok(tokio::fs::File::from_std(file)),
            Source::Temporary(path) => {
                let file = tokio::fs::File::open(&path).await.map_err(|_| failure());
                // Unix lets the open file outlive its name; elsewhere the copy
                // is gone with the batch.
                drop(path);
                file
            }
        }
    }
}

/// What a batch is called: the one file or folder, or how many files.
pub fn title(entries: &[Entry]) -> String {
    let tops: HashSet<&str> = entries
        .iter()
        .map(|entry| entry.path.split('/').next().unwrap_or_default())
        .collect();
    match (entries.len(), tops.len()) {
        (1, _) => entries[0].path.clone(),
        (_, 1) => tops.into_iter().next().unwrap_or_default().to_string(),
        (count, _) => format!("{count} {}", files_word(count)),
    }
}

pub fn files_word(count: usize) -> &'static str {
    let (m10, m100) = (count % 10, count % 100);
    if m10 == 1 && m100 != 11 {
        "файл"
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        "файла"
    } else {
        "файлов"
    }
}

/// The batch for files and folders chosen on this device. Folders bring
/// everything inside them under their own name; links are not followed.
pub fn collect(paths: &[PathBuf]) -> AppResult<Vec<Outgoing>> {
    let mut out = Vec::new();
    let mut taken = HashSet::new();
    for path in paths {
        let meta = std::fs::symlink_metadata(path)
            .map_err(|_| AppError::Internal(format!("Нет доступа к {}", path.display())))?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(clean_component)
            .unwrap_or_else(|| "файл".into());
        let name = unique(&name, |candidate| !taken.contains(candidate));
        taken.insert(name.clone());
        if meta.is_dir() {
            walk(path, &name, 1, &mut out)?;
        } else if meta.is_file() {
            push(&mut out, name, meta.len(), path.clone())?;
        }
    }
    if out.is_empty() {
        return Err(AppError::Internal("Среди выбранного нет файлов".into()));
    }
    Ok(out)
}

fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<Outgoing>) -> AppResult<()> {
    if depth > MAX_DEPTH {
        return Err(AppError::Internal(format!(
            "Слишком глубокая папка: {}",
            dir.display()
        )));
    }
    let mut children: Vec<_> = std::fs::read_dir(dir)
        .map_err(|_| AppError::Internal(format!("Нет доступа к {}", dir.display())))?
        .filter_map(Result::ok)
        .collect();
    children.sort_by_key(|child| child.file_name());
    let mut taken = HashSet::new();
    for child in children {
        let Some(name) = child.file_name().to_str().map(clean_component) else {
            continue;
        };
        let name = unique(&name, |candidate| !taken.contains(candidate));
        taken.insert(name.clone());
        let Ok(meta) = std::fs::symlink_metadata(child.path()) else {
            continue;
        };
        let inner = format!("{prefix}/{name}");
        if meta.is_dir() {
            walk(&child.path(), &inner, depth + 1, out)?;
        } else if meta.is_file() {
            push(out, inner, meta.len(), child.path())?;
        }
    }
    Ok(())
}

fn push(out: &mut Vec<Outgoing>, path: String, size: u64, source: PathBuf) -> AppResult<()> {
    if out.len() >= MAX_FILES {
        return Err(AppError::Internal(format!(
            "За раз можно передать не больше {MAX_FILES} файлов"
        )));
    }
    out.push(Outgoing {
        entry: Entry { path, size },
        source: Some(Source::Path(source)),
    });
    Ok(())
}

/// A name that is safe as one path component on every platform.
pub fn clean_component(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim();
    let mut cleaned: String = cleaned.chars().take(MAX_COMPONENT).collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        cleaned = "файл".into();
    }
    // Windows refuses these whatever the extension.
    let stem = cleaned
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        cleaned.insert(0, '_');
    }
    cleaned
}

/// `name`, or `name (2)`, `name (3)`… before the extension, whichever is free.
pub fn unique(name: &str, free: impl Fn(&str) -> bool) -> String {
    if free(name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    (2..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|candidate| free(candidate))
        .expect("an unused name")
}

/// Check what another device offers before anything is written. Every path
/// must stay inside the batch, and no file may also be a folder.
pub fn validate(entries: &[Entry], max_total: u64) -> Option<u64> {
    if entries.is_empty() || entries.len() > MAX_FILES {
        return None;
    }
    let mut files = HashSet::new();
    let mut folders = HashSet::new();
    let mut total: u64 = 0;
    for entry in entries {
        if entry.path.len() > MAX_PATH {
            return None;
        }
        let parts: Vec<&str> = entry.path.split('/').collect();
        if parts.len() > MAX_DEPTH
            || parts
                .iter()
                .any(|part| part.is_empty() || clean_component(part) != *part)
        {
            return None;
        }
        for depth in 1..parts.len() {
            folders.insert(parts[..depth].join("/"));
        }
        if !files.insert(entry.path.as_str()) {
            return None;
        }
        total = total.checked_add(entry.size)?;
    }
    if files.iter().any(|file| folders.contains(*file)) || total > max_total {
        return None;
    }
    Some(total)
}

/// Publishes one received file outside the app (Android's Downloads); gets the
/// staged file and its path in the batch, returns where it went.
pub type Publish = Arc<dyn Fn(&Path, &str) -> AppResult<String> + Send + Sync>;

/// Where accepted files go.
#[derive(Clone)]
pub enum Target {
    Folder(PathBuf),
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    Publish(Publish),
}

/// Move a checked batch out of staging. In a folder, a file or folder that
/// already exists there is never touched: the new one gets a free name.
/// Returns where the batch went, for the notice.
pub fn deliver(staging: &Path, entries: &[Entry], target: &Target) -> AppResult<String> {
    match target {
        Target::Publish(publish) => {
            let mut first = None;
            for entry in entries {
                let location = publish(&staging.join(&entry.path), &entry.path)?;
                first.get_or_insert(location);
            }
            Ok(match (entries.len(), first) {
                (1, Some(location)) => location,
                (_, Some(location)) => location
                    .rsplit_once('/')
                    .map(|(folder, _)| folder.to_string())
                    .unwrap_or(location),
                (_, None) => String::new(),
            })
        }
        Target::Folder(root) => {
            std::fs::create_dir_all(root).map_err(|error| {
                AppError::Storage(format!("Не удалось создать {}: {error}", root.display()))
            })?;
            let mut renamed = std::collections::HashMap::new();
            for entry in entries {
                let top = entry.path.split('/').next().unwrap_or_default().to_string();
                if !renamed.contains_key(&top) {
                    let free = unique(&top, |candidate| !root.join(candidate).exists());
                    renamed.insert(top.clone(), free);
                }
                let rest = &entry.path[top.len()..];
                let destination = root.join(format!("{}{rest}", renamed[&top]));
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| {
                        AppError::Storage(format!(
                            "Не удалось создать {}: {error}",
                            parent.display()
                        ))
                    })?;
                }
                move_file(&staging.join(&entry.path), &destination)?;
            }
            let tops: Vec<&String> = renamed.values().collect();
            Ok(if tops.len() == 1 {
                root.join(tops[0]).display().to_string()
            } else {
                root.display().to_string()
            })
        }
    }
}

fn move_file(from: &Path, to: &Path) -> AppResult<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Another disk: copy, then let staging go.
    std::fs::copy(from, to).map(|_| ()).map_err(|error| {
        AppError::Storage(format!("Не удалось сохранить {}: {error}", to.display()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, size: u64) -> Entry {
        Entry {
            path: path.into(),
            size,
        }
    }

    #[test]
    fn offers_that_leave_the_batch_are_refused() {
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "a//b",
            "a/./b",
            "C:x",
            "a\\b",
            "",
            "a/",
        ] {
            assert!(validate(&[entry(bad, 1)], u64::MAX).is_none(), "{bad}");
        }
        assert!(validate(&[entry("a", 1), entry("a", 1)], u64::MAX).is_none());
        assert!(validate(&[entry("a", 1), entry("a/b", 1)], u64::MAX).is_none());
        assert!(validate(&[entry("a", 5)], 4).is_none());
        assert_eq!(
            validate(
                &[
                    entry("Отпуск/день 1/фото.jpg", 3),
                    entry("Отпуск/заметки.txt", 0)
                ],
                3
            ),
            Some(3)
        );
    }

    #[test]
    fn names_are_made_safe_and_free() {
        assert_eq!(clean_component("a:b?.txt"), "a_b_.txt");
        assert_eq!(clean_component(".."), "файл");
        assert_eq!(clean_component("con.txt"), "_con.txt");
        assert_eq!(
            unique("a.txt", |n| n != "a.txt" && n != "a (2).txt"),
            "a (3).txt"
        );
        assert_eq!(unique("folder", |n| n != "folder"), "folder (2)");
    }

    #[test]
    fn a_folder_keeps_its_shape_and_nothing_is_overwritten() {
        let source = tempfile::tempdir().unwrap();
        let trip = source.path().join("Отпуск");
        std::fs::create_dir_all(trip.join("день 1")).unwrap();
        std::fs::write(trip.join("день 1/фото.jpg"), b"jpg").unwrap();
        std::fs::write(trip.join("пусто.txt"), b"").unwrap();
        let note = source.path().join("note.txt");
        std::fs::write(&note, b"note").unwrap();

        let batch = collect(&[trip.clone(), note.clone()]).unwrap();
        let entries: Vec<Entry> = batch.iter().map(|file| file.entry.clone()).collect();
        assert_eq!(
            entries,
            [
                entry("Отпуск/день 1/фото.jpg", 3),
                entry("Отпуск/пусто.txt", 0),
                entry("note.txt", 4)
            ]
        );
        assert_eq!(title(&entries), "3 файла");
        assert_eq!(title(&entries[..2]), "Отпуск");

        // Staging holds the received copies under their batch paths.
        let staging = tempfile::tempdir().unwrap();
        for item in &entries {
            let path = staging.path().join(&item.path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(source.path().join(&item.path), path).unwrap();
        }
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("note.txt"), b"mine").unwrap();
        deliver(
            staging.path(),
            &entries,
            &Target::Folder(root.path().into()),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(root.path().join("note.txt")).unwrap(),
            b"mine"
        );
        assert_eq!(
            std::fs::read(root.path().join("note (2).txt")).unwrap(),
            b"note"
        );
        assert_eq!(
            std::fs::read(root.path().join("Отпуск/день 1/фото.jpg")).unwrap(),
            b"jpg"
        );
        assert!(root.path().join("Отпуск/пусто.txt").is_file());
    }
}
