//! On-demand 3-way Drive synchronization primitives.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Copy)]
#[serde(rename_all = "snake_case")]
pub enum DriveKind {
    File,
    Folder,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BaseEntry {
    pub relative_path: String,
    pub kind: DriveKind,
    pub base_sha256: Option<String>,
    pub base_revision: i64,
    pub last_mtime_ms: Option<i64>,
    pub last_size: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalEntry {
    pub relative_path: String,
    pub kind: DriveKind,
    pub sha256: Option<String>,
    pub mtime_ms: Option<i64>,
    pub size: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub id: String,
    pub relative_path: String,
    pub kind: DriveKind,
    pub blob_sha256: Option<String>,
    pub size_bytes: i64,
    pub revision: i64,
    pub is_deleted: bool,
    pub mime_type: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Copy)]
#[serde(rename_all = "snake_case")]
pub enum SyncAction {
    PushCreate,
    PullCreate,
    PushUpdate,
    PullUpdate,
    PushDelete,
    PullDelete,
    FastForward,
    ConflictModifyModify,
    ConflictModifyDelete,
    ConflictDeleteModify,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlannedChange {
    pub relative_path: String,
    pub action: SyncAction,
    pub local_sha256: Option<String>,
    pub remote_sha256: Option<String>,
    pub remote_revision: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct MirrorPreview {
    pub files_to_copy: usize,
    pub folders_to_create: usize,
    pub files_to_replace: usize,
    pub folders_to_replace: usize,
    pub files_to_delete: usize,
    pub folders_to_delete: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct SyncPlan {
    pub changes: Vec<PlannedChange>,
    pub conflicts: Vec<PlannedChange>,
    pub head_revision: i64,
    pub local_changes: usize,
    pub remote_changes: usize,
    pub snapshot_id: String,
    pub mirror_pc_to_server: MirrorPreview,
    pub mirror_server_to_pc: MirrorPreview,
}

pub fn mirror_pc_to_server(local: &[LocalEntry], remote: &[RemoteEntry]) -> MirrorPreview {
    let l: BTreeMap<_, _> = local
        .iter()
        .map(|x| (x.relative_path.as_str(), x))
        .collect();
    let r: BTreeMap<_, _> = remote
        .iter()
        .filter(|x| !x.is_deleted)
        .map(|x| (x.relative_path.as_str(), x))
        .collect();
    let mut p = MirrorPreview::default();
    for (path, src) in &l {
        match r.get(path) {
            None => {
                if src.kind == DriveKind::File {
                    p.files_to_copy += 1
                } else {
                    p.folders_to_create += 1
                }
            }
            Some(dst) if src.kind != dst.kind => {
                if src.kind == DriveKind::File {
                    p.files_to_replace += 1
                } else {
                    p.folders_to_replace += 1
                }
            }
            Some(dst) if src.kind == DriveKind::File && src.sha256 != dst.blob_sha256 => {
                p.files_to_replace += 1
            }
            _ => {}
        }
    }
    for (path, dst) in &r {
        if !l.contains_key(path) {
            if dst.kind == DriveKind::File {
                p.files_to_delete += 1
            } else {
                p.folders_to_delete += 1
            }
        }
    }
    p
}
pub fn mirror_server_to_pc(local: &[LocalEntry], remote: &[RemoteEntry]) -> MirrorPreview {
    let r: BTreeMap<_, _> = remote
        .iter()
        .filter(|x| !x.is_deleted)
        .map(|x| (x.relative_path.as_str(), x))
        .collect();
    let l: BTreeMap<_, _> = local
        .iter()
        .map(|x| (x.relative_path.as_str(), x))
        .collect();
    let mut p = MirrorPreview::default();
    for (path, src) in &r {
        match l.get(path) {
            None => {
                if src.kind == DriveKind::File {
                    p.files_to_copy += 1
                } else {
                    p.folders_to_create += 1
                }
            }
            Some(dst) if src.kind != dst.kind => {
                if src.kind == DriveKind::File {
                    p.files_to_replace += 1
                } else {
                    p.folders_to_replace += 1
                }
            }
            Some(dst) if src.kind == DriveKind::File && src.blob_sha256 != dst.sha256 => {
                p.files_to_replace += 1
            }
            _ => {}
        }
    }
    for (path, dst) in &l {
        if !r.contains_key(path) {
            if dst.kind == DriveKind::File {
                p.files_to_delete += 1
            } else {
                p.folders_to_delete += 1
            }
        }
    }
    p
}

fn hash_field(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}
pub fn local_snapshot_id(local: &[LocalEntry]) -> String {
    let mut sorted: Vec<_> = local.iter().collect();
    sorted.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    let mut hash = Sha256::new();
    for entry in sorted {
        hash_field(&mut hash, &entry.relative_path);
        hash_field(
            &mut hash,
            if entry.kind == DriveKind::File {
                "file"
            } else {
                "folder"
            },
        );
        hash_field(&mut hash, entry.sha256.as_deref().unwrap_or(""));
    }
    format!("{:x}", hash.finalize())
}
pub fn sync_snapshot_id(
    head_revision: i64,
    local: &[LocalEntry],
    remote: &[RemoteEntry],
) -> String {
    let mut hash = Sha256::new();
    hash.update(head_revision.to_be_bytes());
    hash_field(&mut hash, &local_snapshot_id(local));
    let mut sorted: Vec<_> = remote.iter().collect();
    sorted.sort_by(|a, b| {
        a.relative_path
            .cmp(&b.relative_path)
            .then(a.revision.cmp(&b.revision))
    });
    for entry in sorted {
        hash_field(&mut hash, &entry.relative_path);
        hash_field(&mut hash, &entry.revision.to_string());
        hash_field(
            &mut hash,
            if entry.kind == DriveKind::File {
                "file"
            } else {
                "folder"
            },
        );
        hash_field(&mut hash, entry.blob_sha256.as_deref().unwrap_or(""));
        hash_field(
            &mut hash,
            if entry.is_deleted {
                "deleted"
            } else {
                "active"
            },
        );
    }
    format!("{:x}", hash.finalize())
}

fn local_matches_base(base: &BaseEntry, local: &LocalEntry) -> bool {
    base.kind == local.kind && (base.kind == DriveKind::Folder || base.base_sha256 == local.sha256)
}
fn remote_matches_base(base: &BaseEntry, remote: &RemoteEntry) -> bool {
    base.kind == remote.kind
        && (base.kind == DriveKind::Folder || base.base_sha256 == remote.blob_sha256)
}
fn local_matches_remote(local: &LocalEntry, remote: &RemoteEntry) -> bool {
    local.kind == remote.kind
        && (local.kind == DriveKind::Folder || local.sha256 == remote.blob_sha256)
}

/// Deterministic Base/Local/Remote reconciliation. Missing local/remote entries
/// are interpreted as deletion only when a Base entry exists.
pub fn plan_diff(
    base: &[BaseEntry],
    local: &[LocalEntry],
    remote: &[RemoteEntry],
    head_revision: i64,
) -> SyncPlan {
    let b: BTreeMap<_, _> = base.iter().map(|x| (x.relative_path.as_str(), x)).collect();
    let l: BTreeMap<_, _> = local
        .iter()
        .map(|x| (x.relative_path.as_str(), x))
        .collect();
    let r: BTreeMap<_, _> = remote
        .iter()
        .filter(|x| !x.is_deleted)
        .map(|x| (x.relative_path.as_str(), x))
        .collect();
    let mut keys = BTreeSet::new();
    keys.extend(b.keys().copied());
    keys.extend(l.keys().copied());
    keys.extend(r.keys().copied());
    let mut plan = SyncPlan {
        head_revision,
        ..SyncPlan::default()
    };
    for p in keys {
        let local_exists = l.contains_key(p);
        let remote_exists = r.contains_key(p);
        let base_entry = b.get(p).copied();
        let local_entry = l.get(p).copied();
        let remote_entry = r.get(p).copied();
        let action = match (b.contains_key(p), local_exists, remote_exists) {
            (false, true, false) => Some(SyncAction::PushCreate),
            (false, false, true) => Some(SyncAction::PullCreate),
            (false, true, true) => {
                if local_matches_remote(local_entry.unwrap(), remote_entry.unwrap()) {
                    None
                } else {
                    Some(SyncAction::ConflictModifyModify)
                }
            }
            (true, true, true) => {
                let lc = !local_matches_base(base_entry.unwrap(), local_entry.unwrap());
                let rc = !remote_matches_base(base_entry.unwrap(), remote_entry.unwrap());
                match (lc, rc) {
                    (false, false) => None,
                    (false, true) => Some(SyncAction::PullUpdate),
                    (true, false) => Some(SyncAction::PushUpdate),
                    (true, true)
                        if local_matches_remote(local_entry.unwrap(), remote_entry.unwrap()) =>
                    {
                        Some(SyncAction::FastForward)
                    }
                    (true, true) => Some(SyncAction::ConflictModifyModify),
                }
            }
            (true, false, true) => {
                if remote_matches_base(base_entry.unwrap(), remote_entry.unwrap()) {
                    Some(SyncAction::PushDelete)
                } else {
                    Some(SyncAction::ConflictDeleteModify)
                }
            }
            (true, true, false) => {
                if local_matches_base(base_entry.unwrap(), local_entry.unwrap()) {
                    Some(SyncAction::PullDelete)
                } else {
                    Some(SyncAction::ConflictModifyDelete)
                }
            }
            _ => None,
        };
        if let Some(action) = action {
            let lv = local_entry.and_then(|x| x.sha256.as_deref());
            let rv = remote_entry.and_then(|x| x.blob_sha256.as_deref());
            let c = PlannedChange {
                relative_path: p.to_owned(),
                action,
                local_sha256: lv.map(str::to_owned),
                remote_sha256: rv.map(str::to_owned),
                remote_revision: r.get(p).map(|n| n.revision),
            };
            if matches!(
                action,
                SyncAction::ConflictModifyModify
                    | SyncAction::ConflictModifyDelete
                    | SyncAction::ConflictDeleteModify
            ) {
                plan.conflicts.push(c)
            } else {
                plan.changes.push(c)
            }
        }
    }
    let (mut local_changes, mut remote_changes) = (0, 0);
    for c in plan.changes.iter().chain(plan.conflicts.iter()) {
        match c.action {
            SyncAction::PushCreate | SyncAction::PushUpdate | SyncAction::PushDelete => {
                local_changes += 1
            }
            SyncAction::PullCreate | SyncAction::PullUpdate | SyncAction::PullDelete => {
                remote_changes += 1
            }
            SyncAction::ConflictModifyModify
            | SyncAction::ConflictModifyDelete
            | SyncAction::ConflictDeleteModify => {
                local_changes += 1;
                remote_changes += 1;
            }
            SyncAction::FastForward => {}
        }
    }
    plan.local_changes = local_changes;
    plan.remote_changes = remote_changes;
    plan.mirror_pc_to_server = mirror_pc_to_server(local, remote);
    plan.mirror_server_to_pc = mirror_server_to_pc(local, remote);
    plan.snapshot_id = sync_snapshot_id(head_revision, local, remote);
    plan
}

pub fn cached_hash_if_unchanged(
    base: &BaseEntry,
    mtime_ms: Option<i64>,
    size: i64,
) -> Option<String> {
    if base.last_mtime_ms == mtime_ms && base.last_size == Some(size) {
        base.base_sha256.clone()
    } else {
        None
    }
}

pub fn conflict_copy_name(relative_path: &str, unix_seconds: u64) -> Result<String, String> {
    let path = Path::new(relative_path);
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or_else(|| "invalid conflict filename".to_owned())?;
    let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or(name);
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .map(|v| format!(".{v}"))
        .unwrap_or_default();
    let copied = format!("{stem} (conflict-{unix_seconds}){ext}");
    let parent = path.parent().and_then(|v| v.to_str()).unwrap_or("");
    Ok(if parent.is_empty() {
        copied
    } else {
        format!("{parent}/{copied}")
    })
}

/// Scan without following symlinks. The saved `(mtime,size)` pair is a fast
/// path: a matching file reuses the Base digest and is not read again.
pub fn scan_local_dir(root: &Path, base: &[BaseEntry]) -> Result<Vec<LocalEntry>, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    fn walk(
        root: &Path,
        dir: &Path,
        base: &BTreeMap<String, &BaseEntry>,
        out: &mut Vec<LocalEntry>,
    ) -> Result<(), String> {
        let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".DS_Store"
                || name == "Thumbs.db"
                || name.eq_ignore_ascii_case("desktop.ini")
                || (name.starts_with('.') && name.ends_with(".tmp"))
            {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if meta.is_dir() {
                out.push(LocalEntry {
                    relative_path: rel.clone(),
                    kind: DriveKind::Folder,
                    sha256: None,
                    mtime_ms: None,
                    size: 0,
                });
                walk(root, &path, base, out)?;
            } else if meta.is_file() {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64);
                let size = meta.len() as i64;
                let prior = base.get(&rel);
                let cached = prior.and_then(|b| cached_hash_if_unchanged(b, mtime, size));
                let sha = if let Some(hash) = cached {
                    Some(hash)
                } else {
                    let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
                    let mut h = Sha256::new();
                    let mut buf = [0u8; 128 * 1024];
                    loop {
                        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
                        if n == 0 {
                            break;
                        }
                        h.update(&buf[..n]);
                    }
                    Some(format!("{:x}", h.finalize()))
                };
                out.push(LocalEntry {
                    relative_path: rel,
                    kind: DriveKind::File,
                    sha256: sha,
                    mtime_ms: mtime,
                    size,
                });
            }
        }
        Ok(())
    }
    let map = base.iter().map(|b| (b.relative_path.clone(), b)).collect();
    walk(&root, &root, &map, &mut result)?;
    Ok(result)
}

/// Return a safe path beneath the selected mount. Existing symlinks are
/// canonicalized and rejected if they escape the mount root.
pub fn safe_target(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if rel.as_os_str().is_empty()
        || rel.is_absolute()
        || relative.contains('\\')
        || relative.contains('\0')
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir
                    | Component::CurDir
                    | Component::RootDir
                    | Component::Prefix(_)
            )
        })
    {
        return Err("unsafe relative path".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut candidate = root.clone();
    for component in rel.components() {
        if let Component::Normal(part) = component {
            candidate.push(part);
            if candidate.exists() {
                let real = candidate.canonicalize().map_err(|e| e.to_string())?;
                if !real.starts_with(&root) {
                    return Err("path escapes Drive mount".into());
                }
                candidate = real;
            }
        }
    }
    if !candidate.starts_with(&root) {
        return Err("path escapes Drive mount".into());
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn truth_table_basic_diffs() {
        let b = vec![BaseEntry {
            relative_path: "a".into(),
            kind: DriveKind::File,
            base_sha256: Some("b".into()),
            base_revision: 1,
            last_mtime_ms: None,
            last_size: None,
        }];
        let local = vec![LocalEntry {
            relative_path: "a".into(),
            kind: DriveKind::File,
            sha256: Some("l".into()),
            mtime_ms: None,
            size: 1,
        }];
        let remote = vec![RemoteEntry {
            id: "1".into(),
            relative_path: "a".into(),
            kind: DriveKind::File,
            blob_sha256: Some("b".into()),
            size_bytes: 1,
            revision: 1,
            is_deleted: false,
            mime_type: None,
        }];
        assert_eq!(
            plan_diff(&b, &local, &remote, 1).changes[0].action,
            SyncAction::PushUpdate
        );
        let changed = vec![RemoteEntry {
            blob_sha256: Some("r".into()),
            ..remote[0].clone()
        }];
        assert_eq!(
            plan_diff(&b, &local, &changed, 2).conflicts[0].action,
            SyncAction::ConflictModifyModify
        );
    }
    #[test]
    fn exact_mirror_previews_count_copies_replacements_and_deletions() {
        let local = vec![
            LocalEntry {
                relative_path: "same.txt".into(),
                kind: DriveKind::File,
                sha256: Some("local".into()),
                mtime_ms: None,
                size: 1,
            },
            LocalEntry {
                relative_path: "new.txt".into(),
                kind: DriveKind::File,
                sha256: Some("new".into()),
                mtime_ms: None,
                size: 3,
            },
            LocalEntry {
                relative_path: "docs".into(),
                kind: DriveKind::Folder,
                sha256: None,
                mtime_ms: None,
                size: 0,
            },
        ];
        let remote = vec![
            RemoteEntry {
                id: "1".into(),
                relative_path: "same.txt".into(),
                kind: DriveKind::File,
                blob_sha256: Some("remote".into()),
                size_bytes: 1,
                revision: 1,
                is_deleted: false,
                mime_type: None,
            },
            RemoteEntry {
                id: "2".into(),
                relative_path: "old.txt".into(),
                kind: DriveKind::File,
                blob_sha256: Some("old".into()),
                size_bytes: 1,
                revision: 1,
                is_deleted: false,
                mime_type: None,
            },
            RemoteEntry {
                id: "3".into(),
                relative_path: "docs".into(),
                kind: DriveKind::Folder,
                blob_sha256: None,
                size_bytes: 0,
                revision: 1,
                is_deleted: false,
                mime_type: None,
            },
        ];
        let pc = mirror_pc_to_server(&local, &remote);
        assert_eq!(pc.files_to_copy, 1);
        assert_eq!(pc.files_to_replace, 1);
        assert_eq!(pc.files_to_delete, 1);
        let server = mirror_server_to_pc(&local, &remote);
        assert_eq!(server.files_to_copy, 1);
        assert_eq!(server.files_to_replace, 1);
        assert_eq!(server.files_to_delete, 1);
    }
    #[test]
    fn plan_records_directional_changes() {
        let b = vec![BaseEntry {
            relative_path: "a".into(),
            kind: DriveKind::File,
            base_sha256: Some("b".into()),
            base_revision: 1,
            last_mtime_ms: None,
            last_size: None,
        }];
        let local = vec![LocalEntry {
            relative_path: "a".into(),
            kind: DriveKind::File,
            sha256: Some("l".into()),
            mtime_ms: None,
            size: 1,
        }];
        let remote = vec![RemoteEntry {
            id: "1".into(),
            relative_path: "a".into(),
            kind: DriveKind::File,
            blob_sha256: Some("b".into()),
            size_bytes: 1,
            revision: 1,
            is_deleted: false,
            mime_type: None,
        }];
        let plan = plan_diff(&b, &local, &remote, 1);
        assert_eq!(plan.local_changes, 1);
        assert_eq!(plan.remote_changes, 0);
    }
    #[test]
    fn rejects_parent_escape() {
        let d = tempdir().unwrap();
        assert!(safe_target(d.path(), "../outside").is_err());
    }
    #[test]
    fn unchanged_mtime_and_size_reuses_saved_hash() {
        let b = BaseEntry {
            relative_path: "a".into(),
            kind: DriveKind::File,
            base_sha256: Some("abc".into()),
            base_revision: 1,
            last_mtime_ms: Some(20),
            last_size: Some(5),
        };
        assert_eq!(
            cached_hash_if_unchanged(&b, Some(20), 5).as_deref(),
            Some("abc")
        );
        assert_eq!(cached_hash_if_unchanged(&b, Some(21), 5), None);
    }
    #[test]
    fn conflict_copy_keeps_extension_and_folder() {
        assert_eq!(
            conflict_copy_name("docs/a.txt", 42).unwrap(),
            "docs/a (conflict-42).txt"
        );
    }
    #[cfg(unix)]
    #[test]
    fn rejects_escaping_symlink() {
        let d = tempdir().unwrap();
        let outside = tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), d.path().join("link")).unwrap();
        assert!(safe_target(d.path(), "link/file").is_err());
    }
}

// The variants are the wire names the UI sends (`KeepLocal`, `KeepRemote`, ...).
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum ConflictResolution {
    KeepLocal,
    KeepRemote,
    KeepBoth,
}
#[derive(Clone, Debug, Serialize)]
pub struct SyncSummary {
    pub pushed: usize,
    pub pulled: usize,
    pub deleted: usize,
    pub head_revision: i64,
}
#[derive(Deserialize)]
struct RemoteState {
    head_revision: i64,
    nodes: Vec<RemoteEntry>,
}
#[derive(Deserialize)]
struct MissingState {
    missing: Vec<String>,
}

pub async fn execute_workspace_sync(
    node: &crate::node::NodeClient,
    session: &crate::state::DownloadSession,
    library: &crate::library::Library,
    mount: &crate::library::DriveMount,
    resolutions: std::collections::HashMap<String, ConflictResolution>,
) -> crate::error::AppResult<SyncSummary> {
    use crate::error::AppError;
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let origin = &mount.node_origin;
    let ws = mount.workspace_id;
    let root = Path::new(&mount.local_path)
        .canonicalize()
        .map_err(|e| AppError::Storage(e.to_string()))?;
    let base = library.drive_index(origin, ws)?;
    let mut local = scan_local_dir(&root, &base).map_err(AppError::Storage)?;
    let state_path = format!("/api/drive/workspaces/{ws}/sync/state?since_revision=0");
    let response = node
        .get_authenticated(&session.node_url, &state_path, &session.credential)
        .await?;
    if !response.status().is_success() {
        return Err(AppError::NodeUnavailable(format!(
            "Drive state HTTP {}",
            response.status()
        )));
    }
    let remote: RemoteState = response
        .json()
        .await
        .map_err(|e| AppError::InvalidNodeResponse(e.to_string()))?;
    let plan = plan_diff(&base, &local, &remote.nodes, remote.head_revision);
    let active: BTreeMap<String, RemoteEntry> = remote
        .nodes
        .iter()
        .filter(|n| !n.is_deleted)
        .map(|n| (n.relative_path.clone(), n.clone()))
        .collect();
    let local_map: BTreeMap<String, LocalEntry> = local
        .iter()
        .map(|n| (n.relative_path.clone(), n.clone()))
        .collect();
    let mut upload_sources: BTreeMap<String, String> = local
        .iter()
        .filter_map(|n| {
            n.sha256
                .as_ref()
                .map(|h| (h.clone(), n.relative_path.clone()))
        })
        .collect();
    let mut ops: Vec<serde_json::Value> = Vec::new();
    let mut pulls: BTreeMap<String, RemoteEntry> = BTreeMap::new();
    let mut local_deletes: BTreeSet<String> = BTreeSet::new();
    let mut push_hashes = BTreeSet::new();
    let push_path = |p: &str,
                     le: Option<&LocalEntry>,
                     ops: &mut Vec<serde_json::Value>,
                     hashes: &mut BTreeSet<String>| {
        if let Some(le) = le {
            if le.kind == DriveKind::Folder {
                ops.push(serde_json::json!({"op":"upsert_folder","relative_path":p}));
            } else if let Some(hash) = &le.sha256 {
                hashes.insert(hash.clone());
                ops.push(serde_json::json!({"op":"upsert_file","relative_path":p,"sha256":hash,"size_bytes":le.size,"mime_type":"application/octet-stream"}));
            }
        }
    };
    for c in &plan.changes {
        match c.action {
            SyncAction::PushCreate | SyncAction::PushUpdate => push_path(
                &c.relative_path,
                local_map.get(&c.relative_path),
                &mut ops,
                &mut push_hashes,
            ),
            SyncAction::PushDelete => {
                ops.push(serde_json::json!({"op":"delete","relative_path":c.relative_path}))
            }
            SyncAction::PullCreate | SyncAction::PullUpdate => {
                if let Some(r) = active.get(&c.relative_path) {
                    pulls.insert(c.relative_path.clone(), r.clone());
                }
            }
            SyncAction::PullDelete => {
                local_deletes.insert(c.relative_path.clone());
            }
            SyncAction::FastForward => {}
            _ => {}
        }
    }
    for c in &plan.conflicts {
        let resolution = resolutions.get(&c.relative_path).ok_or_else(|| {
            AppError::InvalidPackage(format!(
                "conflict resolution missing for {}",
                c.relative_path
            ))
        })?;
        let le = local_map.get(&c.relative_path);
        let re = active.get(&c.relative_path);
        match resolution {
            ConflictResolution::KeepLocal => {
                if let Some(l) = le {
                    push_path(&c.relative_path, Some(l), &mut ops, &mut push_hashes)
                } else {
                    ops.push(serde_json::json!({"op":"delete","relative_path":c.relative_path}));
                }
            }
            ConflictResolution::KeepRemote => {
                if let Some(r) = re {
                    pulls.insert(c.relative_path.clone(), r.clone());
                } else {
                    local_deletes.insert(c.relative_path.clone());
                }
            }
            ConflictResolution::KeepBoth => {
                if let Some(l) = le {
                    if l.kind != DriveKind::File {
                        return Err(AppError::InvalidPackage(
                            "KeepBoth currently requires a file conflict".into(),
                        ));
                    }
                    let old = safe_target(&root, &c.relative_path).map_err(AppError::Storage)?;
                    let suffix = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let mut new_rel = conflict_copy_name(&c.relative_path, suffix)
                        .map_err(AppError::InvalidPackage)?;
                    let mut attempt = 1u32;
                    while safe_target(&root, &new_rel)
                        .map_err(AppError::Storage)?
                        .exists()
                    {
                        new_rel = conflict_copy_name(&c.relative_path, suffix + attempt as u64)
                            .map_err(AppError::InvalidPackage)?;
                        attempt += 1;
                    }
                    let new_path = safe_target(&root, &new_rel).map_err(AppError::Storage)?;
                    std::fs::rename(old, new_path).map_err(|e| AppError::Storage(e.to_string()))?;
                    if let Some(hash) = &l.sha256 {
                        upload_sources.insert(hash.clone(), new_rel.clone());
                    }
                    let mut copied = l.clone();
                    copied.relative_path = new_rel.clone();
                    push_path(&new_rel, Some(&copied), &mut ops, &mut push_hashes);
                    if let Some(r) = re {
                        pulls.insert(c.relative_path.clone(), r.clone());
                    }
                }
            }
        }
    }
    // Upload only the CAS objects the server does not already have.
    if !push_hashes.is_empty() {
        let response = node
            .post_authenticated_json(
                &session.node_url,
                "/api/drive/blobs/missing",
                &session.credential,
                &serde_json::json!({"sha256_list":push_hashes}),
            )
            .await?;
        if !response.status().is_success() {
            return Err(AppError::NodeUnavailable(format!(
                "Drive missing-blobs HTTP {}",
                response.status()
            )));
        }
        let missing: MissingState = response
            .json()
            .await
            .map_err(|e| AppError::InvalidNodeResponse(e.to_string()))?;
        for hash in missing.missing {
            let rel = upload_sources.get(&hash).ok_or_else(|| {
                AppError::Storage(format!("local source for blob {hash} not found"))
            })?;
            let path = safe_target(&root, rel).map_err(AppError::Storage)?;
            let response = node
                .put_authenticated_file(
                    &session.node_url,
                    &format!("/api/drive/blobs/{hash}"),
                    &session.credential,
                    &path,
                )
                .await?;
            if !response.status().is_success() {
                return Err(AppError::NodeUnavailable(format!(
                    "Drive blob upload HTTP {}",
                    response.status()
                )));
            }
        }
    }
    // Parents before children for upserts; deepest deletes first.
    ops.sort_by(|a, b| {
        let pa = a["relative_path"].as_str().unwrap_or("");
        let pb = b["relative_path"].as_str().unwrap_or("");
        let da = pa.matches('/').count();
        let db = pb.matches('/').count();
        let ad = a["op"] == "delete";
        let bd = b["op"] == "delete";
        match (ad, bd) {
            (true, true) => db.cmp(&da).then_with(|| pa.cmp(pb)),
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (false, false) => da.cmp(&db).then_with(|| pa.cmp(pb)),
        }
    });
    if !ops.is_empty() {
        let response = node
            .post_authenticated_json(
                &session.node_url,
                &format!("/api/drive/workspaces/{ws}/sync/commit"),
                &session.credential,
                &serde_json::json!({"expected_revision":remote.head_revision,"operations":ops}),
            )
            .await?;
        if response.status().as_u16() == 409 {
            return Err(AppError::NodeUnavailable(
                "Drive changed remotely; inspect the plan again".into(),
            ));
        }
        if !response.status().is_success() {
            return Err(AppError::NodeUnavailable(format!(
                "Drive commit HTTP {}",
                response.status()
            )));
        }
    }
    // Apply remote deletions deepest-first and remote content by streaming to a staging file.
    let mut delete_order: Vec<_> = local_deletes.iter().cloned().collect();
    delete_order.sort_by_key(|p| std::cmp::Reverse(p.matches('/').count()));
    for rel in delete_order {
        let target = safe_target(&root, &rel).map_err(AppError::Storage)?;
        if target.is_file() {
            std::fs::remove_file(target).map_err(|e| AppError::Storage(e.to_string()))?;
        } else if target.is_dir() {
            let _ = std::fs::remove_dir(target);
        }
    }
    let mut pulled = 0;
    for (rel, r) in pulls {
        let target = safe_target(&root, &rel).map_err(AppError::Storage)?;
        if r.kind == DriveKind::Folder {
            std::fs::create_dir_all(&target).map_err(|e| AppError::Storage(e.to_string()))?;
            continue;
        }
        let hash = r
            .blob_sha256
            .as_deref()
            .ok_or_else(|| AppError::InvalidNodeResponse("remote file has no blob hash".into()))?;
        let response = node
            .get_authenticated(
                &session.node_url,
                &format!("/api/drive/blobs/{hash}"),
                &session.credential,
            )
            .await?;
        if !response.status().is_success() {
            return Err(AppError::NodeUnavailable(format!(
                "Drive blob download HTTP {}",
                response.status()
            )));
        }
        let mut stream = response.bytes_stream();
        let staged =
            tempfile::NamedTempFile::new_in(&root).map_err(|e| AppError::Storage(e.to_string()))?;
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(staged.path())
            .await
            .map_err(|e| AppError::Storage(e.to_string()))?;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| AppError::Download(e.to_string()))?;
            file.write_all(&chunk)
                .await
                .map_err(|e| AppError::Storage(e.to_string()))?;
        }
        file.sync_all()
            .await
            .map_err(|e| AppError::Storage(e.to_string()))?;
        drop(file);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::Storage(e.to_string()))?;
        }
        let root_check = target
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .ok_or_else(|| AppError::Storage("invalid Drive target parent".into()))?;
        if !root_check.starts_with(&root) {
            return Err(AppError::Storage("Drive target escaped mount".into()));
        }
        let mut reader =
            std::fs::File::open(staged.path()).map_err(|e| AppError::Storage(e.to_string()))?;
        crate::atomic_file::write_user_stream(&target, &mut reader)?;
        pulled += 1;
    }
    let response = node
        .get_authenticated(&session.node_url, &state_path, &session.credential)
        .await?;
    if !response.status().is_success() {
        return Err(AppError::NodeUnavailable(format!(
            "Drive state refresh HTTP {}",
            response.status()
        )));
    }
    let fresh: RemoteState = response
        .json()
        .await
        .map_err(|e| AppError::InvalidNodeResponse(e.to_string()))?;
    let head = fresh.head_revision;
    local = scan_local_dir(&root, &[]).map_err(AppError::Storage)?;
    library.update_drive_index(origin, ws, head, &fresh.nodes, &local)?;
    Ok(SyncSummary {
        pushed: push_hashes.len(),
        pulled,
        deleted: local_deletes.len(),
        head_revision: head,
    })
}
