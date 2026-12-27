use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use url::Url;
use zeroize::Zeroizing;

use crate::error::{AppError, AppResult};
use crate::modules::installed::View;
use crate::node::{NodeClient, SessionCredential};
use crate::nsp_store::{self, NspMetadata, PackageInsert, PackageRecord};
use crate::nsp2::spec::{FOOTER_SIZE, HEADER_SIZE};
use crate::nsp2::{NspInspect, NspReader, NspWriter};
use crate::state::AppState;

const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024 * 1024;

/// One resource may ask for its missing bytes again after the connection
/// dies: the `.part` file keeps everything received so far, so only the tail
/// is requested. Four attempts represent the initial attempt plus up to three
/// retries.
const MAX_DOWNLOAD_ATTEMPTS: u32 = 4;

/// Manifest schema 2: a single packed NSP2 container. The old v1 package
/// metadata remains optional so nodes may omit what the container carries.
#[derive(Clone, Debug, Deserialize)]
struct PackageManifest {
    schema_version: u8,
    nsp: NspManifest,
    /// Schema 2 nests identity and presentation here.
    #[serde(default)]
    package: Option<PackageBlock>,
    /// Schema 1 flattened the same fields onto the top level.
    #[serde(default)]
    package_id: Option<String>,
    #[serde(default)]
    package_title: Option<String>,
    #[serde(default)]
    module: Option<ModuleManifest>,
    #[serde(default)]
    root_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct PackageBlock {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    revision: Option<u64>,
    #[serde(default)]
    root_url: Option<String>,
    #[serde(default)]
    module: Option<ModuleManifest>,
}

#[derive(Clone, Debug, Deserialize)]
struct NspManifest {
    url: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    sealed: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct ModuleManifest {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    root_url: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct DownloadEvent {
    package_id: Option<String>,
    status: &'static str,
    progress: f64,
    message: String,
}

/// One row of the NSP library, flattened so the UI can render the registry
/// fields directly, plus whether a gateway session currently holds the
/// container's DEK/index.
#[derive(Debug, Serialize)]
pub struct NspPackageInfo {
    #[serde(flatten)]
    pub record: PackageRecord,
    pub is_unlocked: bool,
}

impl NspPackageInfo {
    fn new(record: PackageRecord, is_unlocked: bool) -> Self {
        Self {
            record,
            is_unlocked,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportNspStatus {
    Imported,
    AlreadyPresent,
}

#[derive(Debug, Serialize)]
pub struct ImportNspResult {
    pub status: ImportNspStatus,
    pub package: NspPackageInfo,
}

struct ResolvedIdentity {
    package_id: String,
    package_title: Option<String>,
    module_id: String,
    module_title: Option<String>,
    root_url: Option<String>,
    package_revision: Option<i64>,
    runtime_sha256: Option<String>,
}

pub fn enqueue(
    app: &AppHandle,
    manifest_url: String,
    passphrase: Option<String>,
) -> AppResult<bool> {
    let state = app.state::<AppState>();
    let Some(operation_sequence) = state.reserve_download(&manifest_url)? else {
        return Ok(false);
    };
    emit(
        app,
        DownloadEvent {
            package_id: None,
            status: "downloading",
            progress: 0.0,
            message: "Preparing package download...".into(),
        },
    );
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let initial = passphrase.map(Zeroizing::new);
        let outcome = run_with_prompt(&app, &manifest_url, operation_sequence, initial).await;
        app.state::<AppState>().release_download(&manifest_url);
        match outcome {
            Ok(Some(container_id)) => {
                emit(
                    &app,
                    DownloadEvent {
                        package_id: Some(container_id),
                        status: "ready",
                        progress: 1.0,
                        message: "Package saved on this device.".into(),
                    },
                );
                let _ = app.emit_to("main", "library-updated", ());
            }
            Ok(None) => emit(
                &app,
                DownloadEvent {
                    package_id: None,
                    status: "cancelled",
                    progress: 0.0,
                    message: "Сохранение отменено.".into(),
                },
            ),
            Err(AppError::OperationSuperseded) => {}
            Err(error) => emit(
                &app,
                DownloadEvent {
                    package_id: None,
                    status: "failed",
                    progress: 0.0,
                    message: error.to_string(),
                },
            ),
        }
    });
    Ok(true)
}

/// How many wrong passphrases one save tolerates before giving up.
const MAX_WRONG_PASSPHRASES: usize = 5;

/// Run the download, asking for the passphrase in its own window whenever the
/// node needs one. The dialog opens over whatever is on screen — which, when the
/// save was pressed inside a node page, is that page, not the hidden shell.
/// `Ok(None)` means the user cancelled the dialog.
async fn run_with_prompt(
    app: &AppHandle,
    manifest_url: &str,
    operation_sequence: u64,
    initial: Option<Zeroizing<String>>,
) -> AppResult<Option<String>> {
    crate::passphrase_prompt::with_passphrase(
        initial,
        MAX_WRONG_PASSPHRASES,
        |reason| {
            let app = app.clone();
            let spec = crate::passphrase_prompt::PromptSpec::unlock(
                "Пароль для сохранения",
                "Это пространство зашифровано. Введите его парольную фразу: ею же будет \
                 защищён файл на этом устройстве.",
            )
            .with_error(reason);
            async move {
                app.state::<crate::passphrase_prompt::PassphrasePrompter>()
                    .ask(&app, spec)
                    .await
            }
        },
        |passphrase| run(app, manifest_url, operation_sequence, passphrase),
    )
    .await
}

struct FetchedManifest {
    manifest: PackageManifest,
    unlock_token: Option<Zeroizing<String>>,
}

/// Fetch the manifest, unlocking once when the node answers `423 Locked`.
///
/// A sealed Vault manifest is metadata about a locked collection, so the node
/// refuses it until the passphrase proves itself. The same passphrase then goes
/// into the container `POST`, which is why one prompt covers both steps.
async fn fetch_manifest(
    client: &NodeClient,
    node_url: &Url,
    credential: &SessionCredential,
    manifest_url: &str,
    passphrase: Option<&str>,
) -> AppResult<FetchedManifest> {
    let mut unlock_token: Option<Zeroizing<String>> = None;
    for _ in 0..3 {
        let response = client
            .get_authenticated_with_unlock(
                node_url,
                manifest_url,
                credential,
                unlock_token.as_ref().map(|token| token.as_str()),
            )
            .await?;
        if response.status() == StatusCode::LOCKED {
            if unlock_token.is_some() {
                return Err(AppError::PassphraseRequired);
            }
            let passphrase = passphrase.ok_or(AppError::PassphraseRequired)?;
            let collection_id = collection_id_from_manifest_url(manifest_url).ok_or_else(|| {
                AppError::InvalidNodeResponse("sealed manifest URL is missing collection_id".into())
            })?;
            unlock_token = Some(
                unlock_vault_collection(client, node_url, credential, collection_id, passphrase)
                    .await?,
            );
            continue;
        }
        if response.status() == StatusCode::UNAUTHORIZED
            || response.status() == StatusCode::FORBIDDEN
        {
            return Err(AppError::SessionMissing);
        }
        if !response.status().is_success() {
            return Err(AppError::Download(format!(
                "manifest returned HTTP {}",
                response.status()
            )));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_MANIFEST_BYTES)
        {
            return Err(AppError::InvalidPackage("manifest is too large".into()));
        }
        let manifest_bytes = read_limited(response, MAX_MANIFEST_BYTES).await?;
        let manifest: PackageManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|error| AppError::InvalidPackage(error.to_string()))?;
        validate_manifest(&manifest)?;
        return Ok(FetchedManifest {
            manifest,
            unlock_token,
        });
    }
    Err(AppError::Download(
        "manifest kept answering HTTP 423".into(),
    ))
}

async fn unlock_vault_collection(
    client: &NodeClient,
    node_url: &Url,
    credential: &SessionCredential,
    collection_id: i64,
    passphrase: &str,
) -> AppResult<Zeroizing<String>> {
    let path = format!("/api/vault/collections/{collection_id}/unlock");
    let response = client
        .post_authenticated_json(
            node_url,
            &path,
            credential,
            &serde_json::json!({ "passphrase": passphrase }),
        )
        .await?;
    match response.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(AppError::WrongPassphrase);
        }
        StatusCode::TOO_MANY_REQUESTS => {
            return Err(AppError::Download(
                "слишком много попыток — подождите перед следующей".into(),
            ));
        }
        status if status.is_success() => {}
        status => {
            return Err(AppError::Download(format!("unlock returned HTTP {status}")));
        }
    }
    #[derive(Deserialize)]
    struct UnlockResponse {
        unlock_token: String,
    }
    let bytes = read_limited(response, 64 * 1024).await?;
    let parsed: UnlockResponse = serde_json::from_slice(&bytes)
        .map_err(|error| AppError::InvalidNodeResponse(error.to_string()))?;
    if parsed.unlock_token.is_empty() {
        return Err(AppError::InvalidNodeResponse(
            "unlock token is empty".into(),
        ));
    }
    Ok(Zeroizing::new(parsed.unlock_token))
}

fn collection_id_from_manifest_url(manifest_url: &str) -> Option<i64> {
    let base = Url::parse("https://node.invalid").ok()?;
    let url = base.join(manifest_url).ok()?;
    url.query_pairs().find_map(|(key, value)| {
        (key == "collection_id")
            .then(|| value.parse::<i64>().ok())
            .flatten()
    })
}

async fn run(
    app: &AppHandle,
    manifest_url: &str,
    operation_sequence: u64,
    passphrase: Option<Zeroizing<String>>,
) -> AppResult<String> {
    validate_relative_url(manifest_url)?;
    let state = app.state::<AppState>();
    let session = state.download_session()?;
    // A missing or wrong passphrase comes back as an error: the caller asks for
    // it and runs this again, and the download stays reserved meanwhile, so a
    // second click cannot start a twin.
    let fetched = fetch_manifest(
        state.node_client(),
        &session.node_url,
        &session.credential,
        manifest_url,
        passphrase.as_ref().map(|value| value.as_str()),
    )
    .await?;
    let manifest = fetched.manifest;
    let unlock_token = fetched.unlock_token;
    if manifest.nsp.sealed && passphrase.is_none() {
        return Err(AppError::PassphraseRequired);
    }

    let node_origin = session.node_url.as_str().trim_end_matches('/').to_owned();
    let downloads_directory = session.data_dir.join("downloads");
    tokio::fs::create_dir_all(&downloads_directory)
        .await
        .map_err(|error| storage_error("create download directory", &downloads_directory, error))?;
    let part_path = downloads_directory.join(format!("{operation_sequence}.nsp.part"));

    let spec = manifest.nsp.clone();
    let mut last_percent = 0_u32;
    let progress_app = app.clone();
    let progress_package = manifest
        .package
        .as_ref()
        .map(|package| package.id.clone())
        .or_else(|| manifest.package_id.clone());
    stage_nsp(
        state.node_client(),
        &session.node_url,
        &session.credential,
        &spec,
        &part_path,
        passphrase.as_ref().map(|value| value.as_str()),
        unlock_token.as_ref().map(|token| token.as_str()),
        |downloaded, total| {
            let Some(total) = total else {
                return;
            };
            if total == 0 {
                return;
            }
            let percent = ((downloaded as f64 / total as f64) * 100.0) as u32;
            if percent > last_percent {
                last_percent = percent;
                emit(
                    &progress_app,
                    DownloadEvent {
                        package_id: progress_package.clone(),
                        status: "downloading",
                        progress: (percent as f64 / 100.0).min(1.0),
                        message: format!("Downloading {}", spec.url),
                    },
                );
            }
        },
    )
    .await?;

    let inspect = finalize_nsp(&part_path, spec.clone(), passphrase.clone()).await?;
    let metadata = if inspect.sealed {
        NspMetadata::default()
    } else {
        nsp_store::read_package_metadata(&part_path)
    };
    let resolved = resolve_identity(Some(&manifest), &metadata, &inspect)?;

    if !state.register_package_refresh(&node_origin, &resolved.package_id, operation_sequence)? {
        remove_staging(&part_path).await;
        return Err(AppError::OperationSuperseded);
    }
    if let Err(error) = ensure_current_operation(
        &state,
        &node_origin,
        &resolved.package_id,
        operation_sequence,
    ) {
        remove_staging(&part_path).await;
        return Err(error);
    }

    let data_dir = session.data_dir.clone();
    let part_for_publish = part_path.clone();
    let origin_for_publish = node_origin.clone();
    let resolved_for_publish = &resolved;
    let inspect_for_publish = &inspect;
    let publish_result = state.publish_package_if_current(
        &node_origin,
        &resolved.package_id,
        operation_sequence,
        || {
            register_downloaded(
                &data_dir,
                &origin_for_publish,
                &part_for_publish,
                inspect_for_publish,
                resolved_for_publish,
            )
        },
    );

    match publish_result {
        Ok(Some((record, old_paths))) => {
            for old_path in old_paths {
                if old_path != PathBuf::from(&record.file_path) {
                    let _ = tokio::fs::remove_file(&old_path).await;
                    if let Some(parent) = old_path.parent() {
                        let _ = tokio::fs::remove_dir(parent).await;
                    }
                }
            }
            remove_staging(&part_path).await;
            Ok(record.container_id)
        }
        Ok(None) => {
            remove_staging(&part_path).await;
            Err(AppError::OperationSuperseded)
        }
        Err(error) => {
            remove_staging(&part_path).await;
            Err(error)
        }
    }
}

// ====== Download pipeline ======

/// Stream one NSP2 container into `<data_dir>/downloads/<operation>.nsp.part`,
/// resuming with HTTP Range after a broken connection and hashing every byte
/// as it arrives. Never buffers the container in RAM.
///
/// A dynamic or sealed build has no stable size/hash in the manifest, so the
/// server's strong `ETag` is persisted next to `.part` and replayed as
/// `If-Range`. If the answer is `200` instead of `206`, the build changed and
/// the `.part` is truncated before the new body is written from byte zero.
#[allow(clippy::too_many_arguments)]
async fn stage_nsp<F>(
    client: &NodeClient,
    node_url: &Url,
    credential: &SessionCredential,
    spec: &NspManifest,
    part_path: &Path,
    passphrase: Option<&str>,
    unlock_token: Option<&str>,
    mut progress: F,
) -> AppResult<()>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    if let Some(size) = spec.size
        && (size == 0 || size > MAX_PACKAGE_BYTES)
    {
        return Err(AppError::InvalidPackage(
            "NSP size is outside the supported range".into(),
        ));
    }
    if let Some(parent) = part_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| storage_error("create download directory", parent, error))?;
    }
    let etag_path = etag_path(part_path);

    let mut attempt = 1_u32;
    loop {
        let mut part_len = partial_length(part_path).await;
        if spec.size.is_some_and(|size| part_len > size) {
            remove_part(part_path).await;
            part_len = 0;
        }
        let ranged = part_len > 0 && spec.size.is_none_or(|size| part_len < size);
        let saved_etag = if ranged {
            read_etag(&etag_path).await
        } else {
            None
        };
        // A sealed container is built *with* the passphrase, so the first request
        // must be a POST body — never a URL. A resume carries only the ETag and
        // asks for the exact build already on disk; if the spool forgot it, the
        // next iteration starts a new POST.
        let sealed_post = spec.sealed && (!ranged || saved_etag.is_none());
        let response = if sealed_post {
            let passphrase = passphrase.ok_or(AppError::PassphraseRequired)?;
            client
                .post_passphrase_download(node_url, &spec.url, credential, passphrase, unlock_token)
                .await?
        } else if ranged {
            client
                .get_ranged_with_unlock(
                    node_url,
                    &spec.url,
                    credential,
                    part_len,
                    saved_etag.as_deref(),
                    unlock_token,
                )
                .await?
        } else {
            client
                .get_authenticated_with_unlock(node_url, &spec.url, credential, unlock_token)
                .await?
        };
        let response_etag = header_text(&response, "etag");
        let response_sha256 = header_text(&response, "x-nsp-sha256");
        let content_range = header_text(&response, "content-range");

        let mut resume_from = 0_u64;
        if ranged {
            match classify_range_response(response.status(), content_range.as_deref(), part_len) {
                RangeOutcome::Resume { offset } => resume_from = offset,
                RangeOutcome::Full => {
                    // `200 OK`: the server's cached build no longer matches the
                    // saved validator. Drop the prefix instead of splicing it.
                    remove_part(part_path).await;
                }
                RangeOutcome::Restart => {
                    remove_part(part_path).await;
                    if attempt >= MAX_DOWNLOAD_ATTEMPTS {
                        return Err(AppError::Download(format!(
                            "{} did not answer a resumable request",
                            spec.url
                        )));
                    }
                    attempt += 1;
                    continue;
                }
            }
        }

        if sealed_post && response.status() == StatusCode::UNPROCESSABLE_ENTITY {
            // The node refused to build this package (for instance it passed an
            // offline size ceiling) and says why in words meant for the person.
            return Err(AppError::Download(refusal_reason(response).await));
        }
        validate_nsp_status(&spec.url, response.status(), sealed_post)?;

        // Persist the validator before consuming the body: a stream that drops
        // mid-flight still needs the ETag of the bytes already on disk.
        match response_etag.as_deref() {
            Some(etag) if !etag.trim().is_empty() => write_etag(&etag_path, etag).await?,
            _ => {
                let _ = tokio::fs::remove_file(&etag_path).await;
            }
        }

        let content_length = response.content_length();
        let mut expected_total = spec.size;
        if expected_total.is_none() {
            expected_total = content_range
                .as_deref()
                .and_then(parse_content_range)
                .and_then(|(_, total)| total);
        }
        if expected_total.is_none() && response.status() == StatusCode::OK {
            expected_total = content_length;
        }
        if expected_total.is_some_and(|total| total > MAX_PACKAGE_BYTES) {
            remove_part(part_path).await;
            return Err(AppError::InvalidPackage(
                "NSP size is outside the supported range".into(),
            ));
        }
        if let (Some(total), Some(length)) = (expected_total, content_length)
            && resume_from.saturating_add(length) != total
        {
            remove_part(part_path).await;
            return Err(AppError::Download(format!(
                "size mismatch for {}",
                spec.url
            )));
        }

        match stream_part(
            response,
            part_path,
            resume_from,
            expected_total,
            &mut progress,
        )
        .await
        {
            Ok(digest) => {
                let expected_digest = spec
                    .sha256
                    .as_deref()
                    .or(response_sha256.as_deref())
                    .map(str::to_ascii_lowercase);
                if let Some(expected) = expected_digest
                    && digest != expected
                {
                    remove_part(part_path).await;
                    return Err(AppError::Download(format!(
                        "SHA-256 mismatch for {}",
                        spec.url
                    )));
                }
                return Ok(());
            }
            Err(DownloadStop::Fatal(error)) => {
                remove_part(part_path).await;
                return Err(error);
            }
            Err(DownloadStop::Interrupted(error)) => {
                if attempt >= MAX_DOWNLOAD_ATTEMPTS {
                    return Err(AppError::Download(format!(
                        "connection to {} was lost {MAX_DOWNLOAD_ATTEMPTS} times in a row: {error}",
                        spec.url
                    )));
                }
                attempt += 1;
            }
        }
    }
}

enum RangeOutcome {
    /// The node ignored the range and is sending the whole body.
    Full,
    /// The node continues the partial body at `offset`.
    Resume { offset: u64 },
    /// The answer cannot continue this file; ask again from scratch.
    Restart,
}

/// `Content-Range: bytes <start>-<end>/<total>`, with `*` allowed when the
/// total is unknown. Anything else does not describe a continuation.
fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let start = range.split('-').next()?.trim().parse::<u64>().ok()?;
    let total = match total.trim() {
        "*" => None,
        total => Some(total.parse::<u64>().ok()?),
    };
    Some((start, total))
}

fn classify_range_response(
    status: StatusCode,
    content_range: Option<&str>,
    part_len: u64,
) -> RangeOutcome {
    match status {
        StatusCode::PARTIAL_CONTENT => match content_range.and_then(parse_content_range) {
            Some((start, _)) if start == part_len => RangeOutcome::Resume { offset: part_len },
            _ => RangeOutcome::Restart,
        },
        StatusCode::RANGE_NOT_SATISFIABLE => RangeOutcome::Restart,
        _ => RangeOutcome::Full,
    }
}

async fn partial_length(path: &Path) -> u64 {
    match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.file_type().is_file() => metadata.len(),
        _ => 0,
    }
}

fn header_text(response: &reqwest::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// `<op_id>.nsp.part` → `<op_id>.nsp.part.etag`.
fn etag_path(part_path: &Path) -> PathBuf {
    let mut name = part_path.as_os_str().to_owned();
    name.push(".etag");
    PathBuf::from(name)
}

async fn read_etag(path: &Path) -> Option<String> {
    let value = tokio::fs::read_to_string(path).await.ok()?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

async fn write_etag(path: &Path, etag: &str) -> AppResult<()> {
    tokio::fs::write(path, etag.trim().as_bytes())
        .await
        .map_err(|error| storage_error("write download ETag", path, error))
}

async fn remove_part(part_path: &Path) {
    let _ = tokio::fs::remove_file(part_path).await;
    let _ = tokio::fs::remove_file(etag_path(part_path)).await;
}

/// Open the `.part` for writing. A continuation first re-reads the bytes
/// already on disk into the hasher: SHA-256 has no shortcut from an offset,
/// and the final hash must cover the whole body, prefix included.
async fn open_partial(path: &Path, resume_from: u64) -> AppResult<(tokio::fs::File, Sha256, u64)> {
    if resume_from == 0 {
        let file = tokio::fs::File::create(path)
            .await
            .map_err(|error| storage_error("create temporary resource", path, error))?;
        return Ok((file, Sha256::new(), 0));
    }
    let mut file = tokio::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .await
        .map_err(|error| storage_error("open temporary resource", path, error))?;
    let mut hasher = Sha256::new();
    let mut byte_size = 0_u64;
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .await
            .map_err(|error| storage_error("read partial resource", path, error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        byte_size += read as u64;
    }
    file.seek(std::io::SeekFrom::End(0))
        .await
        .map_err(|error| storage_error("seek temporary resource", path, error))?;
    Ok((file, hasher, byte_size))
}

enum DownloadStop {
    /// The connection died mid-body. The `.part` keeps the bytes received so
    /// far, and the caller may ask the node for the rest.
    Interrupted(String),
    /// Terminal failure.
    Fatal(AppError),
}

/// Stream one response body into the `.part`, hashing as it arrives. A
/// continuation is already half-hashed by `open_partial`, so the digest at the
/// end always spans the whole container, however many attempts it took.
async fn stream_part<F>(
    response: reqwest::Response,
    part_path: &Path,
    resume_from: u64,
    expected_size: Option<u64>,
    progress: &mut F,
) -> Result<String, DownloadStop>
where
    F: FnMut(u64, Option<u64>),
{
    let (mut file, mut hasher, mut byte_size) = match open_partial(part_path, resume_from).await {
        Ok(opened) => opened,
        Err(error) => return Err(DownloadStop::Fatal(error)),
    };
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(error) => {
                // Everything received so far is still this container's own
                // prefix; keep it, flush what the file may hold buffered, and
                // let the caller request the rest.
                let _ = file.flush().await;
                drop(file);
                return Err(DownloadStop::Interrupted(error.to_string()));
            }
        };
        byte_size = byte_size.checked_add(chunk.len() as u64).ok_or_else(|| {
            DownloadStop::Fatal(AppError::Storage("resource size overflow".into()))
        })?;
        if byte_size > MAX_PACKAGE_BYTES {
            drop(file);
            let _ = tokio::fs::remove_file(part_path).await;
            return Err(DownloadStop::Fatal(AppError::Download(
                "package is larger than the supported maximum".into(),
            )));
        }
        if expected_size.is_some_and(|expected| byte_size > expected) {
            drop(file);
            let _ = tokio::fs::remove_file(part_path).await;
            return Err(DownloadStop::Fatal(AppError::Download(
                "received more bytes than the manifest declared".into(),
            )));
        }
        hasher.update(&chunk);
        if let Err(error) = file.write_all(&chunk).await {
            drop(file);
            let _ = tokio::fs::remove_file(part_path).await;
            return Err(DownloadStop::Fatal(storage_error(
                "write temporary resource",
                part_path,
                error,
            )));
        }
        progress(byte_size, expected_size);
    }
    if let Err(error) = file.flush().await {
        return Err(DownloadStop::Fatal(storage_error(
            "flush temporary resource",
            part_path,
            error,
        )));
    }
    if let Err(error) = file.sync_all().await {
        return Err(DownloadStop::Fatal(storage_error(
            "sync temporary resource",
            part_path,
            error,
        )));
    }
    drop(file);
    if expected_size.is_some_and(|expected| byte_size != expected) {
        let _ = tokio::fs::remove_file(part_path).await;
        return Err(DownloadStop::Fatal(AppError::Download(
            "size mismatch after download".into(),
        )));
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// The node's own explanation of a `422`: the FastAPI `detail` string, bounded
/// and stripped of control characters. Falls back to a plain statement when the
/// body is not that shape, so an odd server cannot put arbitrary text in the UI.
async fn refusal_reason(response: reqwest::Response) -> String {
    const FALLBACK: &str = "узел отказался собирать пакет (HTTP 422)";
    let Ok(bytes) = read_limited(response, 8 * 1024).await else {
        return FALLBACK.into();
    };
    let detail = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|value| value.get("detail")?.as_str().map(str::to_owned));
    match detail {
        Some(text) if !text.trim().is_empty() => text
            .chars()
            .filter(|ch| !ch.is_control())
            .take(600)
            .collect(),
        _ => FALLBACK.into(),
    }
}

fn validate_nsp_status(resource_url: &str, status: StatusCode, sealed_post: bool) -> AppResult<()> {
    // On the initial sealed POST the session is already proven by the manifest,
    // so a 401/403 is the passphrase failing, not the session.
    if sealed_post && (status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN) {
        return Err(AppError::WrongPassphrase);
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err(AppError::SessionMissing);
    }
    if status == StatusCode::LOCKED {
        return Err(AppError::PassphraseRequired);
    }
    if !status.is_success() {
        return Err(AppError::Download(format!(
            "{resource_url} returned HTTP {status}"
        )));
    }
    Ok(())
}

/// Validate the fully downloaded `.part` before it can be published. Opening
/// the reader checks the Header, Footer + CRC32, flags, Argon2id limits (for
/// sealed containers) and the unsealed index SHA-256.
async fn finalize_nsp(
    part_path: &Path,
    spec: NspManifest,
    passphrase: Option<Zeroizing<String>>,
) -> AppResult<NspInspect> {
    let path = part_path.to_owned();
    tokio::task::spawn_blocking(move || {
        let length = std::fs::metadata(&path)
            .map_err(|error| storage_error("inspect downloaded container", &path, error))?
            .len();
        match spec.size {
            Some(size) if length != size => {
                return Err(AppError::Download(format!(
                    "size mismatch for {}",
                    spec.url
                )));
            }
            // A dynamic build declares no size; still refuse anything too short
            // to carry a header and a footer before the reader tries to parse it.
            None if length <= (HEADER_SIZE + FOOTER_SIZE) as u64 => {
                return Err(AppError::Download(format!(
                    "container {} is too short",
                    spec.url
                )));
            }
            _ => {}
        }
        let reader = NspReader::open(&path).map_err(nsp_open_error)?;
        let inspect = reader.inspect();
        if inspect.sealed != spec.sealed {
            return Err(AppError::InvalidPackage(
                "manifest sealed flag does not match the container".into(),
            ));
        }
        if inspect.sealed {
            // Prove the file is usable offline with the passphrase the user
            // gave: a build that cannot be opened is not a saved package.
            let passphrase = passphrase.ok_or(AppError::PassphraseRequired)?;
            reader
                .unlock(Some(passphrase.as_str()))
                .map_err(nsp_unlock_error)?;
        }
        Ok(inspect)
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))?
}

/// Move a verified `.part` into the package tree, fsync it, publish it with an
/// atomic rename and upsert the registry row. Returns the stored row and any
/// old files that stopped being referenced (removed only after the commit).
fn register_downloaded(
    data_dir: &Path,
    node_origin: &str,
    part_path: &Path,
    inspect: &NspInspect,
    resolved: &ResolvedIdentity,
) -> AppResult<(PackageRecord, Vec<PathBuf>)> {
    let packages_dir = data_dir.join("packages");
    let destination = if inspect.sealed {
        nsp_store::sealed_file_path(&packages_dir, &inspect.container_id)
    } else {
        nsp_store::unsealed_file_path(
            &packages_dir,
            &resolved.module_id,
            &resolved.package_id,
            &inspect.container_id,
        )
    };
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| storage_error("create package directory", parent, error))?;
    }
    #[cfg(unix)]
    if inspect.sealed {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(part_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| storage_error("seal package permissions", part_path, error))?;
    }
    std::fs::File::open(part_path)
        .and_then(|file| file.sync_all())
        .map_err(|error| storage_error("sync downloaded container", part_path, error))?;
    std::fs::rename(part_path, &destination)
        .map_err(|error| storage_error("publish downloaded container", &destination, error))?;
    if let Some(parent) = destination.parent() {
        let _ = crate::atomic_file::sync_directory(parent);
    }

    let file_size = std::fs::metadata(&destination)
        .map_err(|error| storage_error("inspect published container", &destination, error))?
        .len();
    let file_mtime_ms = file_mtime_ms_for(&destination)?;
    let insert = PackageInsert {
        container_id: inspect.container_id.clone(),
        file_path: destination,
        is_sealed: inspect.sealed,
        file_size,
        file_mtime_ms,
        added_at: None,
        display_alias: None,
        node_origin: Some(node_origin.to_owned()),
        package_id: Some(resolved.package_id.clone()),
        package_revision: resolved.package_revision,
        package_title: resolved.package_title.clone(),
        module_id: Some(resolved.module_id.clone()),
        module_title: resolved.module_title.clone(),
        root_url: resolved.root_url.clone(),
        runtime_sha256: resolved.runtime_sha256.clone(),
        group_name: None,
    };
    nsp_store::upsert_package(data_dir, &insert)
}

fn resolve_identity(
    manifest: Option<&PackageManifest>,
    metadata: &NspMetadata,
    inspect: &NspInspect,
) -> AppResult<ResolvedIdentity> {
    let package_id = manifest
        .and_then(|manifest| {
            manifest
                .package
                .as_ref()
                .map(|package| package.id.clone())
                .or_else(|| manifest.package_id.clone())
        })
        .or_else(|| metadata.package_id.clone())
        .unwrap_or_else(|| {
            format!(
                "nsp_{}",
                inspect.container_id.chars().take(16).collect::<String>()
            )
        });
    validate_package_id(&package_id)?;
    let module_id = manifest
        .and_then(|manifest| {
            manifest
                .package
                .as_ref()
                .and_then(|package| package.module.as_ref())
                .or(manifest.module.as_ref())
                .map(|module| module.id.clone())
        })
        .or_else(|| metadata.module_id.clone())
        .unwrap_or_else(|| {
            if inspect.sealed {
                "sealed".into()
            } else {
                "package".into()
            }
        });
    validate_id(&module_id, "module.id")?;
    let package_title = manifest
        .and_then(|manifest| {
            manifest
                .package
                .as_ref()
                .and_then(|package| package.title.clone())
                .or_else(|| manifest.package_title.clone())
        })
        .or_else(|| metadata.package_title.clone());
    let module_title = manifest
        .and_then(|manifest| {
            manifest
                .package
                .as_ref()
                .and_then(|package| package.module.as_ref())
                .or(manifest.module.as_ref())
                .and_then(|module| module.title.clone())
        })
        .or_else(|| metadata.module_title.clone());
    let root_url = manifest
        .and_then(|manifest| {
            manifest
                .package
                .as_ref()
                .and_then(|package| package.root_url.clone())
                .or_else(|| manifest.root_url.clone())
        })
        .or_else(|| metadata.root_url.clone())
        .filter(|root| root.starts_with('/') && !root.starts_with("//") && !root.contains('#'));
    Ok(ResolvedIdentity {
        package_id,
        package_title,
        module_id,
        module_title,
        root_url,
        package_revision: metadata.package_revision,
        runtime_sha256: metadata.runtime_sha256.clone(),
    })
}

async fn remove_staging(part_path: &Path) {
    remove_part(part_path).await;
    if let Some(parent) = part_path.parent() {
        let _ = tokio::fs::remove_dir(parent).await;
    }
}

fn ensure_current_operation(
    state: &AppState,
    node_origin: &str,
    package_id: &str,
    operation_sequence: u64,
) -> AppResult<()> {
    if state.package_operation_is_current(node_origin, package_id, operation_sequence)? {
        Ok(())
    } else {
        Err(AppError::OperationSuperseded)
    }
}

// ====== Library operations ======

/// Import one `.nsp` from an arbitrary path. Validation happens before any
/// bytes are copied, then the file is published atomically into the managed
/// tree. Duplicate container ids are rejected rather than silently replaced.
pub(crate) fn import_nsp_file(data_dir: &Path, source: &Path) -> AppResult<PackageRecord> {
    let reader = NspReader::open(source).map_err(nsp_open_error)?;
    let inspect = reader.inspect();
    drop(reader);
    if nsp_store::find_package(data_dir, &inspect.container_id)?.is_some() {
        return Err(AppError::AlreadyExists(inspect.container_id));
    }
    if !inspect.sealed && crate::modules::installed::package::is_module(source) {
        return Err(AppError::ModuleInLibrary);
    }
    let packages_dir = data_dir.join("packages");
    std::fs::create_dir_all(&packages_dir)
        .map_err(|error| storage_error("create package directory", &packages_dir, error))?;
    let metadata = if inspect.sealed {
        NspMetadata::default()
    } else {
        nsp_store::read_package_metadata(source)
    };
    let resolved = resolve_identity(None, &metadata, &inspect)?;
    let destination = if inspect.sealed {
        nsp_store::sealed_file_path(&packages_dir, &inspect.container_id)
    } else {
        nsp_store::unsealed_file_path(
            &packages_dir,
            &resolved.module_id,
            &resolved.package_id,
            &inspect.container_id,
        )
    };
    nsp_store::copy_file_atomic(source, &destination, inspect.sealed)?;

    let file_size = std::fs::metadata(&destination)
        .map_err(|error| storage_error("inspect imported container", &destination, error))?
        .len();
    let file_mtime_ms = file_mtime_ms_for(&destination)?;
    let display_alias = if inspect.sealed {
        source
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_owned)
    } else {
        None
    };
    let insert = PackageInsert {
        container_id: inspect.container_id,
        file_path: destination,
        is_sealed: inspect.sealed,
        file_size,
        file_mtime_ms,
        added_at: None,
        display_alias,
        node_origin: metadata.node_origin,
        package_id: Some(resolved.package_id),
        package_revision: resolved.package_revision,
        package_title: resolved.package_title,
        module_id: Some(resolved.module_id),
        module_title: resolved.module_title,
        root_url: resolved.root_url,
        runtime_sha256: resolved.runtime_sha256,
        group_name: None,
    };
    let (record, old_paths) = nsp_store::upsert_package(data_dir, &insert)?;
    for old_path in old_paths {
        if old_path != PathBuf::from(&record.file_path) {
            let _ = std::fs::remove_file(old_path);
        }
    }
    Ok(record)
}

/// Export a registered container. Without a passphrase the file is copied
/// byte-for-byte; with one, an unsealed container is repacked into a freshly
/// sealed one. The repack streams decoded chunks straight into the sealed
/// writer, so no plaintext temporary file ever exists on disk.
pub(crate) fn export_nsp_file(
    data_dir: &Path,
    container_id: &str,
    destination: &Path,
    passphrase: Option<&str>,
) -> AppResult<()> {
    let record = nsp_store::find_package(data_dir, container_id)?
        .ok_or_else(|| AppError::InvalidPackage("package not found".into()))?;
    let source = PathBuf::from(&record.file_path);
    match passphrase {
        None => nsp_store::copy_file_atomic(&source, destination, record.is_sealed),
        Some(passphrase) => {
            if record.is_sealed {
                return Err(AppError::InvalidPackage("package is already sealed".into()));
            }
            export_sealed(&source, destination, passphrase)
        }
    }
}

fn export_sealed(source: &Path, destination: &Path, passphrase: &str) -> AppResult<()> {
    let mut unlocked = NspReader::open(source)
        .map_err(nsp_open_error)?
        .unlock(None)
        .map_err(nsp_unlock_error)?;
    let package = unlocked.index.package.0.clone();
    let entries = unlocked.index.entries.clone();
    let mut writer = NspWriter::with_options(
        destination,
        true,
        Some(passphrase),
        Some(true),
        65_536,
        3,
        1,
        None,
    )
    .map_err(nsp_open_error)?;
    let mut blob_ids = HashMap::new();
    for entry in &entries {
        let blob = unlocked
            .index
            .blob(entry.blob_id)
            .map_err(nsp_open_error)?
            .clone();
        let blob_id = match blob_ids.get(&entry.blob_id) {
            Some(blob_id) => *blob_id,
            None => {
                let blob_id = writer
                    .add_sealed_blob_from_unsealed(&mut unlocked, &blob)
                    .map_err(nsp_open_error)?;
                blob_ids.insert(entry.blob_id, blob_id);
                blob_id
            }
        };
        writer
            .add_entry_alias(
                &entry.url,
                blob_id,
                &entry.mime,
                &entry.entry_type,
                &entry.layer,
            )
            .map_err(nsp_open_error)?;
    }
    writer.finish(package).map_err(nsp_open_error)?;
    Ok(())
}

/// The title of the package that importing `source` would push out: another
/// container with the same node and package identity.
pub(crate) fn package_it_would_replace(
    data_dir: &Path,
    source: &Path,
) -> AppResult<Option<String>> {
    let inspect = NspReader::open(source).map_err(nsp_open_error)?.inspect();
    if inspect.sealed {
        return Ok(None);
    }
    let metadata = nsp_store::read_package_metadata(source);
    let (Some(origin), Some(package_id)) = (metadata.node_origin, metadata.package_id) else {
        return Ok(None);
    };
    Ok(nsp_store::list_packages(data_dir)?
        .into_iter()
        .find(|record| {
            !record.is_sealed
                && record.container_id != inspect.container_id
                && record.node_origin.as_deref() == Some(origin.as_str())
                && record.package_id.as_deref() == Some(package_id.as_str())
        })
        .map(|record| record.package_title.unwrap_or(package_id)))
}

/// Rekey a sealed container in place. The caller runs this on a blocking
/// worker, then drops any gateway session holding the old DEK.
pub(crate) fn rekey_nsp_file(
    data_dir: &Path,
    container_id: &str,
    old_passphrase: &str,
    new_passphrase: &str,
) -> AppResult<PackageRecord> {
    let record = nsp_store::find_package(data_dir, container_id)?
        .ok_or_else(|| AppError::InvalidPackage("package not found".into()))?;
    if !record.is_sealed {
        return Err(AppError::InvalidPackage("container is not sealed".into()));
    }
    let path = PathBuf::from(&record.file_path);
    crate::nsp2::rekey_nsp2(&path, old_passphrase, new_passphrase).map_err(nsp_unlock_error)?;
    let file_size = std::fs::metadata(&path)
        .map_err(|error| storage_error("inspect rekeyed container", &path, error))?
        .len();
    let file_mtime_ms = file_mtime_ms_for(&path)?;
    nsp_store::update_package_stats(data_dir, container_id, file_size, file_mtime_ms)
}

pub(crate) fn delete_nsp_package_file(data_dir: &Path, container_id: &str) -> AppResult<()> {
    nsp_store::delete_package(data_dir, container_id)
}

// ====== Tauri commands ======

#[tauri::command]
pub async fn list_nsp_packages(state: State<'_, AppState>) -> AppResult<Vec<NspPackageInfo>> {
    let records = nsp_store::list_packages(state.data_dir())?;
    let gateway = state.offline_gateway().await?;
    let mut packages = Vec::with_capacity(records.len());
    for record in records {
        let is_unlocked = gateway.is_unlocked(&record.container_id).await;
        packages.push(NspPackageInfo::new(record, is_unlocked));
    }
    Ok(packages)
}

async fn open_offline_access(
    app: &AppHandle,
    record: &nsp_store::PackageRecord,
    access: crate::offline_gateway::OfflineAccess,
) -> AppResult<()> {
    show_offline(
        app,
        record.module_id.as_deref().unwrap_or(""),
        record.module_title.as_deref().unwrap_or(""),
        crate::i18n::tr("Пакет", "Package"),
        View::Package,
        access,
    )
    .await
}

/// Show a page of the loopback gateway in the isolated view. `label` stands in
/// the desktop header. For an installed module the view refuses what a package
/// of the node may do, such as following a link out.
pub(crate) async fn show_offline(
    app: &AppHandle,
    module_id: &str,
    module_title: &str,
    label: &str,
    view: View,
    access: crate::offline_gateway::OfflineAccess,
) -> AppResult<()> {
    #[cfg(not(mobile))]
    {
        // The tab's title: the module's, or the package's section of the node.
        let title = match view {
            View::Package if !module_title.is_empty() => module_title,
            _ => label,
        };
        crate::offline_view::open_access(app, access, module_id, title, view).await
    }
    #[cfg(target_os = "android")]
    {
        let _ = label;
        // The package opens in the same native WebView as a live node, pointed
        // at the loopback gateway with its capability cookie. The "node" origin
        // is the gateway itself: there is no remote node behind a local file.
        crate::mobile_node::open_offline(
            app,
            &access.url,
            &access.origin,
            module_id,
            module_title,
            "",
            &access.token,
            view,
            &crate::theme::ThemeStore::new(app.state::<AppState>().data_dir()).load(),
        )
    }
    #[cfg(all(mobile, not(target_os = "android")))]
    {
        let _ = (app, module_id, module_title, label, view, access);
        Err(AppError::Internal(
            "Offline packages are not supported on this platform yet.".into(),
        ))
    }
}

#[tauri::command]
pub async fn open_nsp_offline(
    app: AppHandle,
    state: State<'_, AppState>,
    container_id: String,
) -> AppResult<()> {
    let record = nsp_store::find_package(state.data_dir(), &container_id)?
        .ok_or_else(|| AppError::InvalidPackage("package not found".into()))?;
    if record.is_sealed {
        return Err(AppError::InvalidPackage(
            "sealed container needs a passphrase".into(),
        ));
    }
    let access = state
        .offline_gateway()
        .await?
        .activate_unsealed(container_id)
        .await?;
    open_offline_access(&app, &record, access).await
}

#[tauri::command]
pub async fn open_sealed_nsp_offline(
    app: AppHandle,
    state: State<'_, AppState>,
    container_id: String,
    passphrase: String,
) -> AppResult<()> {
    let record = nsp_store::find_package(state.data_dir(), &container_id)?
        .ok_or_else(|| AppError::InvalidPackage("package not found".into()))?;
    if !record.is_sealed {
        return Err(AppError::InvalidPackage("container is not sealed".into()));
    }
    let passphrase = Zeroizing::new(passphrase);
    let access = state
        .offline_gateway()
        .await?
        .activate_sealed(container_id, passphrase.as_str())
        .await?;
    open_offline_access(&app, &record, access).await
}

/// Open a sealed package, asking for its passphrase in the dialog window and
/// asking again, with the reason, after a wrong one. The phrase goes from that
/// window straight to the gateway; it is never handed to the shell's JavaScript.
/// `false` means the user cancelled.
#[tauri::command]
pub async fn open_sealed_nsp_prompted(
    app: AppHandle,
    state: State<'_, AppState>,
    container_id: String,
    title: String,
) -> AppResult<bool> {
    let record = nsp_store::find_package(state.data_dir(), &container_id)?
        .ok_or_else(|| AppError::InvalidPackage("package not found".into()))?;
    if !record.is_sealed {
        return Err(AppError::InvalidPackage("container is not sealed".into()));
    }
    let gateway = state.offline_gateway().await?;
    let title = title
        .chars()
        .filter(|ch| !ch.is_control())
        .take(120)
        .collect::<String>();
    let opened = crate::passphrase_prompt::with_passphrase(
        None,
        MAX_WRONG_PASSPHRASES,
        |reason| {
            let app = app.clone();
            let spec = crate::passphrase_prompt::PromptSpec::unlock(
                "Открыть зашифрованный пакет",
                format!(
                    "«{title}». Введите парольную фразу, чтобы расшифровать его на этом устройстве."
                ),
            )
            .with_error(reason);
            async move {
                app.state::<crate::passphrase_prompt::PassphrasePrompter>()
                    .ask(&app, spec)
                    .await
            }
        },
        |passphrase| {
            let container_id = container_id.clone();
            async move {
                let passphrase = passphrase.ok_or(AppError::PassphraseRequired)?;
                gateway
                    .activate_sealed(container_id, passphrase.as_str())
                    .await
            }
        },
    )
    .await?;
    match opened {
        Some(access) => {
            open_offline_access(&app, &record, access).await?;
            Ok(true)
        }
        None => Ok(false),
    }
}

#[tauri::command]
pub async fn lock_nsp_session(
    app: AppHandle,
    state: State<'_, AppState>,
    container_id: String,
) -> AppResult<()> {
    // Its tab would only show that nothing is there any more.
    #[cfg(target_os = "android")]
    crate::mobile_node::close_tabs(&app, "package", "");
    #[cfg(not(target_os = "android"))]
    let _ = app;
    state
        .offline_gateway()
        .await?
        .lock_session(&container_id)
        .await;
    Ok(())
}

#[tauri::command]
pub async fn import_nsp(
    state: State<'_, AppState>,
    source_path: String,
) -> AppResult<ImportNspResult> {
    import_from_path(&state, PathBuf::from(source_path)).await
}

async fn import_from_path(state: &AppState, source: PathBuf) -> AppResult<ImportNspResult> {
    let data_dir = state.data_dir().to_owned();
    let outcome = tokio::task::spawn_blocking(move || import_nsp_file(&data_dir, &source))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?;
    match outcome {
        Ok(record) => Ok(ImportNspResult {
            status: ImportNspStatus::Imported,
            package: NspPackageInfo::new(record, false),
        }),
        Err(AppError::AlreadyExists(container_id)) => {
            let record = nsp_store::find_package(state.data_dir(), &container_id)?
                .ok_or_else(|| AppError::InvalidPackage("package not found".into()))?;
            Ok(ImportNspResult {
                status: ImportNspStatus::AlreadyPresent,
                package: NspPackageInfo::new(record, false),
            })
        }
        Err(error) => Err(error),
    }
}

#[tauri::command]
pub async fn export_nsp(
    state: State<'_, AppState>,
    container_id: String,
    destination_path: String,
    passphrase: Option<String>,
) -> AppResult<()> {
    let data_dir = state.data_dir().to_owned();
    let destination = PathBuf::from(destination_path);
    let passphrase = passphrase.map(Zeroizing::new);
    tokio::task::spawn_blocking(move || {
        export_nsp_file(
            &data_dir,
            &container_id,
            &destination,
            passphrase.as_ref().map(|phrase| phrase.as_str()),
        )
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))?
}

/// Export a package to `destination_path`. With `seal`, an unsealed package is
/// repacked under a new passphrase the user types (twice) in the dialog window;
/// a sealed one is always copied byte-for-byte and keeps its own passphrase.
/// `false` means the user cancelled the passphrase dialog.
#[tauri::command]
pub async fn export_nsp_package(
    app: AppHandle,
    state: State<'_, AppState>,
    container_id: String,
    destination_path: String,
    seal: bool,
) -> AppResult<bool> {
    export_package_to(
        &app,
        &state,
        container_id,
        PathBuf::from(destination_path),
        seal,
    )
    .await
}

async fn export_package_to(
    app: &AppHandle,
    state: &AppState,
    container_id: String,
    destination: PathBuf,
    seal: bool,
) -> AppResult<bool> {
    let record = nsp_store::find_package(state.data_dir(), &container_id)?
        .ok_or_else(|| AppError::InvalidPackage("package not found".into()))?;
    let passphrase = if seal && !record.is_sealed {
        let spec = crate::passphrase_prompt::PromptSpec::create(
            "Запечатать экспорт",
            "Придумайте парольную фразу для этой копии. Без неё файл не открыть, и восстановить её нельзя.",
        );
        let answer = app
            .state::<crate::passphrase_prompt::PassphrasePrompter>()
            .ask(app, spec)
            .await;
        match answer {
            Some(passphrase) => Some(passphrase),
            None => return Ok(false),
        }
    } else {
        None
    };
    let data_dir = state.data_dir().to_owned();
    tokio::task::spawn_blocking(move || {
        export_nsp_file(
            &data_dir,
            &container_id,
            &destination,
            passphrase.as_ref().map(|phrase| phrase.as_str()),
        )
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))??;
    Ok(true)
}

// ====== Device storage (Android) ======
//
// On Android the dialog plugin hands out content:// URIs, which are not paths
// Rust can open. These commands go through the native side instead: an
// incoming document is copied into the app cache before it is imported, and an
// export is written into app storage and then published to Download/NetSanctum.

/// Remove the private copy of an incoming document and its one-off directory.
#[cfg(target_os = "android")]
pub(crate) fn discard_device_copy(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::remove_dir(parent);
    }
}

/// Pick an `.nsp` with the system picker and import it. `None` means the
/// picker was dismissed.
#[tauri::command]
pub async fn import_nsp_from_device(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<Option<ImportNspResult>> {
    #[cfg(target_os = "android")]
    {
        let Some(copy) = crate::mobile_node::pick_nsp_file(&app).await? else {
            return Ok(None);
        };
        let outcome = import_from_path(&state, copy.clone()).await;
        discard_device_copy(&copy);
        outcome.map(Some)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, state);
        Err(AppError::Internal("device picker is Android-only".into()))
    }
}

/// Import the `.nsp` another app asked us to open, if there is one waiting.
#[tauri::command]
pub async fn take_incoming_nsp(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<Option<ImportNspResult>> {
    #[cfg(target_os = "android")]
    {
        let Some(copy) = crate::mobile_node::take_incoming_nsp(&app)? else {
            return Ok(None);
        };
        let outcome = import_from_path(&state, copy.clone()).await;
        discard_device_copy(&copy);
        outcome.map(Some)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, state);
        Ok(None)
    }
}

/// Export a package to the device's shared storage (Download/NetSanctum on
/// Android 10+). Returns where it went, or `None` when the user cancelled the
/// passphrase dialog or the save picker.
#[tauri::command]
pub async fn export_nsp_to_device(
    app: AppHandle,
    state: State<'_, AppState>,
    container_id: String,
    file_name: String,
    seal: bool,
) -> AppResult<Option<String>> {
    #[cfg(target_os = "android")]
    {
        let staging_root = state.data_dir().join(EXPORT_STAGING_DIR);
        std::fs::create_dir_all(&staging_root)
            .map_err(|error| storage_error("create export staging", &staging_root, error))?;
        // Dropped (and deleted) on every path out of this function.
        let staging = tempfile::Builder::new()
            .prefix("export-")
            .tempdir_in(&staging_root)
            .map_err(|error| storage_error("create export staging", &staging_root, error))?;
        let staged = staging.path().join("package.nsp");
        if !export_package_to(&app, &state, container_id, staged.clone(), seal).await? {
            return Ok(None);
        }
        crate::mobile_node::save_nsp_to_device(&app, &staged, &file_name).await
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, state, container_id, file_name, seal);
        Err(AppError::Internal("device export is Android-only".into()))
    }
}

/// Where Android exports are written before they are published; emptied at start.
pub(crate) const EXPORT_STAGING_DIR: &str = "export-staging";

#[tauri::command]
pub async fn rekey_nsp(
    state: State<'_, AppState>,
    container_id: String,
    old_passphrase: String,
    new_passphrase: String,
) -> AppResult<NspPackageInfo> {
    let data_dir = state.data_dir().to_owned();
    let id_for_task = container_id.clone();
    let old_passphrase = Zeroizing::new(old_passphrase);
    let new_passphrase = Zeroizing::new(new_passphrase);
    let record = tokio::task::spawn_blocking(move || {
        rekey_nsp_file(
            &data_dir,
            &id_for_task,
            old_passphrase.as_str(),
            new_passphrase.as_str(),
        )
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))??;
    // The gateway must never keep serving the DEK unlocked by the old phrase.
    state
        .offline_gateway()
        .await?
        .lock_session(&container_id)
        .await;
    Ok(NspPackageInfo::new(record, false))
}

#[tauri::command]
pub fn rename_sealed_alias(
    state: State<'_, AppState>,
    container_id: String,
    alias: String,
) -> AppResult<()> {
    nsp_store::rename_sealed_alias(state.data_dir(), &container_id, &alias)
}

#[tauri::command]
pub fn rename_nsp_package(
    state: State<'_, AppState>,
    container_id: String,
    alias: String,
) -> AppResult<()> {
    nsp_store::rename_package(state.data_dir(), &container_id, &alias)
}

#[tauri::command]
pub fn set_nsp_package_group(
    state: State<'_, AppState>,
    container_id: String,
    group: Option<String>,
) -> AppResult<()> {
    nsp_store::set_package_group(state.data_dir(), &container_id, group.as_deref())
}

#[tauri::command]
pub fn rename_nsp_group(state: State<'_, AppState>, from: String, to: String) -> AppResult<()> {
    nsp_store::rename_package_group(state.data_dir(), &from, &to)
}

#[tauri::command]
pub async fn delete_nsp_package(state: State<'_, AppState>, container_id: String) -> AppResult<()> {
    state
        .offline_gateway()
        .await?
        .lock_session(&container_id)
        .await;
    let data_dir = state.data_dir().to_owned();
    tokio::task::spawn_blocking(move || delete_nsp_package_file(&data_dir, &container_id))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?
}

#[tauri::command]
pub async fn rescan_nsp_library(state: State<'_, AppState>) -> AppResult<usize> {
    let data_dir = state.data_dir().to_owned();
    tokio::task::spawn_blocking(move || nsp_store::rescan_packages(&data_dir))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?
}

// ====== Validation + small helpers ======

fn validate_manifest(manifest: &PackageManifest) -> AppResult<()> {
    if manifest.schema_version != 2 {
        return Err(AppError::InvalidPackage(
            "unsupported schema_version".into(),
        ));
    }
    validate_relative_url(&manifest.nsp.url)?;
    if let Some(size) = manifest.nsp.size
        && (size == 0 || size > MAX_PACKAGE_BYTES)
    {
        return Err(AppError::InvalidPackage(
            "NSP size is outside the supported range".into(),
        ));
    }
    if let Some(sha256) = &manifest.nsp.sha256
        && (sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(AppError::InvalidPackage("invalid NSP SHA-256".into()));
    }
    if let Some(package) = &manifest.package {
        validate_package_id(&package.id)?;
        if let Some(module) = &package.module {
            validate_id(&module.id, "module.id")?;
            if let Some(root_url) = &module.root_url {
                validate_relative_url(root_url)?;
            }
        }
        if let Some(root_url) = &package.root_url {
            validate_relative_url(root_url)?;
        }
    }
    if let Some(package_id) = &manifest.package_id {
        validate_package_id(package_id)?;
    }
    if let Some(module) = &manifest.module {
        validate_id(&module.id, "module.id")?;
        if let Some(root_url) = &module.root_url {
            validate_relative_url(root_url)?;
        }
    }
    if let Some(root_url) = &manifest.root_url {
        validate_relative_url(root_url)?;
    }
    Ok(())
}

fn validate_id(value: &str, field: &str) -> AppResult<()> {
    if value.is_empty()
        || matches!(value, "." | "..")
        || value.len() > 160
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Err(AppError::InvalidPackage(format!("invalid {field}")));
    }
    Ok(())
}

pub(crate) fn validate_package_id(value: &str) -> AppResult<()> {
    let mut bytes = value.bytes();
    if value.len() > 128
        || !bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(AppError::InvalidPackage("invalid package_id".into()));
    }
    Ok(())
}

fn validate_relative_url(value: &str) -> AppResult<()> {
    if !value.starts_with('/')
        || value.starts_with("//")
        || value.contains('#')
        || value.len() > 4096
    {
        return Err(AppError::InvalidPackage("invalid relative URL".into()));
    }
    Ok(())
}

fn nsp_open_error(error: crate::nsp2::NspError) -> AppError {
    AppError::InvalidPackage(error.to_string())
}

fn nsp_unlock_error(error: crate::nsp2::NspError) -> AppError {
    match error {
        crate::nsp2::NspError::WrongPassphrase | crate::nsp2::NspError::AuthFailed => {
            AppError::WrongPassphrase
        }
        other => AppError::InvalidPackage(other.to_string()),
    }
}

async fn read_limited(response: reqwest::Response, limit: u64) -> AppResult<Vec<u8>> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| AppError::Download(error.to_string()))?;
        let next_length = (bytes.len() as u64)
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| AppError::InvalidPackage("response size overflow".into()))?;
        if next_length > limit {
            return Err(AppError::InvalidPackage("manifest is too large".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn file_mtime_ms_for(path: &Path) -> AppResult<u64> {
    let metadata =
        std::fs::metadata(path).map_err(|error| storage_error("inspect file", path, error))?;
    let modified = metadata
        .modified()
        .unwrap_or(SystemTime::now())
        .duration_since(UNIX_EPOCH)
        .map_err(|error| AppError::Storage(error.to_string()))?;
    Ok(modified.as_millis() as u64)
}

fn storage_error(operation: &str, path: &Path, error: std::io::Error) -> AppError {
    AppError::Storage(format!("{operation} at {}: {error}", path.display()))
}

fn emit(app: &AppHandle, event: DownloadEvent) {
    #[cfg(target_os = "android")]
    crate::mobile_node::notify_download(app, event.status, event.progress, &event.message);
    let _ = app.emit_to("main", "download-status", event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nsp2::NspError;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::{TcpListener, TcpStream};

    fn fixture_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/fixtures/nsp2")
            .join(name)
    }

    fn spec_for(body: &[u8], sealed: bool) -> NspManifest {
        NspManifest {
            url: "/package.nsp".into(),
            size: Some(body.len() as u64),
            sha256: Some(format!("{:x}", Sha256::digest(body))),
            sealed,
        }
    }

    fn credential() -> SessionCredential {
        SessionCredential::Bearer(Zeroizing::new("test-token".into()))
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum MockMode {
        Full,
        InterruptFirst,
        /// Right passphrase, but the node refuses to build: `422` with a reason.
        Refuse,
    }

    struct MockServer {
        base: Url,
        requests: Arc<AtomicUsize>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn start_mock(body: Vec<u8>, mode: MockMode) -> MockServer {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = requests.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let body = body.clone();
                let counter = counter.clone();
                tokio::spawn(async move {
                    let request = match read_request(&mut socket).await {
                        Some(request) => request,
                        None => return,
                    };
                    let count = counter.fetch_add(1, Ordering::SeqCst);
                    let range_start = request.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if !name.eq_ignore_ascii_case("range") {
                            return None;
                        }
                        value
                            .trim()
                            .strip_prefix("bytes=")?
                            .split('-')
                            .next()?
                            .parse::<u64>()
                            .ok()
                    });
                    respond(&mut socket, &body, range_start, mode, count).await;
                });
            }
        });
        MockServer {
            base: Url::parse(&format!("http://{address}/")).unwrap(),
            requests,
            task,
        }
    }

    async fn read_request(socket: &mut TcpStream) -> Option<String> {
        let mut buffer = [0_u8; 8192];
        let mut filled = 0_usize;
        loop {
            let read = socket.read(&mut buffer[filled..]).await.ok()?;
            if read == 0 {
                return None;
            }
            filled += read;
            if buffer[..filled]
                .windows(4)
                .any(|window| window == b"\r\n\r\n")
            {
                return Some(String::from_utf8_lossy(&buffer[..filled]).into_owned());
            }
            if filled == buffer.len() {
                return None;
            }
        }
    }

    /// Read a request including its body. The sealed container arrives as a
    /// `POST` with a JSON passphrase, so the mock has to see the body too.
    async fn read_request_with_body(socket: &mut TcpStream) -> Option<String> {
        let mut data = Vec::new();
        let mut buffer = [0_u8; 8192];
        let header_end = loop {
            let read = socket.read(&mut buffer).await.ok()?;
            if read == 0 {
                return None;
            }
            data.extend_from_slice(&buffer[..read]);
            if let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
            if data.len() > 64 * 1024 {
                return None;
            }
        };
        let headers = String::from_utf8_lossy(&data[..header_end]).into_owned();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while data.len() < header_end + content_length {
            let read = socket.read(&mut buffer).await.ok()?;
            if read == 0 {
                break;
            }
            data.extend_from_slice(&buffer[..read]);
        }
        Some(String::from_utf8_lossy(&data).into_owned())
    }

    struct SealedServer {
        base: Url,
        log: Arc<std::sync::Mutex<Vec<String>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for SealedServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn respond_status(socket: &mut TcpStream, status: &str) {
        let header = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = socket.write_all(header.as_bytes()).await;
        let _ = socket.shutdown().await;
    }

    /// A node whose sealed container is a `POST` with the user's passphrase.
    /// A wrong or missing passphrase answers `401`; a resume is a `GET` with
    /// `Range` and the matching `If-Range`, anything else answers `409`.
    async fn start_sealed_mock(
        body: Vec<u8>,
        passphrase: &'static str,
        mode: MockMode,
    ) -> SealedServer {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let request_log = log.clone();
        let counter = Arc::new(AtomicUsize::new(0));
        let sha256 = format!("{:x}", Sha256::digest(&body));
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let body = body.clone();
                let sha256 = sha256.clone();
                let request_log = request_log.clone();
                let counter = counter.clone();
                tokio::spawn(async move {
                    let request = match read_request_with_body(&mut socket).await {
                        Some(request) => request,
                        None => return,
                    };
                    request_log.lock().unwrap().push(request.clone());
                    let is_post = request.starts_with("POST ");
                    if is_post {
                        if !request.contains(&format!("\"passphrase\":\"{passphrase}\"")) {
                            respond_status(&mut socket, "401 Unauthorized").await;
                            return;
                        }
                        if mode == MockMode::Refuse {
                            let payload = "{\"detail\":\"Данные карточек занимают 40.0 МиБ, а офлайн-пакет вмещает не больше 32 МиБ.\"}";
                            let header = format!(
                                "HTTP/1.1 422 Unprocessable Entity\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                                payload.len()
                            );
                            let _ = socket.write_all(header.as_bytes()).await;
                            let _ = socket.shutdown().await;
                            return;
                        }
                    } else {
                        let expected = format!("if-range: \"{sha256}\"");
                        let lower = request.to_ascii_lowercase();
                        if !lower.contains(&expected) {
                            respond_status(&mut socket, "409 Conflict").await;
                            return;
                        }
                    }
                    let range_start = request.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if !name.eq_ignore_ascii_case("range") {
                            return None;
                        }
                        value
                            .trim()
                            .strip_prefix("bytes=")?
                            .split('-')
                            .next()?
                            .parse::<u64>()
                            .ok()
                    });
                    let count = counter.fetch_add(1, Ordering::SeqCst);
                    respond(&mut socket, &body, range_start, mode, count).await;
                });
            }
        });
        SealedServer {
            base: Url::parse(&format!("http://{address}/")).unwrap(),
            log,
            task,
        }
    }

    async fn respond(
        socket: &mut TcpStream,
        body: &[u8],
        range_start: Option<u64>,
        mode: MockMode,
        count: usize,
    ) {
        let total = body.len();
        let sha256 = format!("{:x}", Sha256::digest(body));
        let etag = format!("\"{sha256}\"");
        if let Some(start) = range_start {
            let start = (start as usize).min(total);
            let chunk = &body[start..];
            let header = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nAccept-Ranges: bytes\r\nETag: {}\r\nX-NSP-Sha256: {}\r\nConnection: close\r\n\r\n",
                chunk.len(),
                start,
                total.saturating_sub(1),
                total,
                etag,
                sha256
            );
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(chunk).await;
            let _ = socket.shutdown().await;
            return;
        }
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nX-NSP-Sha256: {sha256}\r\nConnection: close\r\n\r\n"
        );
        let _ = socket.write_all(header.as_bytes()).await;
        if mode == MockMode::InterruptFirst && count == 0 {
            let _ = socket.write_all(&body[..total / 2]).await;
            let _ = socket.flush().await;
            let _ = socket.shutdown().await;
            return;
        }
        let _ = socket.write_all(body).await;
        let _ = socket.shutdown().await;
    }

    struct FlipServer {
        base: Url,
        requests: Arc<AtomicUsize>,
        log: Arc<std::sync::Mutex<Vec<String>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for FlipServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    /// First request: a truncated `200` tagged `"build-1"`. Every later request
    /// answers a full `200` tagged `"build-2"` — the shape of a server whose
    /// spool cache expired between two attempts.
    async fn start_flip_mock(first: Vec<u8>, second: Vec<u8>) -> FlipServer {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let counter = requests.clone();
        let request_log = log.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let first = first.clone();
                let second = second.clone();
                let counter = counter.clone();
                let request_log = request_log.clone();
                tokio::spawn(async move {
                    let request = match read_request(&mut socket).await {
                        Some(request) => request,
                        None => return,
                    };
                    request_log.lock().unwrap().push(request);
                    let count = counter.fetch_add(1, Ordering::SeqCst);
                    let (body, etag) = if count == 0 {
                        (&first, "\"build-1\"")
                    } else {
                        (&second, "\"build-2\"")
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    if count == 0 {
                        let split = body.len() / 2;
                        let _ = socket.write_all(&body[..split]).await;
                        let _ = socket.flush().await;
                        let _ = socket.shutdown().await;
                        return;
                    }
                    let _ = socket.write_all(body).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        FlipServer {
            base: Url::parse(&format!("http://{address}/")).unwrap(),
            requests,
            log,
            task,
        }
    }

    async fn download_fixture(mode: MockMode) -> (tempfile::TempDir, PathBuf, Vec<u8>, MockServer) {
        let body = std::fs::read(fixture_path("unsealed_sample.nsp")).unwrap();
        let server = start_mock(body.clone(), mode).await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("downloads").join("1.nsp.part");
        let client = NodeClient::new().unwrap();
        stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec_for(&body, false),
            &part,
            None,
            None,
            |_, _| {},
        )
        .await
        .unwrap();
        (directory, part, body, server)
    }
    #[tokio::test]
    async fn downloads_full_nsp_with_streaming_hash() {
        let (_directory, part, body, _server) = download_fixture(MockMode::Full).await;
        assert_eq!(tokio::fs::read(&part).await.unwrap(), body);
        let inspect = finalize_nsp(&part, spec_for(&body, false), None)
            .await
            .unwrap();
        assert_eq!(inspect.container_id, "000102030405060708090a0b0c0d0e0f");
        assert!(!inspect.sealed);
    }

    #[tokio::test]
    async fn resumes_interrupted_nsp_download() {
        let (_directory, part, body, server) = download_fixture(MockMode::InterruptFirst).await;
        assert!(
            server.requests.load(Ordering::SeqCst) >= 2,
            "the first connection must break and the second must resume"
        );
        assert_eq!(tokio::fs::read(&part).await.unwrap(), body);
    }

    #[tokio::test]
    async fn sealed_download_without_passphrase_asks_for_one() {
        let body = std::fs::read(fixture_path("sealed_sample.nsp")).unwrap();
        let server = start_sealed_mock(body.clone(), "test-passphrase-nsp2", MockMode::Full).await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("1.nsp.part");
        let client = NodeClient::new().unwrap();
        let result = stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec_for(&body, true),
            &part,
            None,
            None,
            |_, _| {},
        )
        .await;
        assert!(matches!(result, Err(AppError::PassphraseRequired)));
        assert!(
            server.log.lock().unwrap().is_empty(),
            "no request may leave before the user supplies a passphrase"
        );
    }

    #[tokio::test]
    async fn downloads_sealed_nsp_over_post_and_opens_it() {
        let body = std::fs::read(fixture_path("sealed_sample.nsp")).unwrap();
        let server = start_sealed_mock(body.clone(), "test-passphrase-nsp2", MockMode::Full).await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("1.nsp.part");
        let client = NodeClient::new().unwrap();
        let passphrase = Zeroizing::new("test-passphrase-nsp2".to_owned());
        stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec_for(&body, true),
            &part,
            Some(passphrase.as_str()),
            None,
            |_, _| {},
        )
        .await
        .unwrap();
        {
            let log = server.log.lock().unwrap();
            assert_eq!(log.len(), 1);
            assert!(log[0].starts_with("POST /package.nsp "), "{}", log[0]);
            assert!(log[0].contains("\"passphrase\":\"test-passphrase-nsp2\""));
            assert!(!log[0].contains("passphrase=test-passphrase-nsp2"));
        }

        let inspect = finalize_nsp(&part, spec_for(&body, true), Some(passphrase.clone()))
            .await
            .unwrap();
        assert!(inspect.sealed);
        let mut opened = NspReader::open(&part)
            .unwrap()
            .unlock(Some(passphrase.as_str()))
            .unwrap();
        let index = opened
            .read_blob("/fixture/index.html")
            .expect("the downloaded container opens offline");
        assert!(!index.is_empty());
    }

    #[tokio::test]
    async fn resumes_interrupted_sealed_nsp_over_get_and_if_range() {
        let body = std::fs::read(fixture_path("sealed_sample.nsp")).unwrap();
        let server = start_sealed_mock(
            body.clone(),
            "test-passphrase-nsp2",
            MockMode::InterruptFirst,
        )
        .await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("1.nsp.part");
        let client = NodeClient::new().unwrap();
        stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec_for(&body, true),
            &part,
            Some("test-passphrase-nsp2"),
            None,
            |_, _| {},
        )
        .await
        .unwrap();
        assert_eq!(tokio::fs::read(&part).await.unwrap(), body);
        let log = server.log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[0].starts_with("POST "));
        let resumed = log[1].to_ascii_lowercase();
        assert!(resumed.starts_with("get "), "{resumed}");
        assert!(resumed.contains("range: bytes="), "{resumed}");
        assert!(
            resumed.contains(&format!("if-range: \"{:x}\"", Sha256::digest(&body))),
            "{resumed}"
        );
        assert!(
            !resumed.contains("passphrase"),
            "a resume must not carry the secret: {resumed}"
        );
    }

    #[tokio::test]
    async fn sealed_post_with_a_wrong_passphrase_is_rejected() {
        let body = std::fs::read(fixture_path("sealed_sample.nsp")).unwrap();
        let server = start_sealed_mock(body.clone(), "test-passphrase-nsp2", MockMode::Full).await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("1.nsp.part");
        let client = NodeClient::new().unwrap();
        let result = stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec_for(&body, true),
            &part,
            Some("wrong-passphrase"),
            None,
            |_, _| {},
        )
        .await;
        assert!(matches!(result, Err(AppError::WrongPassphrase)));
        assert!(!part.exists());
    }

    #[tokio::test]
    async fn a_node_refusal_reaches_the_user_in_its_own_words() {
        let body = std::fs::read(fixture_path("sealed_sample.nsp")).unwrap();
        let server =
            start_sealed_mock(body.clone(), "test-passphrase-nsp2", MockMode::Refuse).await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("1.nsp.part");
        let client = NodeClient::new().unwrap();
        let result = stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec_for(&body, true),
            &part,
            Some("test-passphrase-nsp2"),
            None,
            |_, _| {},
        )
        .await;
        match result {
            Err(AppError::Download(message)) => {
                assert!(message.contains("32 МиБ"), "{message}");
                assert!(!message.contains("HTTP 422"), "{message}");
            }
            other => panic!("expected the node's reason, got {other:?}"),
        }
        assert!(!part.exists());
    }

    #[tokio::test]
    async fn stale_if_range_truncates_and_rewrites_the_part_from_zero() {
        let first = vec![0x11_u8; 4096];
        let second = vec![0x22_u8; 7000];
        let server = start_flip_mock(first, second.clone()).await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("1.nsp.part");
        let spec = NspManifest {
            url: "/package.nsp".into(),
            size: None,
            sha256: None,
            sealed: false,
        };
        let client = NodeClient::new().unwrap();
        stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec,
            &part,
            None,
            None,
            |_, _| {},
        )
        .await
        .unwrap();

        assert_eq!(server.requests.load(Ordering::SeqCst), 2);
        assert_eq!(tokio::fs::read(&part).await.unwrap(), second);
        assert_eq!(
            tokio::fs::read_to_string(etag_path(&part)).await.unwrap(),
            "\"build-2\""
        );
        let log = server.log.lock().unwrap();
        assert_eq!(log.len(), 2);
        let resumed = log[1].to_ascii_lowercase();
        assert!(resumed.contains("range: bytes=2048-"), "{resumed}");
        assert!(resumed.contains("if-range: \"build-1\""), "{resumed}");
    }

    #[tokio::test]
    async fn accepts_a_dynamic_container_validated_by_the_response_hash() {
        let body = std::fs::read(fixture_path("unsealed_sample.nsp")).unwrap();
        let server = start_mock(body.clone(), MockMode::Full).await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("1.nsp.part");
        let spec = NspManifest {
            url: "/package.nsp".into(),
            size: None,
            sha256: None,
            sealed: false,
        };
        let client = NodeClient::new().unwrap();
        stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec,
            &part,
            None,
            None,
            |_, _| {},
        )
        .await
        .unwrap();
        let inspect = finalize_nsp(&part, spec, None).await.unwrap();
        assert_eq!(inspect.container_id, "000102030405060708090a0b0c0d0e0f");
    }

    #[test]
    fn nested_package_identity_wins_over_the_container_default() {
        let manifest: PackageManifest = serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "nsp": {"url": "/api/packages/song_9/nsp"},
            "package": {
                "id": "song_9",
                "title": "Nested title",
                "revision": 3,
                "root_url": "/music/dashboard?song_9",
                "module": {"id": "music", "title": "Music", "root_url": "/music/dashboard"}
            }
        }))
        .unwrap();
        let metadata = crate::nsp_store::NspMetadata {
            package_id: Some("from-container".into()),
            package_revision: None,
            package_title: None,
            module_id: Some("sealed".into()),
            module_title: None,
            root_url: None,
            runtime_sha256: None,
            node_origin: None,
        };
        let inspect = NspInspect {
            container_id: "00".repeat(16),
            sealed: false,
        };

        let identity = resolve_identity(Some(&manifest), &metadata, &inspect).unwrap();
        assert_eq!("song_9", identity.package_id);
        assert_eq!("music", identity.module_id);
        assert_eq!(Some("Nested title"), identity.package_title.as_deref());
        assert_eq!(Some("Music"), identity.module_title.as_deref());
        assert_eq!(
            Some("/music/dashboard?song_9"),
            identity.root_url.as_deref()
        );
    }

    #[test]
    fn parses_dynamic_manifest_without_size_or_hash() {
        let manifest: PackageManifest = serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "nsp": {
                "url": "/api/packages/vault_sealed_5/nsp?package_id=vault_sealed_5",
                "size": null,
                "sha256": null,
                "sealed": true,
                "passphrase_prefix": "ns:vault:nsp2:v1:"
            },
            "package": {
                "id": "vault_sealed_5",
                "title": "Sealed Vault",
                "revision": 1,
                "root_url": "/api/vault/sealed/5/items?package_id=vault_sealed_5",
                "module": {"id": "vault", "title": "Vault", "root_url": "/vault/dashboard"}
            }
        }))
        .unwrap();

        assert_eq!(None, manifest.nsp.size);
        assert_eq!(None, manifest.nsp.sha256);
        assert!(manifest.nsp.sealed);
        let package = manifest.package.as_ref().unwrap();
        assert_eq!("vault_sealed_5", package.id);
        assert_eq!("vault", package.module.as_ref().unwrap().id);
        validate_manifest(&manifest).unwrap();
    }

    #[test]
    fn accepts_the_legacy_flat_package_fields() {
        let manifest: PackageManifest = serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "nsp": {"url": "/api/packages/song_1/nsp"},
            "package_id": "song_1",
            "package_title": "Song",
            "module": {"id": "music", "title": "Music", "root_url": "/music/dashboard"},
            "root_url": "/music/dashboard?song_1"
        }))
        .unwrap();

        assert!(manifest.package.is_none());
        assert_eq!(Some("song_1"), manifest.package_id.as_deref());
        validate_manifest(&manifest).unwrap();
    }

    #[test]
    fn rejects_a_nested_package_with_an_invalid_id() {
        let manifest: PackageManifest = serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "nsp": {"url": "/api/packages/song_1/nsp"},
            "package": {"id": "bad/../id", "module": {"id": "music"}}
        }))
        .unwrap();

        assert!(validate_manifest(&manifest).is_err());
    }

    #[test]
    fn defaults_the_sealed_flag_and_accepts_absent_optional_fields() {
        let manifest: PackageManifest = serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "nsp": {"url": "/api/packages/song_1/nsp"}
        }))
        .unwrap();

        assert_eq!(None, manifest.nsp.size);
        assert_eq!(None, manifest.nsp.sha256);
        assert!(!manifest.nsp.sealed);
        validate_manifest(&manifest).unwrap();
    }

    #[tokio::test]
    async fn rejects_download_with_bad_sha256() {
        let body = std::fs::read(fixture_path("unsealed_sample.nsp")).unwrap();
        let server = start_mock(body.clone(), MockMode::Full).await;
        let directory = tempfile::tempdir().unwrap();
        let part = directory.path().join("1.nsp.part");
        let mut spec = spec_for(&body, false);
        spec.sha256 = Some("00".repeat(32));
        let client = NodeClient::new().unwrap();
        let result = stage_nsp(
            &client,
            &server.base,
            &credential(),
            &spec,
            &part,
            None,
            None,
            |_, _| {},
        )
        .await;
        assert!(matches!(result, Err(AppError::Download(_))));
        assert!(!part.exists(), "a bad digest must not leave a partial file");
    }

    #[test]
    fn imports_unsealed_container_and_extracts_index_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let record =
            import_nsp_file(directory.path(), &fixture_path("unsealed_sample.nsp")).unwrap();
        assert_eq!(record.container_id, "000102030405060708090a0b0c0d0e0f");
        assert!(!record.is_sealed);
        assert_eq!(record.package_id.as_deref(), Some("fixture_pkg"));
        assert_eq!(record.module_id.as_deref(), Some("fixture"));
        assert_eq!(record.package_revision, Some(1));
        // Compared as path components: a string suffix breaks on `\\` (Windows).
        assert!(Path::new(&record.file_path).ends_with("fixture/fixture_pkg__00010203.nsp"));
        assert!(Path::new(&record.file_path).is_file());
    }

    #[test]
    fn imports_sealed_container_with_alias_and_0600() {
        let directory = tempfile::tempdir().unwrap();
        let record = import_nsp_file(directory.path(), &fixture_path("sealed_sample.nsp")).unwrap();
        assert!(record.is_sealed);
        assert_eq!(record.display_alias.as_deref(), Some("sealed_sample"));
        assert!(record.node_origin.is_none());
        // sealed Sample has no manifest metadata (index encrypted), so
        // resolve_identity falls back to a container_id-derived package id.
        assert!(record.package_id.is_some());
        assert!(
            Path::new(&record.file_path).ends_with("sealed/000102030405060708090a0b0c0d0e0f.nsp")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&record.file_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn rejects_broken_container_before_copy() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("broken.nsp");
        std::fs::write(&source, b"not an nsp2 container").unwrap();
        let result = import_nsp_file(directory.path(), &source);
        assert!(matches!(result, Err(AppError::InvalidPackage(_))));
        assert!(!directory.path().join("packages").exists());
    }

    #[test]
    fn rejects_argon2_dos_costs_before_kdf() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("dos.nsp");
        let mut writer = NspWriter::with_options(
            &source,
            true,
            Some("pass"),
            Some(true),
            100_000,
            1,
            1,
            Some([7; 16]),
        )
        .unwrap();
        writer
            .add_bytes(
                "/index.html",
                b"<html></html>",
                "text/html",
                "asset",
                "content",
            )
            .unwrap();
        writer.finish(serde_json::json!({"title": "dos"})).unwrap();
        let bytes = std::fs::read(&source).unwrap();
        let needle = b"\"m_cost_kib\":100000";
        let replacement = b"\"m_cost_kib\":999999";
        let position = bytes
            .windows(needle.len())
            .position(|window| window == needle)
            .expect("keyslots must contain the configured cost");
        let mut patched = bytes;
        patched[position..position + needle.len()].copy_from_slice(replacement);
        std::fs::write(&source, patched).unwrap();

        let result = import_nsp_file(directory.path(), &source);
        assert!(matches!(result, Err(AppError::InvalidPackage(_))));
    }

    #[test]
    fn rejects_duplicate_container_id() {
        let directory = tempfile::tempdir().unwrap();
        import_nsp_file(directory.path(), &fixture_path("unsealed_sample.nsp")).unwrap();
        let result = import_nsp_file(directory.path(), &fixture_path("unsealed_sample.nsp"));
        assert!(matches!(result, Err(AppError::AlreadyExists(_))));
    }

    #[test]
    fn exports_sealed_repack_without_plaintext_temp_file() {
        let directory = tempfile::tempdir().unwrap();
        let record =
            import_nsp_file(directory.path(), &fixture_path("unsealed_sample.nsp")).unwrap();
        let destination = directory.path().join("exported.nsp");
        export_nsp_file(
            directory.path(),
            &record.container_id,
            &destination,
            Some("export-passphrase"),
        )
        .unwrap();

        let reader = NspReader::open(&destination).unwrap();
        assert!(reader.inspect().sealed);
        let slots = String::from_utf8_lossy(reader.raw_keyslots()).into_owned();
        assert!(slots.contains("\"m_cost_kib\":65536"), "{slots}");
        assert!(slots.contains("\"t_cost\":3"), "{slots}");
        assert!(slots.contains("\"p_cost\":1"), "{slots}");
        let mut unlocked = reader.unlock(Some("export-passphrase")).unwrap();
        let expected = {
            let mut source = NspReader::open(fixture_path("unsealed_sample.nsp"))
                .unwrap()
                .unlock(None)
                .unwrap();
            source.read_blob("/fixture/index.html").unwrap()
        };
        assert_eq!(unlocked.read_blob("/fixture/index.html").unwrap(), expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&destination)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(
            !directory.path().join("exported.nsp.tmp").exists(),
            "the sealed writer must publish its temporary ciphertext"
        );
    }

    #[test]
    fn exports_unsealed_copy_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let record =
            import_nsp_file(directory.path(), &fixture_path("unsealed_sample.nsp")).unwrap();
        let destination = directory.path().join("copy.nsp");
        export_nsp_file(directory.path(), &record.container_id, &destination, None).unwrap();
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            std::fs::read(fixture_path("unsealed_sample.nsp")).unwrap()
        );
    }

    #[test]
    fn refuses_to_reseal_an_already_sealed_source() {
        let directory = tempfile::tempdir().unwrap();
        let record = import_nsp_file(directory.path(), &fixture_path("sealed_sample.nsp")).unwrap();
        let result = export_nsp_file(
            directory.path(),
            &record.container_id,
            &directory.path().join("out.nsp"),
            Some("another-pass"),
        );
        assert!(matches!(result, Err(AppError::InvalidPackage(_))));
    }

    #[test]
    fn rekey_switches_old_and_new_passphrases() {
        let directory = tempfile::tempdir().unwrap();
        let record = import_nsp_file(directory.path(), &fixture_path("sealed_sample.nsp")).unwrap();
        let path = PathBuf::from(&record.file_path);

        let updated = rekey_nsp_file(
            directory.path(),
            &record.container_id,
            "test-passphrase-nsp2",
            "new-pass",
        )
        .unwrap();
        assert_eq!(updated.file_size, std::fs::metadata(&path).unwrap().len());
        assert_eq!(updated.file_mtime_ms, file_mtime_ms_for(&path).unwrap());

        assert!(matches!(
            NspReader::open(&path)
                .unwrap()
                .unlock(Some("test-passphrase-nsp2")),
            Err(NspError::WrongPassphrase)
        ));
        let mut unlocked = NspReader::open(&path)
            .unwrap()
            .unlock(Some("new-pass"))
            .unwrap();
        assert_eq!(
            unlocked.read_blob("/fixture/index.html").unwrap().len(),
            26_685
        );

        assert!(matches!(
            rekey_nsp_file(directory.path(), &record.container_id, "wrong-old", "next"),
            Err(AppError::WrongPassphrase)
        ));
    }

    #[test]
    fn parses_content_range_and_classifies_responses() {
        assert_eq!(parse_content_range("bytes 5-9/10"), Some((5, Some(10))));
        assert_eq!(parse_content_range("bytes 5-9/*"), Some((5, None)));
        assert_eq!(parse_content_range("items 5-9/10"), None);
        assert!(matches!(
            classify_range_response(StatusCode::PARTIAL_CONTENT, Some("bytes 5-9/10"), 5),
            RangeOutcome::Resume { offset: 5 }
        ));
        assert!(matches!(
            classify_range_response(StatusCode::PARTIAL_CONTENT, Some("bytes 7-9/10"), 5),
            RangeOutcome::Restart
        ));
        assert!(matches!(
            classify_range_response(StatusCode::OK, None, 5),
            RangeOutcome::Full
        ));
    }

    #[tokio::test]
    async fn open_partial_rehashes_the_prefix_before_appending() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("body.part");
        tokio::fs::write(&path, b"hel").await.unwrap();

        let (mut file, mut hasher, byte_size) = open_partial(&path, 3).await.unwrap();
        assert_eq!(byte_size, 3);
        hasher.update(b"lo");
        file.write_all(b"lo").await.unwrap();
        file.flush().await.unwrap();
        drop(file);

        assert_eq!(
            format!("{:x}", hasher.finalize()),
            format!("{:x}", Sha256::digest(b"hello"))
        );
        assert_eq!(tokio::fs::read(&path).await.unwrap(), b"hello");
    }

    #[tokio::test]
    async fn open_partial_from_zero_truncates_the_stale_body() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("body.part");
        tokio::fs::write(&path, b"stale bytes").await.unwrap();

        let (_file, _, byte_size) = open_partial(&path, 0).await.unwrap();
        assert_eq!(byte_size, 0);
        assert_eq!(tokio::fs::metadata(&path).await.unwrap().len(), 0);
    }
}
