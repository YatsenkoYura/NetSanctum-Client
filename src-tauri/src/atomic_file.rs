use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::error::{AppError, AppResult};

pub fn write(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::Storage("atomic file has no parent directory".into()))?;
    std::fs::create_dir_all(parent).map_err(|error| AppError::Storage(error.to_string()))?;
    #[cfg(unix)]
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| AppError::Storage(error.to_string()))?;

    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| AppError::Storage(error.to_string()))?;
    temporary
        .write_all(bytes)
        .and_then(|_| temporary.as_file_mut().sync_all())
        .map_err(|error| AppError::Storage(error.to_string()))?;
    #[cfg(unix)]
    temporary
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|error| AppError::Storage(error.to_string()))?;
    temporary
        .persist(path)
        .map_err(|error| AppError::Storage(error.error.to_string()))?;
    sync_directory(parent)
}

/// Atomically replace a user-visible working-tree file without changing the
/// user's directory/file permissions (unlike the private vault writer above).
#[allow(dead_code)] // Public within the Rust crate for non-streaming Drive payloads and tests.
pub fn write_user_file(path: &Path, bytes: &[u8]) -> AppResult<()> {
    write_user_stream(path, &mut std::io::Cursor::new(bytes))
}

/// Streaming counterpart to `write_user_file`.
pub fn write_user_stream<R: Read>(path: &Path, reader: &mut R) -> AppResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::Storage("user file has no parent".into()))?;
    std::fs::create_dir_all(parent).map_err(|e| AppError::Storage(e.to_string()))?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| AppError::Storage(e.to_string()))?;
    std::io::copy(reader, &mut temporary).map_err(|e| AppError::Storage(e.to_string()))?;
    #[cfg(unix)]
    temporary
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o644))
        .map_err(|e| AppError::Storage(e.to_string()))?;
    temporary
        .as_file_mut()
        .sync_all()
        .map_err(|e| AppError::Storage(e.to_string()))?;
    temporary
        .persist(path)
        .map_err(|e| AppError::Storage(e.error.to_string()))?;
    sync_directory(parent)
}

pub async fn write_async(path: PathBuf, bytes: Vec<u8>) -> AppResult<()> {
    tokio::task::spawn_blocking(move || write(&path, &bytes))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?
}

#[cfg(unix)]
pub fn sync_directory(path: &Path) -> AppResult<()> {
    std::fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| AppError::Storage(error.to_string()))
}

#[cfg(not(unix))]
pub fn sync_directory(_path: &Path) -> AppResult<()> {
    Ok(())
}

pub async fn sync_directory_async(path: PathBuf) -> AppResult<()> {
    tokio::task::spawn_blocking(move || sync_directory(&path))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::write;

    #[test]
    fn atomically_replaces_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("value.json");
        write(&path, b"first").unwrap();
        write(&path, b"second").unwrap();
        assert_eq!(b"second", std::fs::read(path).unwrap().as_slice());
    }
}
