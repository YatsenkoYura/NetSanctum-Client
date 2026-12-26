//! What one installed module keeps on this device: JSON records in named
//! collections, one SQLite file per module.
//!
//! A deletion leaves a mark behind, so nothing deleted here comes back from
//! elsewhere. For the exchange with a node (`sync`) a record also has `revision`,
//! the node's version it was made from, and `dirty`, a change the node has not
//! got. Every change, made here or brought, takes the next `seq`.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AppError, AppResult};

pub const MAX_RECORD: usize = 1024 * 1024;
const PAGE_SIZE: u32 = 4096;
const MAX_PAGES: u32 = 256 * 1024 * 1024 / PAGE_SIZE;
pub const PAGE: usize = 500;
/// Of the changes sent to the node at once. The node takes 500 and 16 MiB.
const BATCH: usize = 500;
const BATCH_SIZE: usize = 8 * 1024 * 1024;
/// How many versions that lost to another device are kept.
const LOST: usize = 20;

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

/// A change on its way to the node.
#[derive(Debug, Serialize)]
pub struct Outgoing {
    collection: String,
    id: String,
    data: Value,
    deleted: bool,
    updated_at: i64,
    base: i64,
    #[serde(skip)]
    seq: i64,
}

#[derive(Debug, Serialize)]
pub struct Batch {
    epoch: String,
    since: i64,
    changes: Vec<Outgoing>,
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// A version the node has.
#[derive(Debug, Deserialize)]
pub struct Version {
    collection: String,
    id: String,
    data: Value,
    deleted: bool,
    updated_at: i64,
    revision: i64,
}

#[derive(Debug, Deserialize)]
struct Outcome {
    collection: String,
    id: String,
    revision: i64,
    kept: Option<Version>,
    replaced: Option<Version>,
}

/// The node's answer to a [`Batch`].
#[derive(Debug, Deserialize)]
pub struct Reply {
    epoch: String,
    pub restart: bool,
    revision: i64,
    more: bool,
    results: Vec<Outcome>,
    changes: Vec<Version>,
}

/// A version that gave way to one from another device.
#[derive(Debug, Serialize)]
pub struct Lost {
    pub collection: String,
    pub id: String,
    pub data: Value,
    pub updated_at: i64,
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
        let mut connection = Connection::open(path).map_err(storage)?;
        // The page, its hidden copy and the exchange each have a connection.
        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(storage)?;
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
        prepare_sync(&mut connection).map_err(storage)?;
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
                   updated_at = excluded.updated_at, seq = excluded.seq, deleted = excluded.deleted,
                   dirty = 1",
                params![collection, id, data, now, deleted],
            )
            .map_err(storage)?;
        Ok(now)
    }

    /// What the node has not got, oldest first, as much as fits in one request.
    pub fn outgoing(&self, collections: &[String]) -> AppResult<Batch> {
        let connection = self.0.lock().expect("record store lock");
        let (epoch, since) = connection
            .query_row("SELECT epoch, cursor FROM sync", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(storage)?;
        let mut statement = connection
            .prepare_cached(
                "SELECT collection, id, data, deleted, updated_at, revision, seq FROM records
                 WHERE dirty = 1 ORDER BY seq",
            )
            .map_err(storage)?;
        let mut rows = statement.query([]).map_err(storage)?;
        let (mut changes, mut size) = (Vec::new(), 0);
        while let Some(row) = rows.next().map_err(storage)? {
            let collection: String = row.get(0).map_err(storage)?;
            if !collections.contains(&collection) {
                continue;
            }
            let data: String = row.get(2).map_err(storage)?;
            size += data.len();
            if changes.len() == BATCH || (size > BATCH_SIZE && !changes.is_empty()) {
                break;
            }
            changes.push(Outgoing {
                collection,
                id: row.get(1).map_err(storage)?,
                data: serde_json::from_str(&data).map_err(storage)?,
                deleted: row.get(3).map_err(storage)?,
                updated_at: row.get(4).map_err(storage)?,
                base: row.get(5).map_err(storage)?,
                seq: row.get(6).map_err(storage)?,
            });
        }
        Ok(Batch {
            epoch,
            since,
            changes,
        })
    }

    /// Take in the answer, all of it or nothing. True if there is more to exchange.
    pub fn absorb(&self, sent: &Batch, reply: Reply, collections: &[String]) -> AppResult<bool> {
        let mut connection = self.0.lock().expect("record store lock");
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        if reply.restart {
            // Another database: what is here is new to it.
            transaction
                .execute("UPDATE records SET revision = 0, dirty = 1", [])
                .and_then(|_| {
                    transaction.execute("UPDATE sync SET epoch = ?1, cursor = 0", [&reply.epoch])
                })
                .map_err(storage)?;
            transaction.commit().map_err(storage)?;
            return Ok(true);
        }
        let stuck = reply.more && reply.revision <= sent.since;
        if stuck || reply.revision < sent.since || reply.results.len() != sent.changes.len() {
            return Err(AppError::InvalidNodeResponse("синхронизация".into()));
        }
        for (change, outcome) in sent.changes.iter().zip(reply.results) {
            if (&change.collection, &change.id) != (&outcome.collection, &outcome.id) {
                return Err(AppError::InvalidNodeResponse("синхронизация".into()));
            }
            settle(&transaction, change, outcome).map_err(storage)?;
        }
        for version in &reply.changes {
            bring(&transaction, version).map_err(storage)?;
        }
        transaction
            .execute(
                "UPDATE sync SET epoch = ?1, cursor = ?2",
                params![reply.epoch, reply.revision],
            )
            .map_err(storage)?;
        transaction.commit().map_err(storage)?;
        drop(connection);
        Ok(reply.more || !self.outgoing(collections)?.is_empty())
    }

    /// Grows when something from another device arrives.
    pub fn brought(&self) -> AppResult<i64> {
        let connection = self.0.lock().expect("record store lock");
        connection
            .query_row("SELECT brought FROM sync", [], |row| row.get(0))
            .map_err(storage)
    }

    /// The latest first.
    pub fn lost(&self) -> AppResult<Vec<Lost>> {
        let connection = self.0.lock().expect("record store lock");
        let mut statement = connection
            .prepare("SELECT collection, id, data, updated_at FROM lost ORDER BY n DESC")
            .map_err(storage)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get::<_, String>(2)?,
                    row.get(3)?,
                ))
            })
            .map_err(storage)?;
        rows.map(|row| {
            let (collection, id, data, updated_at) = row.map_err(storage)?;
            Ok(Lost {
                collection,
                id,
                data: serde_json::from_str(&data).map_err(storage)?,
                updated_at,
            })
        })
        .collect()
    }
}

/// Added after the first version of the file.
fn prepare_sync(connection: &mut Connection) -> rusqlite::Result<()> {
    let ready = "SELECT COUNT(*) FROM sqlite_master WHERE name = 'sync'";
    if connection.query_row(ready, [], |row| row.get::<_, i64>(0))? > 0 {
        return Ok(());
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Another connection may have been first.
    if transaction.query_row(ready, [], |row| row.get::<_, i64>(0))? == 0 {
        transaction.execute_batch(
            "ALTER TABLE records ADD COLUMN revision INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE records ADD COLUMN dirty INTEGER NOT NULL DEFAULT 1;
             CREATE INDEX unsent ON records (seq) WHERE dirty = 1;
             CREATE TABLE lost (
               n INTEGER PRIMARY KEY, collection TEXT NOT NULL, id TEXT NOT NULL,
               data TEXT NOT NULL, updated_at INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE sync (
               epoch TEXT NOT NULL, cursor INTEGER NOT NULL, brought INTEGER NOT NULL
             ) STRICT;
             INSERT INTO sync VALUES ('', 0, 0);",
        )?;
    }
    transaction.commit()
}

/// What the node made of a change sent to it.
fn settle(connection: &Connection, change: &Outgoing, outcome: Outcome) -> rusqlite::Result<()> {
    let seq: i64 = connection.query_row(
        "SELECT seq FROM records WHERE collection = ?1 AND id = ?2",
        params![change.collection, change.id],
        |row| row.get(0),
    )?;
    let same = seq == change.seq;
    if let Some(kept) = outcome.kept {
        // Changed again meanwhile: that version meets the node's in the next round.
        if same {
            if !change.deleted {
                lose(connection, change.updated_at, &change.data, &kept)?;
            }
            store(connection, &kept)?;
        }
        return Ok(());
    }
    if let Some(replaced) = outcome.replaced.filter(|version| !version.deleted) {
        lose(connection, replaced.updated_at, &replaced.data, &replaced)?;
    }
    connection.execute(
        "UPDATE records SET revision = ?3, dirty = ?4 WHERE collection = ?1 AND id = ?2",
        params![change.collection, change.id, outcome.revision, !same],
    )?;
    Ok(())
}

/// A version from another device. One changed here waits: the node decides
/// between the two when it gets ours.
fn bring(connection: &Connection, version: &Version) -> rusqlite::Result<()> {
    let present: Option<(i64, bool)> = connection
        .query_row(
            "SELECT revision, dirty FROM records WHERE collection = ?1 AND id = ?2",
            params![version.collection, version.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let named = is_name(&version.collection) && is_name(&version.id);
    if !named || present.is_some_and(|(revision, dirty)| dirty || revision >= version.revision) {
        return Ok(());
    }
    store(connection, version)
}

fn store(connection: &Connection, version: &Version) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO records (collection, id, data, updated_at, seq, deleted, revision, dirty)
         VALUES (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(seq), 0) + 1 FROM records), ?5, ?6, 0)
         ON CONFLICT (collection, id) DO UPDATE SET data = excluded.data,
           updated_at = excluded.updated_at, seq = excluded.seq, deleted = excluded.deleted,
           revision = excluded.revision, dirty = 0",
        params![
            version.collection,
            version.id,
            version.data.to_string(),
            version.updated_at,
            version.deleted,
            version.revision
        ],
    )?;
    connection.execute(
        "UPDATE sync SET brought = (SELECT MAX(seq) FROM records)",
        [],
    )?;
    Ok(())
}

fn lose(
    connection: &Connection,
    updated_at: i64,
    data: &Value,
    of: &Version,
) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO lost (collection, id, data, updated_at) VALUES (?1, ?2, ?3, ?4)",
        params![of.collection, of.id, data.to_string(), updated_at],
    )?;
    connection.execute(
        "DELETE FROM lost WHERE n NOT IN (SELECT n FROM lost ORDER BY n DESC LIMIT ?1)",
        [LOST as i64],
    )?;
    Ok(())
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

    fn store() -> (tempfile::TempDir, RecordStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::open(&dir.path().join("data.sqlite")).unwrap();
        (dir, store)
    }

    fn synced() -> Vec<String> {
        vec!["c".to_owned()]
    }

    fn version(id: &str, data: Value, revision: i64) -> Value {
        json!({"collection": "c", "id": id, "data": data, "deleted": data.is_null(),
            "updated_at": 5, "revision": revision})
    }

    fn reply(revision: i64, results: Value, changes: Value) -> Reply {
        serde_json::from_value(json!({"epoch": "e", "restart": false, "revision": revision,
            "more": false, "results": results, "changes": changes}))
        .unwrap()
    }

    fn result(id: &str, revision: i64) -> Value {
        json!({"collection": "c", "id": id, "revision": revision})
    }

    fn data(store: &RecordStore, id: &str) -> Option<Value> {
        store.get("c", id).unwrap().map(|record| record.data)
    }

    #[test]
    fn a_change_is_sent_once_and_only_from_a_named_collection() {
        let (_dir, store) = store();
        store.put("c", "a", json!(1)).unwrap();
        store.put("private", "a", json!(1)).unwrap();
        let batch = store.outgoing(&synced()).unwrap();
        assert_eq!(batch.changes.len(), 1);
        let answer = reply(1, json!([result("a", 1)]), json!([]));
        assert!(!store.absorb(&batch, answer, &synced()).unwrap());

        store.delete("c", "a").unwrap();
        let next = store.outgoing(&synced()).unwrap();
        assert_eq!((next.epoch.as_str(), next.since), ("e", 1));
        assert!(next.changes[0].deleted && next.changes[0].base == 1);
    }

    #[test]
    fn an_edit_made_while_the_answer_was_on_its_way_is_not_lost() {
        let (_dir, store) = store();
        store.put("c", "a", json!("sent")).unwrap();
        store.put("c", "b", json!("sent")).unwrap();
        let batch = store.outgoing(&synced()).unwrap();
        store.put("c", "a", json!("later")).unwrap();
        store.put("c", "b", json!("later")).unwrap();
        let mut refused = result("b", 2);
        refused["kept"] = version("b", json!("theirs"), 2);
        let answer = reply(2, json!([result("a", 1), refused]), json!([]));
        assert!(store.absorb(&batch, answer, &synced()).unwrap());
        let next = store.outgoing(&synced()).unwrap();
        let bases: Vec<_> = next
            .changes
            .iter()
            .map(|one| (&*one.id, one.base))
            .collect();
        // `b` still has to meet the version of the other device.
        assert_eq!(bases, [("a", 1), ("b", 0)]);
        assert_eq!(data(&store, "b"), Some(json!("later")));
    }

    #[test]
    fn what_arrives_does_not_replace_a_change_not_sent_yet() {
        let (_dir, store) = store();
        let batch = store.outgoing(&synced()).unwrap();
        store.put("c", "a", json!("mine")).unwrap();
        let theirs = json!([
            version("a", json!("theirs"), 1),
            version("b", json!(2), 2),
            version("../x", json!(3), 3)
        ]);
        assert!(
            store
                .absorb(&batch, reply(3, json!([]), theirs), &synced())
                .unwrap()
        );
        assert_eq!(data(&store, "a"), Some(json!("mine")));
        assert_eq!(data(&store, "b"), Some(json!(2)));
        assert_eq!(store.list("c", "").unwrap().records.len(), 2);
        assert!(store.brought().unwrap() > 0);
    }

    #[test]
    fn the_version_that_gave_way_is_kept_aside() {
        let (_dir, store) = store();
        store.put("c", "a", json!("mine")).unwrap();
        store.put("c", "b", json!("mine")).unwrap();
        let batch = store.outgoing(&synced()).unwrap();
        let (mut refused, mut taken) = (result("a", 1), result("b", 3));
        refused["kept"] = version("a", json!("theirs"), 1);
        taken["replaced"] = version("b", json!("older"), 2);
        let answer = reply(3, json!([refused, taken]), json!([]));
        assert!(!store.absorb(&batch, answer, &synced()).unwrap());
        assert_eq!(data(&store, "a"), Some(json!("theirs")));
        assert_eq!(data(&store, "b"), Some(json!("mine")));
        let lost: Vec<_> = store
            .lost()
            .unwrap()
            .into_iter()
            .map(|one| one.data)
            .collect();
        assert_eq!(lost, [json!("older"), json!("mine")]);
    }

    #[test]
    fn an_answer_that_does_not_fit_changes_nothing() {
        let (_dir, store) = store();
        store.put("c", "a", json!("mine")).unwrap();
        let batch = store.outgoing(&synced()).unwrap();
        for answer in [
            reply(1, json!([]), json!([version("b", json!(1), 1)])),
            reply(
                1,
                json!([result("other", 1)]),
                json!([version("b", json!(1), 1)]),
            ),
        ] {
            assert!(store.absorb(&batch, answer, &synced()).is_err());
        }
        assert_eq!(store.outgoing(&synced()).unwrap().changes.len(), 1);
        assert!(data(&store, "b").is_none());
    }

    #[test]
    fn a_file_from_before_the_exchange_opens_and_sends_what_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.sqlite");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE records (
                   collection TEXT NOT NULL, id TEXT NOT NULL,
                   data TEXT NOT NULL, updated_at INTEGER NOT NULL,
                   seq INTEGER NOT NULL UNIQUE,
                   deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
                   PRIMARY KEY (collection, id)
                 ) STRICT;
                 INSERT INTO records VALUES ('c', 'a', '1', 7, 1, 0);",
            )
            .unwrap();
        for _ in 0..2 {
            let store = RecordStore::open(&path).unwrap();
            assert_eq!(data(&store, "a"), Some(json!(1)));
            assert_eq!(store.outgoing(&synced()).unwrap().changes.len(), 1);
        }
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
