use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::drive_sync::{BaseEntry, DriveKind, LocalEntry};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize)]
pub struct DriveMount {
    pub node_origin: String,
    pub workspace_id: i64,
    pub workspace_title: String,
    pub local_path: String,
    pub base_revision: i64,
    pub last_synced_at: Option<String>,
}

pub struct Library {
    connection: Mutex<Connection>,
}

impl Library {
    pub fn open(data_dir: &Path) -> AppResult<Self> {
        std::fs::create_dir_all(data_dir).map_err(|error| AppError::Storage(error.to_string()))?;
        let connection = Connection::open(data_dir.join("library.sqlite3"))
            .map_err(|error| AppError::Storage(error.to_string()))?;
        migrate(&connection)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    pub fn list_drive_mounts(&self) -> AppResult<Vec<DriveMount>> {
        let c = self
            .connection
            .lock()
            .map_err(|_| AppError::Internal("library lock poisoned".into()))?;
        let mut q=c.prepare("SELECT node_origin,workspace_id,workspace_title,local_path,base_revision,last_synced_at FROM drive_mounts ORDER BY workspace_title COLLATE NOCASE").map_err(|e|AppError::Storage(e.to_string()))?;
        q.query_map([], |r| {
            Ok(DriveMount {
                node_origin: r.get(0)?,
                workspace_id: r.get(1)?,
                workspace_title: r.get(2)?,
                local_path: r.get(3)?,
                base_revision: r.get(4)?,
                last_synced_at: r.get(5)?,
            })
        })
        .map_err(|e| AppError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| AppError::Storage(e.to_string()))
    }
    pub fn bind_drive_mount(
        &self,
        origin: &str,
        id: i64,
        title: &str,
        path: &str,
    ) -> AppResult<()> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(AppError::Storage("Drive mount path cannot be empty".into()));
        }
        let expanded = if trimmed == "~" {
            std::env::var("HOME")
                .or_else(|_| std::env::var("USERPROFILE"))
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from(trimmed))
        } else if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            std::env::var("HOME")
                .or_else(|_| std::env::var("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(rest))
                .unwrap_or_else(|_| PathBuf::from(trimmed))
        } else {
            PathBuf::from(trimmed)
        };
        if !expanded.exists() {
            std::fs::create_dir_all(&expanded).map_err(|e| AppError::Storage(e.to_string()))?;
        }
        let canonical = expanded
            .canonicalize()
            .map_err(|e| AppError::Storage(e.to_string()))?;
        if !canonical.is_dir() {
            return Err(AppError::Storage("Drive mount must be a directory".into()));
        }
        let canonical_str = canonical.to_string_lossy().into_owned();
        let mut c = self
            .connection
            .lock()
            .map_err(|_| AppError::Internal("library lock poisoned".into()))?;
        let tx = c
            .transaction()
            .map_err(|e| AppError::Storage(e.to_string()))?;
        let prev: Option<String> = tx
            .query_row(
                "SELECT local_path FROM drive_mounts WHERE node_origin=?1 AND workspace_id=?2",
                params![origin, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| AppError::Storage(e.to_string()))?;
        if prev.as_deref() != Some(canonical_str.as_str()) {
            tx.execute(
                "DELETE FROM drive_sync_index WHERE node_origin=?1 AND workspace_id=?2",
                params![origin, id],
            )
            .map_err(|e| AppError::Storage(e.to_string()))?;
            tx.execute("INSERT INTO drive_mounts(node_origin,workspace_id,workspace_title,local_path,base_revision,last_synced_at) VALUES(?1,?2,?3,?4,0,NULL) ON CONFLICT(node_origin,workspace_id) DO UPDATE SET workspace_title=excluded.workspace_title,local_path=excluded.local_path,base_revision=0,last_synced_at=NULL",params![origin,id,title,canonical_str]).map_err(|e|AppError::Storage(e.to_string()))?;
        } else {
            tx.execute("UPDATE drive_mounts SET workspace_title=?3 WHERE node_origin=?1 AND workspace_id=?2",params![origin,id,title]).map_err(|e|AppError::Storage(e.to_string()))?;
        }
        tx.commit().map_err(|e| AppError::Storage(e.to_string()))?;
        Ok(())
    }
    pub fn unlink_drive_mount(&self, origin: &str, id: i64) -> AppResult<()> {
        let mut c = self
            .connection
            .lock()
            .map_err(|_| AppError::Internal("library lock poisoned".into()))?;
        let tx = c
            .transaction()
            .map_err(|e| AppError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM drive_sync_index WHERE node_origin=?1 AND workspace_id=?2",
            params![origin, id],
        )
        .map_err(|e| AppError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM drive_mounts WHERE node_origin=?1 AND workspace_id=?2",
            params![origin, id],
        )
        .map_err(|e| AppError::Storage(e.to_string()))?;
        tx.commit().map_err(|e| AppError::Storage(e.to_string()))
    }
    pub fn drive_index(&self, origin: &str, id: i64) -> AppResult<Vec<BaseEntry>> {
        let c = self
            .connection
            .lock()
            .map_err(|_| AppError::Internal("library lock poisoned".into()))?;
        let mut q=c.prepare("SELECT relative_path,kind,base_sha256,base_revision,last_mtime_ms,last_size FROM drive_sync_index WHERE node_origin=?1 AND workspace_id=?2").map_err(|e|AppError::Storage(e.to_string()))?;
        q.query_map(params![origin, id], |r| {
            let kind: String = r.get(1)?;
            Ok(BaseEntry {
                relative_path: r.get(0)?,
                kind: if kind == "folder" {
                    DriveKind::Folder
                } else {
                    DriveKind::File
                },
                base_sha256: r.get(2)?,
                base_revision: r.get(3)?,
                last_mtime_ms: r.get(4)?,
                last_size: r.get(5)?,
            })
        })
        .map_err(|e| AppError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| AppError::Storage(e.to_string()))
    }
    pub fn update_drive_index(
        &self,
        origin: &str,
        id: i64,
        revision: i64,
        remote: &[crate::drive_sync::RemoteEntry],
        local: &[LocalEntry],
    ) -> AppResult<()> {
        let mut c = self
            .connection
            .lock()
            .map_err(|_| AppError::Internal("library lock poisoned".into()))?;
        let tx = c
            .transaction()
            .map_err(|e| AppError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM drive_sync_index WHERE node_origin=?1 AND workspace_id=?2",
            params![origin, id],
        )
        .map_err(|e| AppError::Storage(e.to_string()))?;
        for r in remote.iter().filter(|r| !r.is_deleted) {
            let l = local.iter().find(|l| l.relative_path == r.relative_path);
            let sha = if matches!(r.kind, DriveKind::File) {
                r.blob_sha256.as_deref()
            } else {
                None
            };
            tx.execute("INSERT INTO drive_sync_index(node_origin,workspace_id,relative_path,kind,base_sha256,base_revision,last_mtime_ms,last_size) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![origin,id,r.relative_path,if matches!(r.kind,DriveKind::Folder){"folder"}else{"file"},sha,r.revision,l.and_then(|x|x.mtime_ms),l.map(|x|x.size)]).map_err(|e|AppError::Storage(e.to_string()))?;
        }
        let now = format!(
            "unix:{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        );
        tx.execute("UPDATE drive_mounts SET base_revision=?3,last_synced_at=?4 WHERE node_origin=?1 AND workspace_id=?2",params![origin,id,revision,now]).map_err(|e|AppError::Storage(e.to_string()))?;
        tx.commit().map_err(|e| AppError::Storage(e.to_string()))
    }
}

fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA trusted_schema = OFF;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|error| AppError::Storage(error.to_string()))?;
    let version: u32 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    if version > 5 {
        return Err(AppError::Storage(format!(
            "library schema {version} is newer than this application supports"
        )));
    }
    if version < 2 {
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
                 CREATE TABLE IF NOT EXISTS drive_mounts (
                   node_origin TEXT NOT NULL, workspace_id INTEGER NOT NULL, workspace_title TEXT NOT NULL,
                   local_path TEXT NOT NULL, base_revision INTEGER NOT NULL DEFAULT 0, last_synced_at TEXT,
                   PRIMARY KEY(node_origin, workspace_id)
                 ) STRICT;
                 CREATE TABLE IF NOT EXISTS drive_sync_index (
                   node_origin TEXT NOT NULL, workspace_id INTEGER NOT NULL, relative_path TEXT NOT NULL,
                   kind TEXT NOT NULL CHECK(kind IN ('file','folder')), base_sha256 TEXT,
                   base_revision INTEGER NOT NULL, last_mtime_ms INTEGER, last_size INTEGER,
                   PRIMARY KEY(node_origin, workspace_id, relative_path)
                 ) STRICT;
                 COMMIT;",
            )
            .map_err(|error| AppError::Storage(error.to_string()))?;
    }
    if version < 4 {
        // The v1 content-addressed store (objects, manifests, modules/packages/
        // resources) is gone. NSP2 containers live in `nsp_packages` and are
        // looked up by `container_id`; nothing below is read any more.
        connection
            .execute_batch(
                "BEGIN IMMEDIATE;
                 DROP TABLE IF EXISTS resources;
                 DROP TABLE IF EXISTS packages;
                 DROP TABLE IF EXISTS modules;
                 PRAGMA user_version = 4;
                 COMMIT;",
            )
            .map_err(|error| AppError::Storage(error.to_string()))?;
    }
    if version < 5 {
        // Sealed NSP2 packages can now carry metadata (package_id, title,
        // module, root_url, node_origin) resolved from the manifest at
        // download time. Drop the CHECK constraint that forced all of these
        // to NULL for sealed rows by recreating the table without it.
        let table_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='nsp_packages')",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false);
        if table_exists {
            connection
                .execute_batch(
                    "BEGIN IMMEDIATE;
                     CREATE TABLE nsp_packages_v5 (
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
                     ) STRICT;
                     INSERT INTO nsp_packages_v5 (
                        container_id, file_path, is_sealed, file_size, file_mtime_ms,
                        added_at, display_alias, node_origin, package_id,
                        package_revision, package_title, module_id, module_title,
                        root_url, runtime_sha256
                     ) SELECT
                        container_id, file_path, is_sealed, file_size, file_mtime_ms,
                        added_at, display_alias, node_origin, package_id,
                        package_revision, package_title, module_id, module_title,
                        root_url, runtime_sha256 FROM nsp_packages;
                     DROP TABLE nsp_packages;
                     ALTER TABLE nsp_packages_v5 RENAME TO nsp_packages;
                     PRAGMA user_version = 5;
                     COMMIT;",
                )
                .map_err(|error| AppError::Storage(error.to_string()))?;
        } else {
            connection
                .execute_batch("PRAGMA user_version = 5;")
                .map_err(|error| AppError::Storage(error.to_string()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::migrate;

    fn table_exists(connection: &Connection, name: &str) -> bool {
        connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [name],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn migrates_to_current_schema_and_drops_legacy_tables() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE modules (id TEXT PRIMARY KEY);
                 CREATE TABLE packages (id TEXT PRIMARY KEY);
                 CREATE TABLE resources (id TEXT PRIMARY KEY);
                 PRAGMA user_version = 1;",
            )
            .unwrap();

        migrate(&connection).unwrap();

        let version: u32 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(5, version);
        assert!(table_exists(&connection, "drive_mounts"));
        assert!(table_exists(&connection, "drive_sync_index"));
        assert!(!table_exists(&connection, "modules"));
        assert!(!table_exists(&connection, "packages"));
        assert!(!table_exists(&connection, "resources"));
    }

    #[test]
    fn creates_versioned_schema_for_fresh_library() {
        let connection = Connection::open_in_memory().unwrap();
        migrate(&connection).unwrap();
        let version: u32 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(5, version);
    }
}
