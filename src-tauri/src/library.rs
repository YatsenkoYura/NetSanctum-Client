use std::path::Path;

use rusqlite::Connection;

use crate::error::{AppError, AppResult};

/// Bring the client's database up to date. The packages in it belong to
/// `nsp_store`. The `drive_` tables were the built-in Drive's: nothing reads
/// them since it became a module, and they are left as they are.
pub fn prepare(data_dir: &Path) -> AppResult<()> {
    std::fs::create_dir_all(data_dir).map_err(|error| AppError::Storage(error.to_string()))?;
    let connection = Connection::open(data_dir.join("library.sqlite3"))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    migrate(&connection)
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
