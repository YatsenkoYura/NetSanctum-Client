//! Explicit one-way, exact-copy Drive mirrors. A fresh revision is checked before
//! replacing either side; the UI must show the destructive preview first.
use crate::drive_sync::{
    DriveKind, LocalEntry, MirrorPreview, RemoteEntry, safe_target, scan_local_dir,
};
use crate::error::{AppError, AppResult};
use crate::library::{DriveMount, Library};
use crate::node::NodeClient;
use crate::state::DownloadSession;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorDirection {
    ServerToPc,
    PcToServer,
}

#[derive(Clone, Debug, Serialize)]
pub struct MirrorSummary {
    pub direction: MirrorDirection,
    pub copied_files: usize,
    pub replaced_files: usize,
    pub deleted_files: usize,
    pub created_folders: usize,
    pub replaced_folders: usize,
    pub deleted_folders: usize,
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
#[derive(Deserialize)]
struct CommitState {
    head_revision: i64,
}

fn active_remote(nodes: &[RemoteEntry]) -> BTreeMap<String, RemoteEntry> {
    nodes
        .iter()
        .filter(|n| !n.is_deleted)
        .map(|n| (n.relative_path.clone(), n.clone()))
        .collect()
}
fn path_roots(mut paths: Vec<String>) -> Vec<String> {
    paths.sort_by_key(|p| (p.matches('/').count(), p.clone()));
    paths.dedup();
    let mut roots: Vec<String> = Vec::new();
    for path in paths {
        if !roots
            .iter()
            .any(|parent| path.starts_with(&format!("{parent}/")))
        {
            roots.push(path);
        }
    }
    roots
}
fn same_entry(local: &LocalEntry, remote: &RemoteEntry) -> bool {
    local.kind == remote.kind
        && (local.kind == DriveKind::Folder || local.sha256 == remote.blob_sha256)
}
fn preview_for(
    direction: MirrorDirection,
    local: &[LocalEntry],
    remote: &[RemoteEntry],
) -> MirrorPreview {
    match direction {
        MirrorDirection::PcToServer => crate::drive_sync::mirror_pc_to_server(local, remote),
        MirrorDirection::ServerToPc => crate::drive_sync::mirror_server_to_pc(local, remote),
    }
}

pub async fn mirror_workspace(
    node: &NodeClient,
    session: &DownloadSession,
    library: &Library,
    mount: &DriveMount,
    direction: MirrorDirection,
    expected_snapshot: &str,
) -> AppResult<MirrorSummary> {
    let workspace_id = mount.workspace_id;
    let root = Path::new(&mount.local_path)
        .canonicalize()
        .map_err(|e| AppError::Storage(e.to_string()))?;
    let local = scan_local_dir(&root, &[]).map_err(AppError::Storage)?;
    let state_path = format!("/api/drive/workspaces/{workspace_id}/sync/state?since_revision=0");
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
    let initial_head = remote.head_revision;
    let actual_snapshot = crate::drive_sync::sync_snapshot_id(initial_head, &local, &remote.nodes);
    if actual_snapshot != expected_snapshot {
        return Err(AppError::NodeUnavailable(
            "Drive changed after the preview; compare again before creating an exact copy".into(),
        ));
    }
    let active = active_remote(&remote.nodes);
    let local_map: BTreeMap<String, LocalEntry> = local
        .iter()
        .map(|n| (n.relative_path.clone(), n.clone()))
        .collect();
    let preview = preview_for(direction, &local, &remote.nodes);

    match direction {
        MirrorDirection::PcToServer => {
            mirror_pc_to_server(
                node,
                session,
                library,
                mount,
                &root,
                &local,
                &local_map,
                &active,
                &state_path,
                initial_head,
                &preview,
            )
            .await
        }
        MirrorDirection::ServerToPc => {
            mirror_server_to_pc(
                node,
                session,
                library,
                mount,
                &root,
                &local,
                &local_map,
                &active,
                &state_path,
                initial_head,
                &preview,
            )
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn mirror_pc_to_server(
    node: &NodeClient,
    session: &DownloadSession,
    library: &Library,
    mount: &DriveMount,
    root: &Path,
    local: &[LocalEntry],
    local_map: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, RemoteEntry>,
    state_path: &str,
    initial_head: i64,
    preview: &MirrorPreview,
) -> AppResult<MirrorSummary> {
    let mut delete_paths = Vec::new();
    for (path, r) in remote {
        if local_map
            .get(path)
            .map(|l| l.kind != r.kind)
            .unwrap_or(true)
        {
            delete_paths.push(path.clone());
        }
    }
    let delete_paths = path_roots(delete_paths);
    let mut deletes: Vec<serde_json::Value> = delete_paths
        .iter()
        .map(|p| serde_json::json!({"op":"delete","relative_path":p}))
        .collect();

    let mut upserts = Vec::new();
    let mut hashes = BTreeSet::new();
    let mut upload_sources = BTreeMap::<String, String>::new();
    for (path, l) in local_map {
        let remote_entry = remote.get(path);
        if remote_entry.map(|r| same_entry(l, r)).unwrap_or(false) {
            continue;
        }
        match l.kind {
            DriveKind::Folder => {
                upserts.push(serde_json::json!({"op":"upsert_folder","relative_path":path}))
            }
            DriveKind::File => {
                let hash = l
                    .sha256
                    .as_ref()
                    .ok_or_else(|| AppError::Storage(format!("missing local hash for {path}")))?;
                hashes.insert(hash.clone());
                upload_sources
                    .entry(hash.clone())
                    .or_insert_with(|| path.clone());
                upserts.push(serde_json::json!({"op":"upsert_file","relative_path":path,"sha256":hash,"size_bytes":l.size,"mime_type":"application/octet-stream"}));
            }
        }
    }
    upserts.sort_by(|a, b| {
        let pa = a["relative_path"].as_str().unwrap_or("");
        let pb = b["relative_path"].as_str().unwrap_or("");
        pa.matches('/')
            .count()
            .cmp(&pb.matches('/').count())
            .then_with(|| pa.cmp(pb))
    });

    let hash_list: Vec<String> = hashes.into_iter().collect();
    for batch in hash_list.chunks(1000) {
        let response = node
            .post_authenticated_json(
                &session.node_url,
                "/api/drive/blobs/missing",
                &session.credential,
                &serde_json::json!({"sha256_list":batch}),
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
            let path = safe_target(root, rel).map_err(AppError::Storage)?;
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

    let local_check = scan_local_dir(root, &[]).map_err(AppError::Storage)?;
    if crate::drive_sync::local_snapshot_id(&local_check)
        != crate::drive_sync::local_snapshot_id(local)
    {
        return Err(AppError::NodeUnavailable(
            "Files on the PC changed while preparing the mirror; compare again".into(),
        ));
    }
    deletes.extend(upserts);
    if deletes.len() > 5000 {
        return Err(AppError::InvalidPackage("Drive mirror is over the server's 5,000-entry atomic limit; split this workspace before mirroring".into()));
    }
    let mut head = initial_head;
    if !deletes.is_empty() {
        let commit_url = format!("/api/drive/workspaces/{}/sync/commit", mount.workspace_id);
        let payload = serde_json::json!({"expected_revision":head,"require_exact_revision":true,"operations":deletes});
        let mut attempt = 0u8;
        let commit: CommitState = loop {
            let response = node
                .post_authenticated_json(
                    &session.node_url,
                    &commit_url,
                    &session.credential,
                    &payload,
                )
                .await?;
            let status = response.status();
            if status.is_success() {
                break response
                    .json()
                    .await
                    .map_err(|e| AppError::InvalidNodeResponse(e.to_string()))?;
            }
            let body = response.text().await.unwrap_or_default();
            if status.as_u16() == 409 && body.contains("blob missing") && attempt < 15 {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                continue;
            }
            if status.as_u16() == 409 {
                return Err(AppError::NodeUnavailable(
                    "Drive changed on the server; compare again before mirroring".into(),
                ));
            }
            return Err(AppError::NodeUnavailable(format!(
                "Drive mirror commit HTTP {status}: {body}"
            )));
        };
        head = commit.head_revision;
    }
    refresh_index(node, session, library, mount, root, state_path, head).await?;
    Ok(MirrorSummary {
        direction: MirrorDirection::PcToServer,
        copied_files: preview.files_to_copy,
        replaced_files: preview.files_to_replace,
        deleted_files: preview.files_to_delete,
        created_folders: preview.folders_to_create,
        replaced_folders: preview.folders_to_replace,
        deleted_folders: preview.folders_to_delete,
        head_revision: head,
    })
}

#[allow(clippy::too_many_arguments)]
async fn mirror_server_to_pc(
    node: &NodeClient,
    session: &DownloadSession,
    library: &Library,
    mount: &DriveMount,
    root: &Path,
    local: &[LocalEntry],
    local_map: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, RemoteEntry>,
    state_path: &str,
    initial_head: i64,
    preview: &MirrorPreview,
) -> AppResult<MirrorSummary> {
    // Stage every changed download before touching the current local copy.
    let stage = tempfile::Builder::new()
        .prefix(".netsanctum-drive-stage-")
        .suffix(".tmp")
        .tempdir_in(root)
        .map_err(|e| AppError::Storage(e.to_string()))?;
    let mut staged_files = BTreeMap::<String, PathBuf>::new();
    for (rel, r) in remote {
        if r.kind != DriveKind::File {
            continue;
        }
        if local_map
            .get(rel)
            .map(|l| same_entry(l, r))
            .unwrap_or(false)
        {
            continue;
        }
        let hash = r.blob_sha256.as_deref().ok_or_else(|| {
            AppError::InvalidNodeResponse(format!("remote file {rel} has no blob hash"))
        })?;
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
        let staged = safe_target(stage.path(), rel).map_err(AppError::Storage)?;
        if let Some(parent) = staged.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::Storage(e.to_string()))?;
        }
        let mut file = tokio::fs::File::create(&staged)
            .await
            .map_err(|e| AppError::Storage(e.to_string()))?;
        let mut stream = response.bytes_stream();
        let mut digest = Sha256::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| AppError::Download(e.to_string()))?;
            digest.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|e| AppError::Storage(e.to_string()))?;
        }
        file.sync_all()
            .await
            .map_err(|e| AppError::Storage(e.to_string()))?;
        drop(file);
        let actual = format!("{:x}", digest.finalize());
        if actual != hash {
            return Err(AppError::InvalidNodeResponse(format!(
                "download hash mismatch for {rel}"
            )));
        }
        staged_files.insert(rel.clone(), staged);
    }
    let check = node
        .get_authenticated(&session.node_url, state_path, &session.credential)
        .await?;
    if !check.status().is_success() {
        return Err(AppError::NodeUnavailable(format!(
            "Drive state recheck HTTP {}",
            check.status()
        )));
    }
    let current: RemoteState = check
        .json()
        .await
        .map_err(|e| AppError::InvalidNodeResponse(e.to_string()))?;
    if current.head_revision != initial_head {
        return Err(AppError::NodeUnavailable(
            "Drive changed on the server while downloads were staged; compare again".into(),
        ));
    }
    let local_check = scan_local_dir(root, &[]).map_err(AppError::Storage)?;
    if crate::drive_sync::local_snapshot_id(&local_check)
        != crate::drive_sync::local_snapshot_id(local)
    {
        return Err(AppError::NodeUnavailable(
            "Files on the PC changed while downloads were staged; compare again".into(),
        ));
    }

    let mut remove_paths = Vec::new();
    for l in local {
        if remote
            .get(&l.relative_path)
            .map(|r| r.kind != l.kind)
            .unwrap_or(true)
        {
            remove_paths.push(l.relative_path.clone());
        }
    }
    let remove_paths = path_roots(remove_paths);
    let mut deleted_files = 0usize;
    let mut deleted_folders = 0usize;
    for rel in &remove_paths {
        let target = safe_target(root, rel).map_err(AppError::Storage)?;
        if !target.exists() {
            continue;
        }
        if target.is_dir() {
            std::fs::remove_dir_all(&target)
                .map_err(|e| AppError::Storage(format!("remove {}: {e}", target.display())))?;
            deleted_folders += 1;
        } else {
            std::fs::remove_file(&target)
                .map_err(|e| AppError::Storage(format!("remove {}: {e}", target.display())))?;
            deleted_files += 1;
        }
    }
    let mut folders: Vec<_> = remote
        .iter()
        .filter(|(_, r)| r.kind == DriveKind::Folder)
        .map(|(p, _)| p.clone())
        .collect();
    folders.sort_by_key(|p| (p.matches('/').count(), p.clone()));
    for rel in folders {
        let target = safe_target(root, &rel).map_err(AppError::Storage)?;
        std::fs::create_dir_all(&target).map_err(|e| AppError::Storage(e.to_string()))?;
    }
    let mut replaced_files = 0usize;
    let mut copied_files = 0usize;
    for (rel, staged) in staged_files {
        let existed = local_map.contains_key(&rel);
        let target = safe_target(root, &rel).map_err(AppError::Storage)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::Storage(e.to_string()))?;
            let real = parent
                .canonicalize()
                .map_err(|e| AppError::Storage(e.to_string()))?;
            if !real.starts_with(root) {
                return Err(AppError::Storage("Drive target escaped mount".into()));
            }
        }
        let mut reader =
            std::fs::File::open(staged).map_err(|e| AppError::Storage(e.to_string()))?;
        crate::atomic_file::write_user_stream(&target, &mut reader)?;
        if existed {
            replaced_files += 1
        } else {
            copied_files += 1
        }
    }
    drop(stage);
    let refreshed = node
        .get_authenticated(&session.node_url, state_path, &session.credential)
        .await?;
    if !refreshed.status().is_success() {
        return Err(AppError::NodeUnavailable(format!(
            "Drive state refresh HTTP {}",
            refreshed.status()
        )));
    }
    let fresh: RemoteState = refreshed
        .json()
        .await
        .map_err(|e| AppError::InvalidNodeResponse(e.to_string()))?;
    if fresh.head_revision != initial_head {
        return Err(AppError::NodeUnavailable(
            "Drive changed on the server during the mirror; compare again before syncing".into(),
        ));
    }
    let local_after = scan_local_dir(root, &[]).map_err(AppError::Storage)?;
    library.update_drive_index(
        &mount.node_origin,
        mount.workspace_id,
        fresh.head_revision,
        &fresh.nodes,
        &local_after,
    )?;
    Ok(MirrorSummary {
        direction: MirrorDirection::ServerToPc,
        copied_files,
        replaced_files: replaced_files.max(preview.files_to_replace),
        deleted_files: preview.files_to_delete.max(deleted_files),
        created_folders: preview.folders_to_create,
        replaced_folders: preview.folders_to_replace,
        deleted_folders: preview.folders_to_delete.max(deleted_folders),
        head_revision: fresh.head_revision,
    })
}

async fn refresh_index(
    node: &NodeClient,
    session: &DownloadSession,
    library: &Library,
    mount: &DriveMount,
    root: &Path,
    state_path: &str,
    expected_head: i64,
) -> AppResult<()> {
    let mut attempt = 0u8;
    let fresh: RemoteState = loop {
        let response = node
            .get_authenticated(&session.node_url, state_path, &session.credential)
            .await?;
        if !response.status().is_success() {
            return Err(AppError::NodeUnavailable(format!(
                "Drive state refresh HTTP {}",
                response.status()
            )));
        }
        let state: RemoteState = response
            .json()
            .await
            .map_err(|e| AppError::InvalidNodeResponse(e.to_string()))?;
        if state.head_revision < expected_head && attempt < 20 {
            attempt += 1;
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            continue;
        }
        break state;
    };
    if fresh.head_revision != expected_head {
        return Err(AppError::NodeUnavailable(
            "Drive changed on the server during the mirror; compare again before syncing".into(),
        ));
    }
    let local = scan_local_dir(root, &[]).map_err(AppError::Storage)?;
    library.update_drive_index(
        &mount.node_origin,
        mount.workspace_id,
        fresh.head_revision,
        &fresh.nodes,
        &local,
    )?;
    Ok(())
}
