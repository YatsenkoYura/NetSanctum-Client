//! Records of installed modules on the node, and through it on the person's other
//! devices. The client does it by itself, for every module that has asked and been
//! allowed; the module only names the collections (`sync` in its manifest).
//!
//! The other half is the node's module `client_sync`. A round sends what changed
//! here together with the revision it was made from, and brings what is new. Both
//! sides may have changed a record: the node picks one and `RecordStore` keeps the
//! other among the lost ones.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use serde::Serialize;
use tauri::{AppHandle, Manager};

use super::grants::Grants;
use super::node::NodeAccess;
use super::package::{self, Manifest};
use super::permissions::Permission;
use super::records::{RecordStore, Reply};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const EVERY: Duration = Duration::from_secs(60);
/// How soon a new connection to a node is noticed.
const LOOK: Duration = Duration::from_secs(3);
/// A page often writes several records in a row.
const AFTER_CHANGE: Duration = Duration::from_secs(1);
/// One node that stopped answering must not hold the other modules for long.
const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    /// The last round that went through, in seconds since 1970.
    pub last: Option<u64>,
    /// Why the latest one did not.
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Syncing {
    wake: tokio::sync::Notify,
    status: Mutex<BTreeMap<String, Status>>,
    /// Held while a round touches the files of a module and while a module is
    /// removed or replaced, never while waiting for the node.
    pub files: Mutex<()>,
}

struct Module {
    data_dir: PathBuf,
    grants: Arc<Grants>,
    syncing: Arc<Syncing>,
    id: String,
}

impl Syncing {
    /// Something changed here, or someone is about to look.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub fn status(&self, id: &str) -> Status {
        let status = self.status.lock().expect("sync status lock");
        status.get(id).cloned().unwrap_or_default()
    }

    fn note(&self, id: &str, outcome: &AppResult<()>) {
        let mut status = self.status.lock().expect("sync status lock");
        let status = status.entry(id.to_owned()).or_default();
        match outcome {
            Ok(()) => {
                *status = Status {
                    last: Some(super::grants::now()),
                    error: None,
                }
            }
            // Being away from the node is the usual state, not a failure.
            Err(AppError::SessionMissing) => status.error = None,
            Err(error) => status.error = Some(error.to_string()),
        }
    }
}

fn permitted(data_dir: &Path, grants: &Grants, id: &str) -> Option<Manifest> {
    let path = super::program(data_dir, id).ok()?;
    let manifest = package::read_manifest(&path).ok()?;
    let fingerprint = package::fingerprint(&path).ok()?;
    let allowed = [Permission::Storage, Permission::Sync]
        .iter()
        .all(|one| grants.allows(id, &fingerprint, *one));
    (manifest.id == id && allowed).then_some(manifest)
}

impl Module {
    /// Work on the records, unless the permission is gone by now.
    async fn with_records<T: Send + 'static>(
        &self,
        work: impl FnOnce(&RecordStore, &Manifest) -> AppResult<T> + Send + 'static,
    ) -> AppResult<T> {
        let (data_dir, grants) = (self.data_dir.clone(), self.grants.clone());
        let (syncing, id) = (self.syncing.clone(), self.id.clone());
        super::blocking(move || {
            let _files = syncing.files.lock().expect("module files lock");
            let manifest = permitted(&data_dir, &grants, &id).ok_or(AppError::ModuleDisabled)?;
            let database = super::directory(&data_dir, &id)?.join("data.sqlite");
            work(&RecordStore::open(&database)?, &manifest)
        })
        .await
    }

    async fn round(&self, node: &NodeAccess) -> AppResult<()> {
        let mut restarted = false;
        loop {
            let session = node.session()?;
            let batch = self
                .with_records(|records, manifest| records.outgoing(&manifest.sync))
                .await?;
            let asked = node.exchange(&session, &self.id, &batch);
            let answer = tokio::time::timeout(PATIENCE, async {
                let answer = asked.await?;
                match answer.status() {
                    StatusCode::OK => answer
                        .json::<Reply>()
                        .await
                        .map_err(|_| AppError::InvalidNodeResponse("синхронизация".into())),
                    StatusCode::NOT_FOUND | StatusCode::SERVICE_UNAVAILABLE => {
                        Err(AppError::NodeUnavailable(
                            "на нём нет модуля «Синхронизация клиентов» или он выключен".into(),
                        ))
                    }
                    status => Err(AppError::NodeUnavailable(format!("ответ {status}"))),
                }
            });
            let reply = answer
                .await
                .map_err(|_| AppError::NodeUnavailable("слишком долго не отвечает".into()))??;
            // The client may be connected to another node by now.
            if node.session()?.generation != session.generation {
                return Err(AppError::SessionMissing);
            }
            if reply.restart && std::mem::replace(&mut restarted, true) {
                return Err(AppError::InvalidNodeResponse("синхронизация".into()));
            }
            let again = self
                .with_records(move |records, manifest| {
                    records.absorb(&batch, reply, &manifest.sync)
                })
                .await?;
            if !again {
                self.grants.used(&self.id, &[Permission::Sync]);
                return Ok(());
            }
        }
    }
}

/// For as long as the client runs.
pub async fn run(app: AppHandle) {
    let syncing = app.state::<Arc<Syncing>>().inner().clone();
    let session = app.clone();
    let node = NodeAccess::new(Box::new(move || {
        session.state::<AppState>().download_session()
    }));
    let Ok(node) = node else { return };
    let mut synced: Option<(u64, Instant)> = None;
    loop {
        let session = node.session().ok().map(|session| session.generation);
        let due = synced.is_none_or(|(with, at)| Some(with) != session || at.elapsed() >= EVERY);
        if due && session.is_some() {
            sync_all(&app, &syncing, &node).await;
        }
        if due {
            synced = session.map(|session| (session, Instant::now()));
        }
        tokio::select! {
            () = syncing.wake.notified() => {
                tokio::time::sleep(AFTER_CHANGE).await;
                synced = None;
            }
            () = tokio::time::sleep(LOOK) => {}
        }
    }
}

async fn sync_all(app: &AppHandle, syncing: &Arc<Syncing>, node: &NodeAccess) {
    let data_dir = app.state::<AppState>().data_dir().to_owned();
    let grants = app.state::<Arc<Grants>>().inner().clone();
    let (root, asked) = (data_dir.clone(), grants.clone());
    let wanted = super::blocking(move || {
        let ids = super::ids(&root).into_iter();
        Ok(ids
            .filter(|id| permitted(&root, &asked, id).is_some())
            .collect::<Vec<_>>())
    });
    for id in wanted.await.unwrap_or_default() {
        if !crate::modules::is_enabled(app, &id) {
            continue;
        }
        let module = Module {
            data_dir: data_dir.clone(),
            grants: grants.clone(),
            syncing: syncing.clone(),
            id,
        };
        syncing.note(&module.id, &module.round(node).await);
    }
}

#[cfg(test)]
pub async fn once(
    data_dir: &Path,
    grants: &Arc<Grants>,
    node: &NodeAccess,
    id: &str,
) -> AppResult<()> {
    let module = Module {
        data_dir: data_dir.to_owned(),
        grants: grants.clone(),
        syncing: Arc::default(),
        id: id.to_owned(),
    };
    module.round(node).await
}
