//! What one installed module keeps on this device: JSON records in named
//! collections, one SQLite file per module.
//!
//! Every change takes the next `seq` and a deletion leaves a mark behind, so a
//! later exchange with a node can ask "what changed since" and nothing deleted
//! here comes back from elsewhere.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use crate::error::{AppError, AppResult};

pub const MAX_RECORD: usize = 1024 * 1024;
const PAGE_SIZE: u32 = 4096;
const MAX_PAGES: u32 = 256 * 1024 * 1024 / PAGE_SIZE;
pub const PAGE: usize = 500;

#[derive(Debug, PartialEq, Serialize)]
pub struct Record {
    pub id: String,
    pub data: Value,
    /// Milliseconds since 1970, by this device's clock.
    pub updated_at: i64,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub records: Vec<Record>,
    /// Ask again with `after` set to this for the rest.
    pub next: Option<String>,
}

pub struct RecordStore(Mutex<Connection>);

fn storage(error: impl std::fmt::Display) -> AppError {
    AppError::Storage(error.to_string())
}

pub fn is_name(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

fn record(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, i64)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

fn parse((id, data, updated_at): (String, String, i64)) -> AppResult<Record> {
    Ok(Record {
        id,
        data: serde_json::from_str(&data).map_err(storage)?,
        updated_at,
    })
}

impl RecordStore {
    pub fn open(path: &Path) -> AppResult<Self> {
        let connection = Connection::open(path).map_err(storage)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .map_err(storage)?;
        }
        connection
            .execute_batch(&format!(
                "PRAGMA page_size = {PAGE_SIZE};
                 PRAGMA max_page_count = {MAX_PAGES};
                 CREATE TABLE IF NOT EXISTS records (
                   collection TEXT NOT NULL, id TEXT NOT NULL,
                   data TEXT NOT NULL, updated_at INTEGER NOT NULL,
                   seq INTEGER NOT NULL UNIQUE,
                   deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
                   PRIMARY KEY (collection, id)
                 ) STRICT;"
            ))
            .map_err(storage)?;
        Ok(Self(Mutex::new(connection)))
    }

    pub fn list(&self, collection: &str, after: &str) -> AppResult<Page> {
        let connection = self.0.lock().expect("record store lock");
        let mut statement = connection
            .prepare_cached(
                "SELECT id, data, updated_at FROM records
                 WHERE collection = ?1 AND deleted = 0 AND id > ?2 ORDER BY id LIMIT ?3",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(params![collection, after, PAGE as i64 + 1], record)
            .map_err(storage)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage)?;
        let more = rows.len() > PAGE;
        let records = rows
            .into_iter()
            .take(PAGE)
            .map(parse)
            .collect::<AppResult<Vec<_>>>()?;
        let next = records
            .last()
            .filter(|_| more)
            .map(|record| record.id.clone());
        Ok(Page { records, next })
    }

    pub fn get(&self, collection: &str, id: &str) -> AppResult<Option<Record>> {
        self.0
            .lock()
            .expect("record store lock")
            .query_row(
                "SELECT id, data, updated_at FROM records
                 WHERE collection = ?1 AND id = ?2 AND deleted = 0",
                params![collection, id],
                record,
            )
            .optional()
            .map_err(storage)?
            .map(parse)
            .transpose()
    }

    pub fn put(&self, collection: &str, id: &str, data: Value) -> AppResult<Record> {
        let text = serde_json::to_string(&data).map_err(storage)?;
        let updated_at = self.write(collection, id, &text, false)?;
        Ok(Record {
            id: id.to_owned(),
            data,
            updated_at,
        })
    }

    /// `false` if there was no such record.
    pub fn delete(&self, collection: &str, id: &str) -> AppResult<bool> {
        if self.get(collection, id)?.is_none() {
            return Ok(false);
        }
        self.write(collection, id, "null", true)?;
        Ok(true)
    }

    fn write(&self, collection: &str, id: &str, data: &str, deleted: bool) -> AppResult<i64> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_millis() as i64);
        self.0
            .lock()
            .expect("record store lock")
            .execute(
                "INSERT INTO records (collection, id, data, updated_at, seq, deleted)
                 VALUES (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(seq), 0) + 1 FROM records), ?5)
                 ON CONFLICT (collection, id) DO UPDATE SET data = excluded.data,
                   updated_at = excluded.updated_at, seq = excluded.seq, deleted = excluded.deleted",
                params![collection, id, data, now, deleted],
            )
            .map_err(storage)?;
        Ok(now)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn seqs(store: &RecordStore) -> Vec<(String, i64, bool)> {
        let connection = store.0.lock().unwrap();
        let mut statement = connection
            .prepare("SELECT id, seq, deleted FROM records ORDER BY seq")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn records_survive_reopening_and_collections_are_apart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.sqlite");
        let store = RecordStore::open(&path).unwrap();
        store.put("tabs", "a", json!({"url": "x"})).unwrap();
        store.put("marks", "a", json!([1, null])).unwrap();
        drop(store);

        let store = RecordStore::open(&path).unwrap();
        assert_eq!(
            store.get("tabs", "a").unwrap().unwrap().data,
            json!({"url": "x"})
        );
        assert_eq!(store.list("marks", "").unwrap().records.len(), 1);
        assert!(store.get("tabs", "b").unwrap().is_none());
    }

    #[test]
    fn every_change_moves_forward_and_a_deletion_leaves_a_mark() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::open(&dir.path().join("data.sqlite")).unwrap();
        store.put("c", "a", json!(1)).unwrap();
        store.put("c", "b", json!(1)).unwrap();
        store.put("c", "a", json!(2)).unwrap();
        assert!(store.delete("c", "b").unwrap());
        assert!(!store.delete("c", "b").unwrap());
        assert!(!store.delete("c", "never").unwrap());
        assert_eq!(
            seqs(&store),
            [("a".to_owned(), 3, false), ("b".to_owned(), 4, true)]
        );
        assert!(store.get("c", "b").unwrap().is_none());

        store.put("c", "b", json!(3)).unwrap();
        assert_eq!(store.get("c", "b").unwrap().unwrap().data, json!(3));
    }

    #[test]
    fn a_long_collection_comes_in_pages() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::open(&dir.path().join("data.sqlite")).unwrap();
        store.0.lock().unwrap().execute_batch("BEGIN").unwrap();
        for n in 0..PAGE + 3 {
            store.put("c", &format!("{n:05}"), json!(n)).unwrap();
        }
        store.0.lock().unwrap().execute_batch("COMMIT").unwrap();
        let first = store.list("c", "").unwrap();
        assert_eq!(first.records.len(), PAGE);
        let rest = store.list("c", &first.next.unwrap()).unwrap();
        assert_eq!((rest.records.len(), rest.next), (3, None));
    }
}
