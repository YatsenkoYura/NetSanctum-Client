//! What the sites of the web window give to save. A file first arrives in
//! `modules/<id>/downloads`, and once whole it is moved into a package of the
//! library: one for everything, until the person takes some files out into
//! packages of their own. So nothing from a site ever lies on the disk as a
//! file the system would open, and a package travels like any other.
//!
//! In the directory `<id>.part` is the contents and `<id>.json` says it is
//! whole. The engine of each platform writes them (`web.rs`, `WebTabs` in
//! `NodeViewPlugin.kt`); everything after that is here.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Manager};

use super::storage;
use crate::error::{AppError, AppResult};
use crate::nsp_store::{self, PackageInsert, PackageRecord};
use crate::nsp2::{NspError, NspReader, NspWriter, UnlockedNsp};

/// At once, for one module.
const MAX_ARRIVING: usize = 20;
/// Between two attempts to pack what could not be packed, on a full disk say.
const RETRY: Duration = Duration::from_secs(30);
const MAX_TITLE: usize = 64;

/// Packages are rewritten one at a time.
static PACKING: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct File {
    pub id: String,
    pub name: String,
    /// The host it came from. The whole address may hold a key to the file, and
    /// a package is made to be given to others.
    pub site: String,
    pub size: u64,
    pub mime: String,
    /// Seconds since 1970.
    pub at: u64,
}

/// `<id>.json` next to a file that has arrived whole.
#[derive(Debug, Deserialize, Serialize)]
struct Arrived {
    name: String,
    site: String,
    at: u64,
}

/// In the index of a package made here.
#[derive(Debug, Deserialize, Serialize)]
struct Contents {
    module: String,
    files: Vec<File>,
}

#[derive(Debug, Serialize)]
pub struct Package {
    pub id: String,
    pub title: String,
    pub size: u64,
    pub added_at: u64,
    /// Where new files go.
    pub main: bool,
    pub files: Vec<File>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    /// Into another package, or into a new one named `title`.
    Move {
        package: String,
        files: Vec<String>,
        to: Option<String>,
        #[serde(default)]
        title: String,
    },
    Remove {
        package: String,
        files: Vec<String>,
    },
    /// Out of the package, to a place the person chooses.
    Export {
        package: String,
        file: String,
    },
}

/// Whose the files are.
#[derive(Clone, Debug)]
pub struct Owner {
    pub data_dir: PathBuf,
    pub module: String,
    pub title: String,
}

fn nsp(error: NspError) -> AppError {
    AppError::Storage(error.to_string())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn random_id() -> AppResult<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| AppError::Internal(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// What the client's gateway says the file is. Only what a page can show and
/// not run: anything else, web pages and SVG included, is plain bytes.
fn mime(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn size_text(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KB", "MB"] {
        if size < 1024.0 {
            return format!("{size:.0} {unit}");
        }
        size /= 1024.0;
    }
    format!("{size:.1} GB")
}

/// The page the package opens with in the library.
fn page(title: &str, files: &[File]) -> String {
    let mut list = String::new();
    for file in files {
        let address = format!("/files/{}", file.id);
        let shown = match file.mime.split('/').next() {
            Some("image") => format!("<img src=\"{address}\" loading=\"lazy\" alt=\"\">"),
            Some("video") => format!("<video src=\"{address}\" controls preload=\"none\"></video>"),
            Some("audio") => format!("<audio src=\"{address}\" controls preload=\"none\"></audio>"),
            _ => String::new(),
        };
        list.push_str(&format!(
            "<li><b>{}</b><small>{} · {}</small>{shown}</li>\n",
            escape(&file.name),
            size_text(file.size),
            escape(&file.site),
        ));
    }
    let title = escape(title);
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
         <title>{title}</title><style>:root{{color-scheme:dark}}body{{margin:0;background:#050807;color:#e9eeec;\
         font:14px/1.5 ui-monospace,monospace}}main{{margin:0 auto;max-width:760px;padding:24px 16px}}\
         ul{{display:grid;gap:12px;padding:0;list-style:none}}li{{display:grid;gap:6px;padding:12px;\
         border:1px solid #1f2a28;overflow-wrap:anywhere}}small{{color:#859290}}\
         img,video{{max-width:100%;max-height:70vh}}audio{{width:100%}}</style>\
         <main><h1>{title}</h1><ul>\n{list}</ul></main>"
    )
}

// ---------- the directory where files arrive ----------

fn directory(owner: &Owner) -> AppResult<PathBuf> {
    Ok(super::directory(&owner.data_dir, &owner.module)?.join("downloads"))
}

fn part(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{id}.part"))
}

fn arrived_path(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{id}.json"))
}

/// Files that have arrived whole and are in no package yet.
fn arrived(directory: &Path) -> Vec<(String, Arrived)> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let mut found: Vec<_> = entries
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_suffix(".json")?;
            let about = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
            part(directory, id)
                .is_file()
                .then(|| (id.to_owned(), about))
        })
        .collect();
    found.sort_by(|left: &(String, Arrived), right| {
        (left.1.at, &left.0).cmp(&(right.1.at, &right.0))
    });
    found
}

fn mark_arrived(directory: &Path, id: &str, name: &str, site: &str) -> AppResult<()> {
    let about = Arrived {
        name: name.to_owned(),
        site: site.to_owned(),
        at: now(),
    };
    let bytes = serde_json::to_vec(&about).map_err(storage)?;
    crate::atomic_file::write(&arrived_path(directory, id), &bytes)
}

/// What an earlier run of the client left unfinished.
fn sweep(directory: &Path) {
    let whole: Vec<_> = arrived(directory).into_iter().map(|(id, _)| id).collect();
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let id = name.split('.').next().unwrap_or_default();
        if name != MAIN && !whole.iter().any(|known| known == id) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ---------- packages ----------

/// Holds the `package_id` of the package new files go to.
const MAIN: &str = "main";

struct Open {
    record: PackageRecord,
    package_id: String,
    revision: i64,
    title: String,
    contents: Contents,
    reader: UnlockedNsp,
}

fn open_package(owner: &Owner, record: PackageRecord) -> Option<Open> {
    if record.is_sealed || record.module_id.as_deref() != Some(&owner.module) {
        return None;
    }
    let reader = NspReader::open(&record.file_path).ok()?.unlock(None).ok()?;
    let contents: Contents =
        serde_json::from_value(reader.index.package.0.get("saved")?.clone()).ok()?;
    (contents.module == owner.module).then(|| Open {
        package_id: record.package_id.clone().unwrap_or_default(),
        revision: record.package_revision.unwrap_or(0),
        title: record.package_title.clone().unwrap_or_default(),
        contents,
        reader,
        record,
    })
}

/// The packages made here, the newest revision of each.
fn open_all(owner: &Owner) -> AppResult<Vec<Open>> {
    let mut found: Vec<Open> = Vec::new();
    for record in nsp_store::list_packages(&owner.data_dir)? {
        let Some(open) = open_package(owner, record) else {
            continue;
        };
        match found
            .iter_mut()
            .find(|known| known.package_id == open.package_id)
        {
            Some(known) if known.revision < open.revision => *known = open,
            Some(_) => {}
            None => found.push(open),
        }
    }
    Ok(found)
}

fn main_id(owner: &Owner) -> Option<String> {
    std::fs::read_to_string(directory(owner).ok()?.join(MAIN)).ok()
}

fn take(packages: &mut Vec<Open>, id: &str) -> AppResult<Open> {
    let place = packages
        .iter()
        .position(|open| open.record.container_id == id);
    place
        .map(|place| packages.swap_remove(place))
        .ok_or_else(|| AppError::InvalidPackage("нет такого пакета загрузок".into()))
}

/// Where the contents of a file are now.
enum Source {
    Arrived(PathBuf),
    /// In one of the packages being read, by its place.
    Packed(usize),
}

/// Write a package with these files and put it into the library, in place of
/// `old` if there is one. Until the new one is whole, the old one stays.
fn write_package(
    owner: &Owner,
    package_id: &str,
    title: &str,
    old: Option<(&PackageRecord, i64)>,
    files: Vec<(File, Source)>,
    readers: &mut [&mut UnlockedNsp],
) -> AppResult<PackageRecord> {
    let mut container = [0u8; 16];
    getrandom::fill(&mut container).map_err(|error| AppError::Internal(error.to_string()))?;
    let container_id: String = container.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = nsp_store::unsealed_file_path(
        &owner.data_dir.join("packages"),
        &owner.module,
        "downloads",
        &container_id,
    );
    let written = (|| -> AppResult<Vec<File>> {
        let mut writer =
            NspWriter::with_options(&path, false, None, None, 65536, 3, 1, Some(container))
                .map_err(nsp)?;
        let mut listed = Vec::with_capacity(files.len());
        for (mut file, source) in files {
            let mut size = 0u64;
            writer
                .add_unsealed(&format!("/files/{}", file.id), &file.mime, |sink| {
                    let mut count = |chunk: &[u8]| {
                        size += chunk.len() as u64;
                        sink(chunk)
                    };
                    match source {
                        Source::Arrived(path) => {
                            let mut input = std::fs::File::open(path)?;
                            let mut buffer = vec![0; 256 * 1024];
                            loop {
                                let read = input.read(&mut buffer)?;
                                if read == 0 {
                                    return Ok(());
                                }
                                count(&buffer[..read])?;
                            }
                        }
                        Source::Packed(place) => {
                            let reader = &mut readers[place];
                            let blob = reader.index.entry(&format!("/files/{}", file.id))?.blob_id;
                            reader.stream_blob_id(blob, count)
                        }
                    }
                })
                .map_err(nsp)?;
            file.size = size;
            listed.push(file);
        }
        writer
            .add_bytes(
                "/index.html",
                page(title, &listed).as_bytes(),
                "text/html; charset=utf-8",
                "asset",
                "content",
            )
            .map_err(nsp)?;
        let revision = old.map_or(1, |(_, revision)| revision + 1);
        writer
            .finish(json!({
                "package_id": package_id,
                "package_title": title,
                "package_revision": revision,
                "module_id": owner.module,
                "module_title": owner.title,
                "root_url": "/index.html",
                "saved": Contents { module: owner.module.clone(), files: listed.clone() },
            }))
            .map_err(nsp)?;
        Ok(listed)
    })();
    if let Err(error) = written {
        let mut unfinished = path.clone().into_os_string();
        unfinished.push(".tmp");
        let _ = std::fs::remove_file(unfinished);
        return Err(error);
    }
    let about = std::fs::metadata(&path).map_err(storage)?;
    let changed = about.modified().ok();
    let changed = changed.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    let metadata = nsp_store::read_package_metadata(&path);
    let (record, _) = nsp_store::upsert_package(
        &owner.data_dir,
        &PackageInsert {
            container_id,
            file_path: path,
            is_sealed: false,
            file_size: about.len(),
            file_mtime_ms: changed.map_or(0, |time| time.as_millis() as u64),
            added_at: old.map(|(record, _)| record.added_at),
            display_alias: old.and_then(|(record, _)| record.display_alias.clone()),
            node_origin: None,
            package_id: metadata.package_id,
            package_revision: metadata.package_revision,
            package_title: metadata.package_title,
            module_id: metadata.module_id,
            module_title: metadata.module_title,
            root_url: metadata.root_url,
            runtime_sha256: metadata.runtime_sha256,
            group_name: old.and_then(|(record, _)| record.group_name.clone()),
        },
    )?;
    if let Some((old, _)) = old {
        nsp_store::delete_package(&owner.data_dir, &old.container_id)?;
    }
    Ok(record)
}

/// The files that stay, or no package at all if none do.
fn keep_only(owner: &Owner, mut open: Open, gone: &[String]) -> AppResult<()> {
    let files: Vec<_> = std::mem::take(&mut open.contents.files)
        .into_iter()
        .filter(|file| !gone.contains(&file.id))
        .map(|file| (file, Source::Packed(0)))
        .collect();
    if files.is_empty() {
        // Windows does not delete a file somebody reads.
        drop(open.reader);
        return nsp_store::delete_package(&owner.data_dir, &open.record.container_id);
    }
    let Open {
        record,
        package_id,
        revision,
        title,
        mut reader,
        ..
    } = open;
    write_package(
        owner,
        &package_id,
        &title,
        Some((&record, revision)),
        files,
        &mut [&mut reader],
    )
    .map(|_| ())
}

/// Move everything that has arrived into the main package. True if there was
/// anything.
pub fn pack(owner: &Owner) -> AppResult<bool> {
    let _one = PACKING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let directory = directory(owner)?;
    let mut waiting = arrived(&directory);
    if waiting.is_empty() {
        return Ok(false);
    }
    let mut packages = open_all(owner)?;
    // Packed already, and the client was closed before it said so.
    let packed = |id: &str| {
        packages
            .iter()
            .any(|open| open.contents.files.iter().any(|file| file.id == id))
    };
    let (done, new): (Vec<_>, Vec<_>) = waiting.drain(..).partition(|(id, _)| packed(id));
    let mut ids: Vec<String> = done.into_iter().map(|(id, _)| id).collect();
    if !new.is_empty() {
        let main = main_id(owner);
        let place = packages
            .iter()
            .position(|open| Some(&open.package_id) == main.as_ref());
        let mut old = place.map(|place| packages.swap_remove(place));
        let mut files: Vec<(File, Source)> = Vec::new();
        if let Some(open) = &mut old {
            let kept = std::mem::take(&mut open.contents.files);
            files.extend(kept.into_iter().map(|file| (file, Source::Packed(0))));
        }
        for (id, about) in new {
            let file = File {
                name: crate::modules::lan::files::clean_component(&about.name),
                mime: String::new(),
                site: about.site,
                size: 0,
                at: about.at,
                id: id.clone(),
            };
            let file = File {
                mime: mime(&file.name).into(),
                ..file
            };
            files.push((file, Source::Arrived(part(&directory, &id))));
            ids.push(id);
        }
        match old {
            Some(mut open) => {
                let old = Some((&open.record, open.revision));
                let readers = &mut [&mut open.reader];
                write_package(owner, &open.package_id, &open.title, old, files, readers)?;
            }
            None => {
                let package_id = format!("downloads_{}", random_id()?);
                let title = crate::i18n::tr("Загрузки", "Downloads");
                // Written down first: without it the package would be there and
                // the next file would start another.
                crate::atomic_file::write(&directory.join(MAIN), package_id.as_bytes())?;
                write_package(owner, &package_id, title, None, files, &mut [])?;
            }
        }
    }
    for id in ids {
        let _ = std::fs::remove_file(arrived_path(&directory, &id));
        let _ = std::fs::remove_file(part(&directory, &id));
    }
    Ok(true)
}

pub fn list(owner: &Owner) -> AppResult<Vec<Package>> {
    let main = main_id(owner);
    let mut found: Vec<Package> = open_all(owner)?
        .into_iter()
        .map(|open| Package {
            main: Some(&open.package_id) == main.as_ref(),
            title: open.record.display_alias.unwrap_or(open.title),
            id: open.record.container_id,
            size: open.record.file_size,
            added_at: open.record.added_at,
            files: open.contents.files,
        })
        .collect();
    found.sort_by_key(|package| (!package.main, std::cmp::Reverse(package.added_at)));
    Ok(found)
}

/// Every one of `files` has to be there: a stale page must not half succeed.
fn check_files(open: &Open, files: &[String]) -> AppResult<()> {
    let known = |id: &String| open.contents.files.iter().any(|file| &file.id == id);
    if files.is_empty() || !files.iter().all(known) {
        return Err(AppError::InvalidPackage("нет такого файла".into()));
    }
    Ok(())
}

pub fn remove(owner: &Owner, package: &str, files: &[String]) -> AppResult<()> {
    let _one = PACKING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let open = take(&mut open_all(owner)?, package)?;
    check_files(&open, files)?;
    keep_only(owner, open, files)
}

/// First the package that gets the files, then the one that loses them: if the
/// second fails, a file is in both, never in none.
pub fn move_files(
    owner: &Owner,
    package: &str,
    files: &[String],
    to: Option<&str>,
    title: &str,
) -> AppResult<()> {
    let _one = PACKING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut packages = open_all(owner)?;
    let mut from = take(&mut packages, package)?;
    check_files(&from, files)?;
    let moved = from
        .contents
        .files
        .iter()
        .filter(|file| files.contains(&file.id))
        .map(|file| (file.clone(), Source::Packed(0)));
    match to {
        Some(to) => {
            let mut target = take(&mut packages, to)?;
            let present = std::mem::take(&mut target.contents.files);
            let mut all: Vec<_> = moved.collect();
            all.retain(|(file, _)| !present.iter().any(|known| known.id == file.id));
            let mut joined: Vec<_> = present
                .into_iter()
                .map(|file| (file, Source::Packed(1)))
                .collect();
            joined.append(&mut all);
            write_package(
                owner,
                &target.package_id,
                &target.title,
                Some((&target.record, target.revision)),
                joined,
                &mut [&mut from.reader, &mut target.reader],
            )?;
        }
        None => {
            let title: String = title.chars().filter(|c| !c.is_control()).collect();
            let title: String = title.trim().chars().take(MAX_TITLE).collect();
            let title = if title.is_empty() {
                crate::i18n::tr("Загрузки", "Downloads").to_owned()
            } else {
                title
            };
            let package_id = format!("downloads_{}", random_id()?);
            let readers = &mut [&mut from.reader];
            write_package(owner, &package_id, &title, None, moved.collect(), readers)?;
        }
    }
    keep_only(owner, from, files)
}

pub fn file_name(owner: &Owner, package: &str, file: &str) -> AppResult<String> {
    let open = take(&mut open_all(owner)?, package)?;
    let found = open
        .contents
        .files
        .into_iter()
        .find(|known| known.id == file);
    // The index may come from someone else's package.
    found
        .map(|file| crate::modules::lan::files::clean_component(&file.name))
        .ok_or_else(|| AppError::InvalidPackage("нет такого файла".into()))
}

/// The contents of one file, whole or not at all.
pub fn extract(owner: &Owner, package: &str, file: &str, destination: &Path) -> AppResult<()> {
    let mut open = take(&mut open_all(owner)?, package)?;
    check_files(&open, &[file.to_owned()])?;
    let parent = destination
        .parent()
        .ok_or_else(|| AppError::Storage("неверное место файла".into()))?;
    let mut output = tempfile::Builder::new();
    // Private like any temporary file otherwise, and this one is the person's.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        output.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut output = output.tempfile_in(parent).map_err(storage)?;
    let entry = open.reader.index.entry(&format!("/files/{file}"));
    let blob = entry.map_err(nsp)?.blob_id;
    open.reader
        .stream_blob_id(blob, |chunk| Ok(output.write_all(chunk)?))
        .map_err(nsp)?;
    output.as_file().sync_all().map_err(storage)?;
    output
        .persist(destination)
        .map_err(|error| storage(error.error))?;
    Ok(())
}

// ---------- what is arriving now ----------

/// A file on its way, as the page sees it.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub received: u64,
    /// Zero when the site does not say.
    #[serde(default)]
    pub total: u64,
    /// Why it is not going on.
    #[serde(default)]
    pub error: Option<String>,
    /// Whole, and being moved into the package.
    #[serde(default)]
    pub packing: bool,
}

type Allowed = Arc<dyn Fn() -> bool + Send + Sync>;

struct Module {
    owner: Owner,
    allowed: Allowed,
    items: Vec<Item>,
    packing: bool,
    failed: Option<(Instant, String)>,
    /// Grows when the packages change by themselves.
    saved: u64,
}

#[derive(Default)]
pub struct Arriving(Mutex<HashMap<String, Module>>);

fn with<T>(app: &AppHandle, module: &str, work: impl FnOnce(&mut Module) -> T) -> Option<T> {
    let arriving = app.state::<Arriving>();
    let mut modules = arriving.0.lock().expect("arriving files lock");
    modules.get_mut(module).map(work)
}

/// Called with every request of the page, so that downloads go by what is
/// allowed now, for the package that is installed now.
pub fn attend(app: &AppHandle, owner: &Owner, allowed: Allowed) {
    let arriving = app.state::<Arriving>();
    let mut modules = arriving.0.lock().expect("arriving files lock");
    if let Some(module) = modules.get_mut(&owner.module) {
        module.allowed = allowed;
        return;
    }
    if let Ok(directory) = directory(owner) {
        sweep(&directory);
    }
    modules.insert(
        owner.module.clone(),
        Module {
            owner: owner.clone(),
            allowed,
            items: Vec::new(),
            packing: false,
            failed: None,
            saved: 0,
        },
    );
}

/// The directory for the engine to write into, if the module may save files.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn place(app: &AppHandle, module: &str) -> Option<PathBuf> {
    with(app, module, |state| {
        let directory = directory(&state.owner).ok()?;
        ((state.allowed)() && std::fs::create_dir_all(&directory).is_ok()).then_some(directory)
    })?
}

/// The host of an address, also of `blob:https://example.com/…`.
fn site(url: &str) -> String {
    let parsed = url::Url::parse(url.strip_prefix("blob:").unwrap_or(url));
    let host = parsed
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    host.unwrap_or_default()
}

/// A site gives a file. Where to write it, or nothing if it is refused; the
/// page sees why.
#[cfg(not(mobile))]
pub fn begin(app: &AppHandle, module: &str, name: &str, url: &str) -> Option<(String, PathBuf)> {
    let id = random_id().ok()?;
    with(app, module, |state| {
        let arriving = state.items.iter().filter(|item| item.error.is_none());
        let refused = if !(state.allowed)() {
            Some("Чтобы сохранять файлы, включите «Добавлять пакеты NSP»")
        } else if arriving.count() >= MAX_ARRIVING {
            Some("Слишком много загрузок сразу")
        } else {
            None
        };
        let directory = directory(&state.owner).ok()?;
        std::fs::create_dir_all(&directory).ok()?;
        // The oldest failures make room for the new.
        while state.items.len() >= 2 * MAX_ARRIVING {
            let old = state.items.iter().position(|item| item.error.is_some())?;
            state.items.remove(old);
        }
        state.items.push(Item {
            id: id.clone(),
            name: crate::modules::lan::files::clean_component(name),
            site: site(url),
            error: refused.map(str::to_owned),
            ..Item::default()
        });
        refused
            .is_none()
            .then(|| (id.clone(), part(&directory, &id)))
    })?
}

#[cfg(target_os = "linux")]
pub fn progress(app: &AppHandle, module: &str, id: &str, received: u64, total: u64) {
    with(app, module, |state| {
        if let Some(item) = state.items.iter_mut().find(|item| item.id == id) {
            (item.received, item.total) = (received, total);
        }
    });
}

/// The engine is done with it, one way or the other.
#[cfg(not(mobile))]
pub fn finish(app: &AppHandle, module: &str, id: &str, whole: bool) {
    with(app, module, |state| {
        let Ok(directory) = directory(&state.owner) else {
            return;
        };
        let place = state.items.iter().position(|item| item.id == id);
        let outcome = match place {
            Some(place) if whole => {
                let item = &state.items[place];
                mark_arrived(&directory, id, &item.name, &item.site)
                    .map(|()| drop(state.items.remove(place)))
                    .map_err(|error| error.to_string())
            }
            // Stopped by the person: nothing to say.
            None => Err(String::new()),
            Some(_) => Err("Связь с сайтом прервалась".to_owned()),
        };
        if let Err(error) = outcome {
            let _ = std::fs::remove_file(part(&directory, id));
            if let Some(item) = place.and_then(|place| state.items.get_mut(place)) {
                item.error = Some(error);
            }
        }
    });
    collect(app, module);
}

/// Take it off the list. True if it was still arriving.
#[cfg(not(mobile))]
pub fn forget(app: &AppHandle, module: &str, id: &str) -> bool {
    with(app, module, |state| {
        let place = state.items.iter().position(|item| item.id == id);
        place.is_some_and(|place| state.items.remove(place).error.is_none())
    })
    .unwrap_or(false)
}

/// Everything on its way and how many times the packages have changed. `engine`
/// is what a phone keeps count of by itself.
pub fn status(app: &AppHandle, module: &str, engine: Vec<Item>) -> (Vec<Item>, u64) {
    collect(app, module);
    with(app, module, |state| {
        let mut items = engine;
        items.extend(state.items.iter().cloned());
        let waiting = directory(&state.owner).map(|directory| arrived(&directory));
        for (id, about) in waiting.unwrap_or_default() {
            if items.iter().any(|item| item.id == id) {
                continue;
            }
            items.push(Item {
                id,
                name: about.name,
                site: about.site,
                error: state.failed.as_ref().map(|(_, error)| error.clone()),
                packing: true,
                ..Item::default()
            });
        }
        (items, state.saved)
    })
    .unwrap_or_default()
}

/// Pack what has arrived, away from the caller.
fn collect(app: &AppHandle, module: &str) {
    let owner = with(app, module, |state| {
        let rest = state.failed.as_ref();
        let early = rest.is_some_and(|(at, _)| at.elapsed() < RETRY);
        let waiting = directory(&state.owner).map(|directory| !arrived(&directory).is_empty());
        if state.packing || early || !waiting.unwrap_or(false) || !(state.allowed)() {
            return None;
        }
        state.packing = true;
        Some(state.owner.clone())
    });
    let Some(Some(owner)) = owner else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        close_sessions(&app, &owner, None).await;
        let module = owner.module.clone();
        let packed = super::blocking(move || pack(&owner)).await;
        with(&app, &module, |state| {
            state.packing = false;
            state.saved += 1;
            state.failed = packed
                .as_ref()
                .err()
                .map(|error| (Instant::now(), error.to_string()));
        });
        use tauri::Emitter;
        let _ = app.emit_to("main", "library-updated", ());
        // Something may have arrived in the meantime.
        if matches!(packed, Ok(true)) {
            collect_later(app, module);
        }
    });
}

fn collect_later(app: AppHandle, module: String) {
    tauri::async_runtime::spawn(async move { collect(&app, &module) });
}

/// A package about to be rewritten may be open in the isolated view, which on
/// Windows would keep its file. `None` is the main one.
pub async fn close_sessions(app: &AppHandle, owner: &Owner, packages: Option<Vec<String>>) {
    let owner = owner.clone();
    let packages = match packages {
        Some(packages) => packages,
        None => super::blocking(move || {
            let main = list(&owner)?.into_iter().find(|package| package.main);
            Ok(main.map(|package| package.id).into_iter().collect())
        })
        .await
        .unwrap_or_default(),
    };
    for id in packages {
        super::api::end_session(app.clone(), id).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> (tempfile::TempDir, Owner) {
        let data = tempfile::tempdir().unwrap();
        let owner = Owner {
            data_dir: data.path().to_owned(),
            module: "browser".into(),
            title: "Браузер".into(),
        };
        std::fs::create_dir_all(directory(&owner).unwrap()).unwrap();
        (data, owner)
    }

    fn arrive(owner: &Owner, id: &str, name: &str, bytes: &[u8]) {
        let directory = directory(owner).unwrap();
        std::fs::write(part(&directory, id), bytes).unwrap();
        mark_arrived(&directory, id, name, "example.com").unwrap();
    }

    fn names(package: &Package) -> Vec<&str> {
        package.files.iter().map(|file| &*file.name).collect()
    }

    fn contents(owner: &Owner, package: &str, file: &str) -> Vec<u8> {
        let place = owner.data_dir.join("out");
        extract(owner, package, file, &place).unwrap();
        std::fs::read(place).unwrap()
    }

    #[test]
    fn everything_goes_into_one_package_until_it_is_split() {
        let (_data, owner) = owner();
        assert!(!pack(&owner).unwrap());
        let large = vec![7u8; 700_000];
        arrive(&owner, "a", "a.txt", b"first");
        arrive(&owner, "b", "b.bin", &large);
        assert!(pack(&owner).unwrap());
        arrive(&owner, "c", "../../c.html", b"<script>");
        arrive(&owner, "d", "again.txt", b"first");
        assert!(pack(&owner).unwrap());

        let all = list(&owner).unwrap();
        assert_eq!(all.len(), 1);
        assert!(all[0].main);
        assert_eq!(
            names(&all[0]),
            ["a.txt", "b.bin", ".._.._c.html", "again.txt"]
        );
        assert_eq!(all[0].files[2].mime, "application/octet-stream");
        assert_eq!(all[0].files[1].size, large.len() as u64);
        assert_eq!(contents(&owner, &all[0].id, "b"), large);
        assert_eq!(contents(&owner, &all[0].id, "d"), b"first");
        // Only the package is left: neither old revisions nor what arrived.
        let left = std::fs::read_dir(directory(&owner).unwrap()).unwrap();
        assert_eq!(left.count(), 1);
        let packages = owner.data_dir.join("packages/browser");
        assert_eq!(std::fs::read_dir(&packages).unwrap().count(), 1);
        assert_eq!(nsp_store::list_packages(&owner.data_dir).unwrap().len(), 1);

        move_files(&owner, &all[0].id, &["b".into()], None, " Большой ").unwrap();
        let two = list(&owner).unwrap();
        assert_eq!(names(&two[0]), ["a.txt", ".._.._c.html", "again.txt"]);
        assert_eq!((two[1].title.as_str(), two[1].main), ("Большой", false));
        assert_eq!(contents(&owner, &two[1].id, "b"), large);

        // New files still go to the main one, and a package can be put back.
        arrive(&owner, "e", "e.png", b"png");
        pack(&owner).unwrap();
        let two = list(&owner).unwrap();
        assert_eq!(two[0].files.len(), 4);
        move_files(&owner, &two[1].id, &["b".into()], Some(&two[0].id), "").unwrap();
        let one = list(&owner).unwrap();
        assert_eq!((one.len(), one[0].files.len()), (1, 5));
        assert_eq!(contents(&owner, &one[0].id, "b"), large);
    }

    #[test]
    fn the_last_file_takes_the_package_with_it() {
        let (_data, owner) = owner();
        arrive(&owner, "a", "a", b"1");
        arrive(&owner, "b", "b", b"2");
        pack(&owner).unwrap();
        let id = |owner: &Owner| list(owner).unwrap()[0].id.clone();
        assert!(remove(&owner, &id(&owner), &["a".into(), "x".into()]).is_err());
        assert!(remove(&owner, &id(&owner), &[]).is_err());
        remove(&owner, &id(&owner), &["a".into()]).unwrap();
        assert_eq!(names(&list(&owner).unwrap()[0]), ["b"]);
        remove(&owner, &id(&owner), &["b".into()]).unwrap();
        assert!(list(&owner).unwrap().is_empty());
        arrive(&owner, "c", "c", b"3");
        pack(&owner).unwrap();
        assert!(list(&owner).unwrap()[0].main);
    }

    #[test]
    fn names_and_groups_given_in_the_library_stay() {
        let (_data, owner) = owner();
        arrive(&owner, "a", "a", b"1");
        pack(&owner).unwrap();
        let id = list(&owner).unwrap()[0].id.clone();
        nsp_store::rename_package(&owner.data_dir, &id, "Моё").unwrap();
        nsp_store::set_package_group(&owner.data_dir, &id, Some("Группа")).unwrap();
        arrive(&owner, "b", "b", b"2");
        pack(&owner).unwrap();
        let record = &nsp_store::list_packages(&owner.data_dir).unwrap()[0];
        assert_eq!(record.display_alias.as_deref(), Some("Моё"));
        assert_eq!(record.group_name.as_deref(), Some("Группа"));
    }

    #[test]
    fn an_interrupted_run_loses_nothing_and_repeats_nothing() {
        let (_data, owner) = owner();
        arrive(&owner, "a", "a", b"1");
        pack(&owner).unwrap();
        // Closed after the package was written, before the file was deleted.
        arrive(&owner, "a", "a", b"1");
        pack(&owner).unwrap();
        assert_eq!(list(&owner).unwrap()[0].files.len(), 1);

        let place = directory(&owner).unwrap();
        std::fs::write(part(&place, "half"), b"hal").unwrap();
        arrive(&owner, "whole", "w", b"w");
        sweep(&place);
        assert!(!part(&place, "half").exists());
        pack(&owner).unwrap();
        let all = list(&owner).unwrap();
        assert_eq!((all.len(), all[0].files.len()), (1, 2));
    }

    #[test]
    fn packages_of_others_are_not_touched() {
        let (_data, owner) = owner();
        arrive(&owner, "a", "a", b"1");
        pack(&owner).unwrap();
        let id = list(&owner).unwrap()[0].id.clone();
        let other = Owner {
            module: "other".into(),
            ..owner.clone()
        };
        assert!(list(&other).unwrap().is_empty());
        assert!(remove(&other, &id, &["a".into()]).is_err());
        assert!(extract(&other, &id, "a", &other.data_dir.join("x")).is_err());
    }

    #[test]
    fn a_name_cannot_break_the_page() {
        let file = File {
            id: "a".into(),
            name: "<img onerror=x>\".png".into(),
            site: "a&b".into(),
            size: 2048,
            mime: "image/png".into(),
            at: 0,
        };
        let html = page("<b>", &[file]);
        assert!(html.contains("&lt;img onerror=x&gt;&quot;.png"));
        assert!(html.contains("2 KB · a&amp;b"));
        assert!(!html.contains("<b>\n"));
        assert_eq!(site("blob:https://a.b/123"), "a.b");
        assert_eq!(site("data:text/plain,x"), "");
    }
}
