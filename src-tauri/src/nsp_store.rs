use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::nsp2::{NspInspect, NspReader};

/// One row of the unified `nsp_packages` registry.
#[derive(Debug, Clone, Serialize)]
pub struct PackageRecord {
    pub container_id: String,
    pub file_path: String,
    pub is_sealed: bool,
    pub file_size: u64,
    pub file_mtime_ms: u64,
    pub added_at: u64,
    pub display_alias: Option<String>,
    pub node_origin: Option<String>,
    pub package_id: Option<String>,
    pub package_revision: Option<i64>,
    pub package_title: Option<String>,
    pub module_id: Option<String>,
    pub module_title: Option<String>,
    pub root_url: Option<String>,
    pub runtime_sha256: Option<String>,
    /// The user's own folder-like label; `None` is "no group".
    pub group_name: Option<String>,
}

/// Metadata extracted from an unsealed NSP index. Sealed containers expose
/// none of these fields — their index is encrypted until unlock.
#[derive(Debug, Clone, Default)]
pub(crate) struct NspMetadata {
    pub package_id: Option<String>,
    pub package_revision: Option<i64>,
    pub package_title: Option<String>,
    pub module_id: Option<String>,
    pub module_title: Option<String>,
    pub root_url: Option<String>,
    pub runtime_sha256: Option<String>,
    pub node_origin: Option<String>,
}

/// A fully described file that is already at its final location. Downloads
/// move the `.part` into place before registering; imports copy first.
#[derive(Debug, Clone)]
pub struct PackageInsert {
    pub container_id: String,
    pub file_path: PathBuf,
    pub is_sealed: bool,
    pub file_size: u64,
    pub file_mtime_ms: u64,
    pub added_at: Option<u64>,
    pub display_alias: Option<String>,
    pub node_origin: Option<String>,
    pub package_id: Option<String>,
    pub package_revision: Option<i64>,
    pub package_title: Option<String>,
    pub module_id: Option<String>,
    pub module_title: Option<String>,
    pub root_url: Option<String>,
    pub runtime_sha256: Option<String>,
    pub group_name: Option<String>,
}

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS nsp_packages (
   container_id TEXT PRIMARY KEY,
   file_path TEXT NOT NULL UNIQUE,
   is_sealed INTEGER NOT NULL CHECK (is_sealed IN (0, 1)),
   file_size INTEGER NOT NULL,
   file_mtime_ms INTEGER NOT NULL,
   added_at INTEGER NOT NULL,
   display_alias TEXT,
   node_origin TEXT,
   package_id TEXT,
   package_revision INTEGER,
   package_title TEXT,
   module_id TEXT,
   module_title TEXT,
   root_url TEXT,
   runtime_sha256 TEXT
) STRICT;";

fn ensure_schema(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(SCHEMA)
        .map_err(|error| AppError::Storage(error.to_string()))?;
    // Libraries made before groups existed lack the column.
    let has_group = conn
        .prepare("SELECT 1 FROM pragma_table_info('nsp_packages') WHERE name = 'group_name'")
        .and_then(|mut statement| statement.exists([]))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    if !has_group {
        conn.execute_batch("ALTER TABLE nsp_packages ADD COLUMN group_name TEXT")
            .map_err(|error| AppError::Storage(error.to_string()))?;
    }
    Ok(())
}

fn open_library(data_dir: &Path) -> AppResult<Connection> {
    fs::create_dir_all(data_dir).map_err(|error| AppError::Storage(error.to_string()))?;
    let connection = Connection::open(data_dir.join("library.sqlite3"))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    ensure_schema(&connection)?;
    Ok(connection)
}

fn sanitize_slug(slug: &str) -> String {
    let sanitized: String = slug
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "package".into()
    } else {
        sanitized
    }
}

fn short_container_id(container_id: &str) -> String {
    container_id.chars().take(8).collect()
}

pub(crate) fn unsealed_file_path(
    packages_dir: &Path,
    module_id: &str,
    slug: &str,
    container_id: &str,
) -> PathBuf {
    let module_dir = packages_dir.join(sanitize_slug(module_id));
    let name = format!(
        "{}__{}.nsp",
        sanitize_slug(slug),
        short_container_id(container_id)
    );
    module_dir.join(name)
}

pub(crate) fn sealed_file_path(packages_dir: &Path, container_id: &str) -> PathBuf {
    packages_dir
        .join("sealed")
        .join(format!("{container_id}.nsp"))
}

fn file_mtime_ms(path: &Path) -> AppResult<u64> {
    let metadata = fs::metadata(path).map_err(|error| AppError::Storage(error.to_string()))?;
    let modified = metadata
        .modified()
        .unwrap_or(SystemTime::now())
        .duration_since(UNIX_EPOCH)
        .map_err(|error| AppError::Storage(error.to_string()))?;
    Ok(modified.as_millis() as u64)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn inspect_nsp(path: &Path) -> AppResult<NspInspect> {
    NspReader::open(path)
        .map(|reader| reader.inspect())
        .map_err(|error| AppError::Storage(error.to_string()))
}

fn json_str(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|item| item.as_str())
        .map(str::to_owned)
}

fn json_revision(value: &serde_json::Value) -> Option<i64> {
    value
        .get("revision")
        .or_else(|| value.get("package_revision"))
        .and_then(|item| item.as_i64())
}

/// Read the public package metadata out of an unsealed index. Both the flat
/// spelling used by the downloader and the nested spelling produced by the
/// Python server are accepted.
pub(crate) fn read_package_metadata(path: &Path) -> NspMetadata {
    let Ok(reader) = NspReader::open(path) else {
        return NspMetadata::default();
    };
    if reader.inspect().sealed {
        return NspMetadata::default();
    }
    let Ok(unlocked) = reader.unlock(None) else {
        return NspMetadata::default();
    };
    let root = &unlocked.index.package.0;
    // Two spellings exist in the wild: the writer flattens package_info into
    // the index root, while the Python producer nests it under `package`.
    // Unwrap the nested object when present so both index layouts expose the
    // same metadata.
    let package = root
        .get("package")
        .filter(|value| value.is_object())
        .unwrap_or(root);
    let module = package.get("module");
    let runtime = root.get("runtime").or_else(|| package.get("runtime"));
    NspMetadata {
        package_id: json_str(package, "package_id").or_else(|| json_str(package, "id")),
        package_title: json_str(package, "package_title").or_else(|| json_str(package, "title")),
        module_id: module
            .and_then(|module| json_str(module, "id"))
            .or_else(|| json_str(package, "module_id")),
        module_title: module
            .and_then(|module| json_str(module, "title"))
            .or_else(|| json_str(package, "module_title")),
        root_url: json_str(package, "root_url"),
        runtime_sha256: runtime
            .and_then(|runtime| json_str(runtime, "sha256"))
            .or_else(|| json_str(package, "runtime_sha256")),
        node_origin: json_str(package, "node_origin").or_else(|| json_str(package, "origin")),
        package_revision: json_revision(package),
    }
}

#[cfg(test)]
pub(crate) fn package_revision(path: &Path) -> Option<i64> {
    read_package_metadata(path).package_revision
}

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<PackageRecord> {
    Ok(PackageRecord {
        container_id: row.get(0)?,
        file_path: row.get(1)?,
        is_sealed: row.get::<_, i32>(2)? == 1,
        file_size: row.get::<_, i64>(3)? as u64,
        file_mtime_ms: row.get::<_, i64>(4)? as u64,
        added_at: row.get::<_, i64>(5)? as u64,
        display_alias: row.get(6)?,
        node_origin: row.get(7)?,
        package_id: row.get(8)?,
        package_revision: row.get(9)?,
        package_title: row.get(10)?,
        module_id: row.get(11)?,
        module_title: row.get(12)?,
        root_url: row.get(13)?,
        runtime_sha256: row.get(14)?,
        group_name: row.get(15)?,
    })
}

const SELECT_COLUMNS: &str = "container_id, file_path, is_sealed, file_size, file_mtime_ms,
    added_at, display_alias, node_origin, package_id, package_revision, package_title,
    module_id, module_title, root_url, runtime_sha256, group_name";

fn get_from(conn: &Connection, container_id: &str) -> AppResult<Option<PackageRecord>> {
    let mut statement = conn
        .prepare(&format!(
            "SELECT {SELECT_COLUMNS} FROM nsp_packages WHERE container_id = ?1"
        ))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    statement
        .query_row(params![container_id], row_to_record)
        .optional()
        .map_err(|error| AppError::Storage(error.to_string()))
}

fn get_by_path(conn: &Connection, path: &str) -> AppResult<Option<PackageRecord>> {
    let mut statement = conn
        .prepare(&format!(
            "SELECT {SELECT_COLUMNS} FROM nsp_packages WHERE file_path = ?1"
        ))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    statement
        .query_row(params![path], row_to_record)
        .optional()
        .map_err(|error| AppError::Storage(error.to_string()))
}

fn get_by_identity(
    conn: &Connection,
    node_origin: &str,
    package_id: &str,
) -> AppResult<Option<PackageRecord>> {
    let mut statement = conn
        .prepare(&format!(
            "SELECT {SELECT_COLUMNS} FROM nsp_packages
             WHERE node_origin = ?1 AND package_id = ?2"
        ))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    statement
        .query_row(params![node_origin, package_id], row_to_record)
        .optional()
        .map_err(|error| AppError::Storage(error.to_string()))
}

fn insert_row(conn: &Connection, insert: &PackageInsert) -> AppResult<()> {
    conn.execute(
        "INSERT INTO nsp_packages
           (container_id, file_path, is_sealed, file_size, file_mtime_ms, added_at,
            display_alias, node_origin, package_id, package_revision, package_title,
            module_id, module_title, root_url, runtime_sha256, group_name)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            insert.container_id,
            insert.file_path.to_string_lossy(),
            if insert.is_sealed { 1 } else { 0 },
            insert.file_size as i64,
            insert.file_mtime_ms as i64,
            insert.added_at.unwrap_or_else(now_ms) as i64,
            insert.display_alias,
            insert.node_origin,
            insert.package_id,
            insert.package_revision,
            insert.package_title,
            insert.module_id,
            insert.module_title,
            insert.root_url,
            insert.runtime_sha256,
            insert.group_name,
        ],
    )
    .map(|_| ())
    .map_err(|error| AppError::Storage(error.to_string()))
}

/// Insert or update one package after its file is at the final location.
/// Returns the stored row plus any old file paths that stopped being
/// referenced. Callers remove those files only after this transaction commits.
pub fn upsert_package(
    data_dir: &Path,
    insert: &PackageInsert,
) -> AppResult<(PackageRecord, Vec<PathBuf>)> {
    let mut conn = open_library(data_dir)?;
    let transaction = conn
        .transaction()
        .map_err(|error| AppError::Storage(error.to_string()))?;
    let new_path = insert.file_path.to_string_lossy().into_owned();
    let previous = get_from(&transaction, &insert.container_id)?;
    let identity = if !insert.is_sealed {
        match (&insert.node_origin, &insert.package_id) {
            (Some(origin), Some(package_id)) => get_by_identity(&transaction, origin, package_id)?,
            _ => None,
        }
    } else {
        None
    };
    let at_path = get_by_path(&transaction, &new_path)?;

    let mut old_paths = Vec::new();
    let mut preserve_added_at = None;
    let mut preserve_alias = None;
    // A new revision of a package replaces its old row but stays where the user put it.
    let preserve_group = [previous.as_ref(), identity.as_ref(), at_path.as_ref()]
        .into_iter()
        .flatten()
        .find_map(|record| record.group_name.clone());

    for previous in [previous.as_ref(), identity.as_ref(), at_path.as_ref()]
        .into_iter()
        .flatten()
    {
        if previous.file_path != new_path {
            old_paths.push(PathBuf::from(&previous.file_path));
        } else if previous.container_id == insert.container_id {
            // The same container was downloaded again: the row already names
            // this exact file, so keep the metadata the user may have set and
            // replace the row below. Leaving it in place and inserting a second
            // one violates UNIQUE(file_path).
            preserve_added_at = Some(previous.added_at);
            preserve_alias = previous.display_alias.clone();
        }
        // Every candidate row must go before the insert, not only the ones
        // that pointed somewhere else.
        transaction
            .execute(
                "DELETE FROM nsp_packages WHERE container_id = ?1",
                params![previous.container_id],
            )
            .map_err(|error| AppError::Storage(error.to_string()))?;
    }

    let mut stored = insert.clone();
    stored.added_at = insert.added_at.or(preserve_added_at);
    if stored.display_alias.is_none() {
        stored.display_alias = preserve_alias;
    }
    if stored.group_name.is_none() {
        stored.group_name = preserve_group;
    }
    insert_row(&transaction, &stored)?;
    let record = get_from(&transaction, &stored.container_id)?
        .ok_or_else(|| AppError::Storage("package registration disappeared".into()))?;
    transaction
        .commit()
        .map_err(|error| AppError::Storage(error.to_string()))?;
    old_paths.sort();
    old_paths.dedup();
    old_paths.retain(|path| path.to_string_lossy() != new_path);
    Ok((record, old_paths))
}

pub fn list_packages(data_dir: &Path) -> AppResult<Vec<PackageRecord>> {
    let conn = open_library(data_dir)?;
    let mut statement = conn
        .prepare(&format!(
            "SELECT {SELECT_COLUMNS} FROM nsp_packages ORDER BY added_at DESC"
        ))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    statement
        .query_map([], row_to_record)
        .map_err(|error| AppError::Storage(error.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| AppError::Storage(error.to_string()))
}

pub fn find_package(data_dir: &Path, container_id: &str) -> AppResult<Option<PackageRecord>> {
    let conn = open_library(data_dir)?;
    get_from(&conn, container_id)
}

pub fn get_package(data_dir: &Path, container_id: &str) -> AppResult<PackageRecord> {
    find_package(data_dir, container_id)?
        .ok_or_else(|| AppError::Storage("package not found".into()))
}

pub fn update_package_stats(
    data_dir: &Path,
    container_id: &str,
    file_size: u64,
    file_mtime_ms: u64,
) -> AppResult<PackageRecord> {
    let conn = open_library(data_dir)?;
    let updated = conn
        .execute(
            "UPDATE nsp_packages SET file_size = ?2, file_mtime_ms = ?3
             WHERE container_id = ?1",
            params![container_id, file_size as i64, file_mtime_ms as i64],
        )
        .map_err(|error| AppError::Storage(error.to_string()))?;
    if updated == 0 {
        return Err(AppError::Storage("package not found".into()));
    }
    get_from(&conn, container_id)?.ok_or_else(|| AppError::Storage("package not found".into()))
}

pub fn rename_sealed_alias(data_dir: &Path, container_id: &str, alias: &str) -> AppResult<()> {
    let alias = alias.trim();
    if alias.is_empty() || alias.len() > 256 {
        return Err(AppError::Storage("invalid package alias".into()));
    }
    let conn = open_library(data_dir)?;
    let rows = conn
        .execute(
            "UPDATE nsp_packages SET display_alias = ?2
             WHERE container_id = ?1 AND is_sealed = 1",
            params![container_id, alias],
        )
        .map_err(|error| AppError::Storage(error.to_string()))?;
    if rows == 0 {
        Err(AppError::Storage("sealed package not found".into()))
    } else {
        Ok(())
    }
}

/// Atomically copy one file into the package tree. Sealed destinations are
/// chmod 0600 on Unix before the rename publishes them.
/// Name a package, whatever its kind. An empty name clears the alias, so the
/// package goes back to the title it came with.
pub fn rename_package(data_dir: &Path, container_id: &str, alias: &str) -> AppResult<()> {
    let alias = alias.trim();
    if alias.chars().count() > MAX_LABEL_CHARS || alias.chars().any(char::is_control) {
        return Err(AppError::Storage("invalid package name".into()));
    }
    let conn = open_library(data_dir)?;
    let rows = conn
        .execute(
            "UPDATE nsp_packages SET display_alias = ?2 WHERE container_id = ?1",
            params![container_id, (!alias.is_empty()).then_some(alias)],
        )
        .map_err(|error| AppError::Storage(error.to_string()))?;
    if rows == 0 {
        Err(AppError::Storage("package not found".into()))
    } else {
        Ok(())
    }
}

const MAX_LABEL_CHARS: usize = 64;

/// A group is only a name, so it exists while some package carries it.
fn clean_group(group: Option<&str>) -> AppResult<Option<String>> {
    let Some(group) = group.map(str::trim).filter(|group| !group.is_empty()) else {
        return Ok(None);
    };
    if group.chars().count() > MAX_LABEL_CHARS || group.chars().any(char::is_control) {
        return Err(AppError::Storage("invalid group name".into()));
    }
    Ok(Some(group.to_owned()))
}

/// Move a package into a group; `None` or an empty name takes it out of any group.
pub fn set_package_group(
    data_dir: &Path,
    container_id: &str,
    group: Option<&str>,
) -> AppResult<()> {
    let group = clean_group(group)?;
    let conn = open_library(data_dir)?;
    let rows = conn
        .execute(
            "UPDATE nsp_packages SET group_name = ?2 WHERE container_id = ?1",
            params![container_id, group],
        )
        .map_err(|error| AppError::Storage(error.to_string()))?;
    if rows == 0 {
        Err(AppError::Storage("package not found".into()))
    } else {
        Ok(())
    }
}

/// Rename a group for every package in it. Renaming onto an existing group merges the two.
pub fn rename_package_group(data_dir: &Path, from: &str, to: &str) -> AppResult<()> {
    let Some(to) = clean_group(Some(to))? else {
        return Err(AppError::Storage("invalid group name".into()));
    };
    let conn = open_library(data_dir)?;
    conn.execute(
        "UPDATE nsp_packages SET group_name = ?2 WHERE group_name = ?1",
        params![from, to],
    )
    .map(|_| ())
    .map_err(|error| AppError::Storage(error.to_string()))
}

pub(crate) fn copy_file_atomic(source: &Path, destination: &Path, sealed: bool) -> AppResult<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| AppError::Storage("package destination has no parent".into()))?;
    fs::create_dir_all(parent).map_err(|error| AppError::Storage(error.to_string()))?;
    let mut input = File::open(source).map_err(|error| AppError::Storage(error.to_string()))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| AppError::Storage(error.to_string()))?;
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = input
            .read(&mut buffer)
            .map_err(|error| AppError::Storage(error.to_string()))?;
        if read == 0 {
            break;
        }
        temporary
            .write_all(&buffer[..read])
            .map_err(|error| AppError::Storage(error.to_string()))?;
    }
    temporary
        .as_file_mut()
        .sync_all()
        .map_err(|error| AppError::Storage(error.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if sealed { 0o600 } else { 0o644 };
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|error| AppError::Storage(error.to_string()))?;
    }
    temporary
        .persist(destination)
        .map_err(|error| AppError::Storage(error.error.to_string()))?;
    crate::atomic_file::sync_directory(parent)
}

#[cfg(test)]
fn store_nsp_file(
    src_path: &Path,
    container_id: &str,
    is_sealed: bool,
    packages_dir: &Path,
) -> AppResult<PathBuf> {
    let metadata = read_package_metadata(src_path);
    let destination = if is_sealed {
        sealed_file_path(packages_dir, container_id)
    } else {
        let module_id = metadata
            .module_id
            .as_deref()
            .unwrap_or("package")
            .to_owned();
        let slug = metadata
            .package_id
            .as_deref()
            .or_else(|| src_path.file_stem().and_then(|stem| stem.to_str()))
            .unwrap_or("package");
        unsealed_file_path(packages_dir, &module_id, slug, container_id)
    };
    if src_path != destination {
        copy_file_atomic(src_path, &destination, is_sealed)?;
    }
    Ok(destination)
}

/// Register an existing `.nsp` file, copying it into the managed package tree.
/// Sealed containers carry no public metadata in SQLite.
#[cfg(test)]
pub fn register_nsp(
    data_dir: &Path,
    path: &Path,
    node_origin_override: Option<&str>,
    display_alias: Option<&str>,
) -> AppResult<PackageRecord> {
    let packages_dir = data_dir.join("packages");
    fs::create_dir_all(&packages_dir).map_err(|error| AppError::Storage(error.to_string()))?;
    let reader = NspReader::open(path).map_err(|error| AppError::Storage(error.to_string()))?;
    let inspect = reader.inspect();
    drop(reader);
    let file_size = fs::metadata(path)
        .map_err(|error| AppError::Storage(error.to_string()))?
        .len();
    let stored_path = store_nsp_file(path, &inspect.container_id, inspect.sealed, &packages_dir)?;
    let stored_size = fs::metadata(&stored_path)
        .map_err(|error| AppError::Storage(error.to_string()))?
        .len();
    let metadata = if inspect.sealed {
        NspMetadata::default()
    } else {
        read_package_metadata(&stored_path)
    };
    let node_origin = node_origin_override
        .map(str::to_owned)
        .or(metadata.node_origin);
    let insert = PackageInsert {
        container_id: inspect.container_id.clone(),
        file_path: stored_path,
        is_sealed: inspect.sealed,
        file_size: stored_size.max(file_size),
        file_mtime_ms: file_mtime_ms(path)?,
        added_at: None,
        display_alias: display_alias.map(str::to_owned),
        node_origin,
        package_id: metadata.package_id,
        package_revision: package_revision(path),
        package_title: metadata.package_title,
        module_id: metadata.module_id,
        module_title: metadata.module_title,
        root_url: metadata.root_url,
        runtime_sha256: metadata.runtime_sha256,
        group_name: None,
    };
    let (record, old_paths) = upsert_package(data_dir, &insert)?;
    for old_path in old_paths {
        if old_path != PathBuf::from(&record.file_path) {
            let _ = fs::remove_file(old_path);
        }
    }
    Ok(record)
}

struct FoundNsp {
    file_path: PathBuf,
    inspect: NspInspect,
    file_size: u64,
    file_mtime_ms: u64,
}

fn scan_nsp_files(packages_dir: &Path) -> Vec<FoundNsp> {
    let mut found = Vec::new();
    if !packages_dir.exists() {
        return found;
    }
    for entry in walkdir::WalkDir::new(packages_dir)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        let path = entry.path();
        if path == packages_dir || !path.is_file() {
            continue;
        }
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("nsp"))
        {
            continue;
        }
        let Ok(inspect) = inspect_nsp(path) else {
            continue;
        };
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        let Ok(mtime) = file_mtime_ms(path) else {
            continue;
        };
        found.push(FoundNsp {
            file_path: path.to_owned(),
            inspect,
            file_size: metadata.len(),
            file_mtime_ms: mtime,
        });
    }
    found.sort_by(|left, right| left.file_path.cmp(&right.file_path));
    found
}

/// Rebuild the registry from `<data_dir>/packages/**/*.nsp`. Existing aliases,
/// groups and `added_at` survive when the same container id is found again; rows for
/// files that disappeared are dropped.
pub fn rescan_packages(data_dir: &Path) -> AppResult<usize> {
    let packages_dir = data_dir.join("packages");
    fs::create_dir_all(&packages_dir).map_err(|error| AppError::Storage(error.to_string()))?;
    let mut conn = open_library(data_dir)?;
    let existing = {
        let mut statement = conn
            .prepare(&format!("SELECT {SELECT_COLUMNS} FROM nsp_packages"))
            .map_err(|error| AppError::Storage(error.to_string()))?;
        statement
            .query_map([], row_to_record)
            .map_err(|error| AppError::Storage(error.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| AppError::Storage(error.to_string()))?
    };
    let known = existing
        .iter()
        .map(|record| (record.container_id.clone(), record))
        .collect::<std::collections::HashMap<_, _>>();
    let found = scan_nsp_files(&packages_dir);
    let mut added = 0_usize;
    let transaction = conn
        .transaction()
        .map_err(|error| AppError::Storage(error.to_string()))?;
    transaction
        .execute("DELETE FROM nsp_packages", [])
        .map_err(|error| AppError::Storage(error.to_string()))?;
    let mut seen = std::collections::HashSet::new();
    for item in found {
        if !seen.insert(item.inspect.container_id.clone()) {
            continue;
        }
        let previous = known.get(&item.inspect.container_id);
        if previous.is_none() {
            added += 1;
        }
        let metadata = if item.inspect.sealed {
            NspMetadata::default()
        } else {
            read_package_metadata(&item.file_path)
        };
        let insert = PackageInsert {
            container_id: item.inspect.container_id,
            file_path: item.file_path,
            is_sealed: item.inspect.sealed,
            file_size: item.file_size,
            file_mtime_ms: item.file_mtime_ms,
            added_at: previous.map(|record| record.added_at),
            display_alias: previous.and_then(|record| record.display_alias.clone()),
            node_origin: metadata.node_origin,
            package_id: metadata.package_id,
            package_revision: previous.and_then(|record| record.package_revision),
            package_title: metadata.package_title,
            module_id: metadata.module_id,
            module_title: metadata.module_title,
            root_url: metadata.root_url,
            runtime_sha256: metadata.runtime_sha256,
            group_name: previous.and_then(|record| record.group_name.clone()),
        };
        insert_row(&transaction, &insert)?;
    }
    transaction
        .commit()
        .map_err(|error| AppError::Storage(error.to_string()))?;
    Ok(added)
}

/// Delete the database row first, then the file it pointed at. A failed file
/// removal leaves an unregistered `.nsp` that the next rescan picks up again.
pub fn delete_package(data_dir: &Path, container_id: &str) -> AppResult<()> {
    let package = get_package(data_dir, container_id)?;
    let conn = open_library(data_dir)?;
    let deleted = conn
        .execute(
            "DELETE FROM nsp_packages WHERE container_id = ?1",
            params![container_id],
        )
        .map_err(|error| AppError::Storage(error.to_string()))?;
    if deleted == 0 {
        return Err(AppError::Storage("package not found".into()));
    }
    let file_path = PathBuf::from(&package.file_path);
    if file_path.exists() {
        fs::remove_file(&file_path).map_err(|error| AppError::Storage(error.to_string()))?;
        if let Some(parent) = file_path.parent() {
            let _ = crate::atomic_file::sync_directory(parent);
        }
    }
    Ok(())
}

// ====== Tests ======

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/fixtures/nsp2")
            .join(name)
    }

    fn temp_nsp_dir() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let packages_dir = temp.path().join("packages");
        fs::create_dir_all(&packages_dir).unwrap();

        let src_sealed = fixture_path("sealed_sample.nsp");
        let dst_sealed = packages_dir.join("sealed_sample.nsp");
        fs::copy(&src_sealed, &dst_sealed).unwrap();

        let dst_unsealed = packages_dir.join("unsealed_sample.nsp");
        let mut writer = crate::nsp2::NspWriter::with_options(
            &dst_unsealed,
            false,
            None,
            None,
            16384,
            1,
            1,
            Some([99; 16]),
        )
        .unwrap();
        writer
            .add_bytes(
                "/index.html",
                b"<html><body>test</body></html>",
                "text/html",
                "asset",
                "content",
            )
            .unwrap();
        writer
            .finish(serde_json::json!({
                "package_id": "test-unsealed-pkg",
                "module_id": "test-mod",
                "node_origin": "http://localhost:3000",
                "runtime": {}
            }))
            .unwrap();

        (temp, packages_dir)
    }

    #[test]
    fn test_registering_the_same_container_twice_updates_the_same_row() {
        // A re-download of an unchanged package resolves to the same container
        // id and the same file path. The second registration must replace the
        // row, not collide with UNIQUE(file_path).
        let (temp, packages_dir) = temp_nsp_dir();
        let data_dir = temp.path();
        let path = packages_dir.join("unsealed_sample.nsp");

        register_nsp(data_dir, &path, None, Some("kept alias")).unwrap();
        register_nsp(data_dir, &path, None, None).unwrap();

        let packages = list_packages(data_dir).unwrap();
        assert_eq!(1, packages.len());
        assert_eq!(Some("kept alias".to_string()), packages[0].display_alias);
    }

    #[test]
    fn test_rescan_registers_both_packages() {
        let (temp, _packages_dir) = temp_nsp_dir();
        let lib_dir = temp.path().to_path_buf();
        let count = rescan_packages(&lib_dir).unwrap();
        assert_eq!(count, 2, "должно быть зарегистрировано 2 пакета");

        let packages = list_packages(&lib_dir).unwrap();
        assert_eq!(packages.len(), 2);
        assert!(packages.iter().any(|package| package.is_sealed));
        assert!(packages.iter().any(|package| !package.is_sealed));
    }

    #[test]
    fn test_sealed_fields_are_null_when_no_manifest_metadata() {
        let (temp, _packages_dir) = temp_nsp_dir();
        let lib_dir = temp.path().to_path_buf();
        rescan_packages(&lib_dir).unwrap();

        let packages = list_packages(&lib_dir).unwrap();
        let sealed = packages.iter().find(|package| package.is_sealed).unwrap();
        // sealed_sample fixture has no manifest metadata (sealed index is
        // encrypted), so read_package_metadata returns defaults — all fields None.
        assert!(sealed.node_origin.is_none());
        assert!(sealed.package_title.is_none());
        assert!(sealed.module_id.is_none());
        assert!(sealed.root_url.is_none());
        assert!(sealed.runtime_sha256.is_none());
    }

    #[test]
    fn test_sealed_row_allows_metadata_after_migration_v5() {
        let temp = tempfile::tempdir().unwrap();
        let conn = Connection::open(temp.path().join("library.sqlite3")).unwrap();
        ensure_schema(&conn).unwrap();

        // CHECK constraint is gone: sealed rows may now carry metadata resolved
        // from the manifest at download time.
        conn.execute(
            "INSERT INTO nsp_packages (container_id, file_path, is_sealed, file_size, file_mtime_ms, added_at, node_origin, package_id, package_title, module_id, module_title, root_url, runtime_sha256)
             VALUES ('sealed1', '/path/to/sealed.nsp', 1, 1000, 1234567890, 1234567890, 'http://node', 'vault_sealed_1', 'Vault (sealed): Workspace', 'vault', 'Vault', '/api/vault/sealed/1/items?package_id=vault_sealed_1', 'deadbeef')",
            [],
        )
        .unwrap();

        let result = conn.execute(
            "UPDATE nsp_packages SET node_origin = 'http://node' WHERE container_id = 'sealed1'",
            [],
        );
        assert!(result.is_ok(), "sealed row should allow metadata update");
    }

    #[test]
    fn test_rescan_recovers_after_db_deletion() {
        let (temp, _packages_dir) = temp_nsp_dir();
        let lib_dir = temp.path().to_path_buf();
        assert_eq!(rescan_packages(&lib_dir).unwrap(), 2);
        fs::remove_file(lib_dir.join("library.sqlite3")).unwrap();
        assert_eq!(rescan_packages(&lib_dir).unwrap(), 2);
        assert_eq!(list_packages(&lib_dir).unwrap().len(), 2);
    }

    #[test]
    fn test_delete_package() {
        let (temp, _packages_dir) = temp_nsp_dir();
        let lib_dir = temp.path().to_path_buf();
        rescan_packages(&lib_dir).unwrap();
        let sealed_id = list_packages(&lib_dir)
            .unwrap()
            .into_iter()
            .find(|package| package.is_sealed)
            .unwrap()
            .container_id;
        delete_package(&lib_dir, &sealed_id).unwrap();
        let packages = list_packages(&lib_dir).unwrap();
        assert_eq!(packages.len(), 1);
        assert!(
            !packages
                .iter()
                .any(|package| package.container_id == sealed_id)
        );
    }

    #[test]
    fn test_rename_sealed_alias() {
        let (temp, _packages_dir) = temp_nsp_dir();
        let lib_dir = temp.path().to_path_buf();
        rescan_packages(&lib_dir).unwrap();
        let sealed_id = list_packages(&lib_dir)
            .unwrap()
            .into_iter()
            .find(|package| package.is_sealed)
            .unwrap()
            .container_id;
        rename_sealed_alias(&lib_dir, &sealed_id, "my_sealed_package").unwrap();
        let package = get_package(&lib_dir, &sealed_id).unwrap();
        assert_eq!(package.display_alias, Some("my_sealed_package".to_string()));
    }

    #[test]
    fn test_register_nsp_sealed_all_fields_null() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path();
        let packages_dir = data_dir.join("packages");
        fs::create_dir_all(&packages_dir).unwrap();

        let src = fixture_path("sealed_sample.nsp");
        let dst = packages_dir.join("test_sealed.nsp");
        fs::copy(&src, &dst).unwrap();

        // sealed_sample fixture has no manifest metadata (sealed index is encrypted),
        // so read_package_metadata returns defaults — all fields None.
        let record = register_nsp(data_dir, &dst, None, None).unwrap();
        assert!(record.is_sealed);
        assert!(record.node_origin.is_none());
        assert!(record.package_title.is_none());
        assert!(record.module_id.is_none());
        assert!(record.root_url.is_none());
        assert!(
            record
                .file_path
                .ends_with(&format!("{}.nsp", record.container_id))
        );
    }

    #[test]
    fn packages_can_be_named_and_moved_between_groups() {
        let dir = tempfile::tempdir().unwrap();
        let record =
            register_nsp(dir.path(), &fixture_path("unsealed_sample.nsp"), None, None).unwrap();
        let id = record.container_id.as_str();

        rename_package(dir.path(), id, "  My notes ").unwrap();
        assert_eq!(
            get_package(dir.path(), id)
                .unwrap()
                .display_alias
                .as_deref(),
            Some("My notes")
        );
        rename_package(dir.path(), id, "  ").unwrap();
        assert_eq!(get_package(dir.path(), id).unwrap().display_alias, None);

        set_package_group(dir.path(), id, Some("Work")).unwrap();
        assert_eq!(
            get_package(dir.path(), id).unwrap().group_name.as_deref(),
            Some("Work")
        );
        rename_package_group(dir.path(), "Work", "Study").unwrap();
        assert_eq!(
            get_package(dir.path(), id).unwrap().group_name.as_deref(),
            Some("Study")
        );
        set_package_group(dir.path(), id, Some("Study")).unwrap();
        rescan_packages(dir.path()).unwrap();
        assert_eq!(
            get_package(dir.path(), id).unwrap().group_name.as_deref(),
            Some("Study")
        );
        set_package_group(dir.path(), id, None).unwrap();
        assert_eq!(get_package(dir.path(), id).unwrap().group_name, None);

        assert!(set_package_group(dir.path(), id, Some("bad\nname")).is_err());
        assert!(rename_package(dir.path(), "missing", "x").is_err());
    }

    #[test]
    fn a_library_without_the_group_column_is_upgraded() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("library.sqlite3")).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        drop(conn);
        // The first open adds the column to a table that already exists.
        assert!(list_packages(dir.path()).unwrap().is_empty());
        let conn = open_library(dir.path()).unwrap();
        assert!(conn.prepare("SELECT group_name FROM nsp_packages").is_ok());
    }
}
