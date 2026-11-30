use crate::nsp2::{
    crypto::{self, KeySlots},
    error::{NspError, Result},
    index::{BlobMeta, NspIndex},
    spec::{
        CHUNK_SIZE, FLAG_PADDED, FLAG_SEALED, FOOTER_SIZE, Footer, HEADER_SIZE, Header,
        MAX_INDEX_LEN, MAX_KEYSLOTS_LEN, PADDED_ALIGNMENT, sha256,
    },
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
use zeroize::{Zeroize, Zeroizing};

pub struct NspReader {
    path: std::path::PathBuf,
    pub header: Header,
    pub footer: Footer,
    total_len: u64,
    keyslots: Option<KeySlots>,
    raw_keyslots: Vec<u8>,
    unsealed_index: Option<NspIndex>,
}
pub struct UnlockedNsp {
    file: File,
    pub header: Header,
    pub footer: Footer,
    pub index: NspIndex,
    dek: Option<Zeroizing<[u8; 32]>>,
    index_offset: u64,
}
impl NspReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_owned();
        let mut f = File::open(&path)?;
        let total = f.metadata()?.len();
        if total < (HEADER_SIZE + FOOTER_SIZE) as u64 {
            return Err(NspError::InvalidContainer("file too short".into()));
        }
        let mut hr = [0; HEADER_SIZE];
        f.seek(SeekFrom::Start(0))?;
        f.read_exact(&mut hr)?;
        let header = Header::parse(hr)?;
        let mut fr = [0; FOOTER_SIZE];
        f.seek(SeekFrom::Start(total - FOOTER_SIZE as u64))?;
        f.read_exact(&mut fr)?;
        let footer = Footer::parse(fr)?;
        if footer.flags != header.flags {
            return Err(NspError::FlagsMismatch);
        }
        if header.flags & !(FLAG_SEALED | FLAG_PADDED) != 0 {
            return Err(NspError::InvalidContainer("unknown header flags".into()));
        }
        if footer.index_len > MAX_INDEX_LEN {
            return Err(NspError::InvalidContainer("index exceeds 64 MiB".into()));
        }
        let footer_start = total - FOOTER_SIZE as u64;
        let index_end = footer
            .index_offset
            .checked_add(footer.index_len)
            .ok_or_else(|| NspError::InvalidContainer("index bounds overflow".into()))?;
        if footer.index_offset < HEADER_SIZE as u64 || index_end > footer_start {
            return Err(NspError::InvalidContainer("index is out of bounds".into()));
        }
        if header.flags & FLAG_PADDED != 0 && footer.index_offset % PADDED_ALIGNMENT != 0 {
            return Err(NspError::InvalidContainer(
                "padded index is not 256 KiB aligned".into(),
            ));
        }
        let sealed = header.flags & FLAG_SEALED != 0;
        let (keyslots, raw_keyslots, unsealed_index) = if sealed {
            if footer.keyslots_len > MAX_KEYSLOTS_LEN {
                return Err(NspError::InvalidContainer("KeySlots exceed 64 KiB".into()));
            }
            let slots_end = footer
                .keyslots_offset
                .checked_add(footer.keyslots_len as u64)
                .ok_or_else(|| NspError::InvalidContainer("KeySlots bounds overflow".into()))?;
            if footer.index_len < 16
                || footer.keyslots_offset != index_end
                || slots_end != footer_start
            {
                return Err(NspError::InvalidContainer(
                    "KeySlots are out of bounds".into(),
                ));
            }
            f.seek(SeekFrom::Start(footer.keyslots_offset))?;
            let mut b = vec![0; footer.keyslots_len as usize];
            f.read_exact(&mut b)?;
            let k = KeySlots::parse(&b)?;
            (Some(k), b, None)
        } else {
            if footer.keyslots_offset != 0 || footer.keyslots_len != 0 || index_end != footer_start
            {
                return Err(NspError::InvalidContainer("invalid unsealed layout".into()));
            }
            f.seek(SeekFrom::Start(footer.index_offset))?;
            let mut compressed = vec![0; footer.index_len as usize];
            f.read_exact(&mut compressed)?;
            if sha256(&compressed) != footer.index_hash_or_salt {
                return Err(NspError::AuthFailed);
            }
            let json = zstd::bulk::decompress(&compressed, 64 * 1024 * 1024)
                .map_err(|e| NspError::Compression(e.to_string()))?;
            (None, Vec::new(), Some(NspIndex::parse(&json)?))
        };
        Ok(Self {
            path,
            header,
            footer,
            total_len: total,
            keyslots,
            raw_keyslots,
            unsealed_index,
        })
    }
    pub fn unlock(self, passphrase: Option<&str>) -> Result<UnlockedNsp> {
        let mut file = File::open(&self.path)?;
        let sealed = self.header.flags & FLAG_SEALED != 0;
        if !sealed {
            let index_offset = self.footer.index_offset;
            return Ok(UnlockedNsp {
                file,
                header: self.header,
                footer: self.footer,
                index: self.unsealed_index.unwrap(),
                dek: None,
                index_offset,
            });
        }
        let pass = passphrase.ok_or(NspError::WrongPassphrase)?;
        // KeySlots::parse validated all slots and their anti-DoS limits before this first Argon2 call.
        let index_offset = self.footer.index_offset;
        let dek = crypto::unwrap_dek(self.keyslots.as_ref().unwrap(), &self.header, pass)?;
        file.seek(SeekFrom::Start(self.footer.index_offset))?;
        let mut enc = vec![0; self.footer.index_len as usize];
        file.read_exact(&mut enc)?;
        let key = crypto::index_key(
            &dek,
            &self.header.container_id,
            &self.footer.index_hash_or_salt,
        )?;
        let mut aad = Vec::with_capacity(104);
        aad.extend_from_slice(&self.header.raw);
        aad.extend_from_slice(&self.footer.raw);
        let zstd_index = Zeroizing::new(crypto::crypt(&key, &[0; 12], &enc, &aad, false)?);
        let json = Zeroizing::new(
            zstd::bulk::decompress(&zstd_index, 64 * 1024 * 1024)
                .map_err(|e| NspError::Compression(e.to_string()))?,
        );
        let index = NspIndex::parse(&json)?;
        Ok(UnlockedNsp {
            file,
            header: self.header,
            footer: self.footer,
            index,
            dek: Some(dek),
            index_offset,
        })
    }
    pub fn file_len(&self) -> u64 {
        self.total_len
    }
    pub fn raw_keyslots(&self) -> &[u8] {
        &self.raw_keyslots
    }
}
/// Non-destructive NSP inspection results.
#[derive(Clone, Debug)]
pub struct NspInspect {
    pub container_id: String,
    pub sealed: bool,
}
impl NspReader {
    pub fn inspect(&self) -> NspInspect {
        let sealed = self.header.flags & FLAG_SEALED != 0;
        let cid: String = self
            .header
            .container_id
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect();
        NspInspect {
            container_id: cid,
            sealed,
        }
    }
}
impl UnlockedNsp {
    pub fn read_blob(&mut self, url: &str) -> Result<Vec<u8>> {
        let e = self.index.entry(url)?;
        let b = self.index.blob(e.blob_id)?.clone();
        let out = self.read_blob_range(&b, 0, b.raw_len)?;
        let hash = format!("{:x}", Sha256::digest(&out));
        if hash != b.sha256.to_ascii_lowercase() {
            return Err(NspError::AuthFailed);
        }
        Ok(out)
    }
    pub fn read_range(&mut self, url: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        let e = self.index.entry(url)?;
        let b = self.index.blob(e.blob_id)?.clone();
        self.read_blob_range(&b, start, len)
    }
    fn read_blob_range(&mut self, b: &BlobMeta, start: u64, len: u64) -> Result<Vec<u8>> {
        if start > b.raw_len || len > b.raw_len - start {
            return Err(NspError::InvalidContainer(
                "requested range exceeds resource".into(),
            ));
        }
        let sealed = self.dek.is_some();
        if sealed && b.compression == "none" {
            return self.sealed_none_range(b, start, len);
        }
        if !sealed && b.compression == "none" {
            self.file.seek(SeekFrom::Start(b.offset + start))?;
            let mut out = vec![0; len as usize];
            self.file.read_exact(&mut out)?;
            return Ok(out);
        }
        if len == 0 && b.raw_len != 0 {
            return Ok(Vec::new());
        }
        let encoded = self.read_encoded(b, sealed)?;
        let raw = if b.compression == "zstd" {
            zstd::bulk::decompress(
                &encoded,
                usize::try_from(b.raw_len)
                    .map_err(|_| NspError::CorruptedIndex("raw_len too large".into()))?,
            )
            .map_err(|e| NspError::Compression(e.to_string()))?
        } else {
            encoded
        };
        if raw.len() as u64 != b.raw_len {
            return Err(NspError::CorruptedIndex("decoded length mismatch".into()));
        }
        Ok(raw[start as usize..(start + len) as usize].to_vec())
    }
    fn read_encoded(&mut self, b: &BlobMeta, sealed: bool) -> Result<Vec<u8>> {
        self.file.seek(SeekFrom::Start(b.offset))?;
        if !sealed {
            if b.stored_len != b.encoded_len {
                return Err(NspError::CorruptedIndex(
                    "unsealed stored_len mismatch".into(),
                ));
            }
            let mut x = vec![0; b.encoded_len as usize];
            self.file.read_exact(&mut x)?;
            return Ok(x);
        }
        let dek = self
            .dek
            .as_ref()
            .ok_or_else(|| NspError::InvalidContainer("container is locked".into()))?;
        let key = crypto::blob_key(dek, &self.header.container_id, b.id)?;
        let chunk_size = if b.chunk_size == 0 {
            CHUNK_SIZE as u64
        } else {
            b.chunk_size
        };
        if chunk_size != CHUNK_SIZE as u64 {
            return Err(NspError::CorruptedIndex("invalid sealed chunk_size".into()));
        }
        let n = if b.encoded_len == 0 {
            1
        } else {
            (b.encoded_len + chunk_size - 1) / chunk_size
        };
        let expected = b.encoded_len + n * 16;
        if expected != b.stored_len {
            return Err(NspError::CorruptedIndex(
                "sealed stored_len mismatch".into(),
            ));
        }
        let mut out = Vec::with_capacity(b.encoded_len as usize);
        for i in 0..n {
            let plen = if b.encoded_len == 0 {
                0
            } else if i + 1 == n {
                b.encoded_len - i * chunk_size
            } else {
                chunk_size
            };
            let mut ct = vec![0; plen as usize + 16];
            self.file.read_exact(&mut ct)?;
            let aad = crypto::chunk_aad(&self.header.container_id, b.id, i, i + 1 == n);
            let pt = crypto::crypt(&key, &crypto::chunk_nonce(i), &ct, &aad, false)?;
            if pt.len() != plen as usize {
                return Err(NspError::AuthFailed);
            }
            out.extend_from_slice(&pt)
        }
        Ok(out)
    }
    fn sealed_none_range(&mut self, b: &BlobMeta, start: u64, len: u64) -> Result<Vec<u8>> {
        let dek = self
            .dek
            .as_ref()
            .ok_or_else(|| NspError::InvalidContainer("container is locked".into()))?;
        let key = crypto::blob_key(dek, &self.header.container_id, b.id)?;
        let cs = CHUNK_SIZE as u64;
        let n = if b.encoded_len == 0 {
            1
        } else {
            (b.encoded_len + cs - 1) / cs
        };
        if b.stored_len != b.encoded_len + n * 16 {
            return Err(NspError::CorruptedIndex(
                "sealed stored_len mismatch".into(),
            ));
        }
        if b.encoded_len == 0 {
            self.file.seek(SeekFrom::Start(b.offset))?;
            let mut tag = [0u8; 16];
            self.file.read_exact(&mut tag)?;
            let aad = crypto::chunk_aad(&self.header.container_id, b.id, 0, true);
            crypto::crypt(&key, &crypto::chunk_nonce(0), &tag, &aad, false)?;
            return Ok(Vec::new());
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        let first = start / cs;
        let last = (start + len - 1) / cs;
        self.file
            .seek(SeekFrom::Start(b.offset + first * (cs + 16)))?;
        let mut buf = Vec::new();
        for i in first..=last {
            let plen = if i + 1 == n {
                b.encoded_len - i * cs
            } else {
                cs
            };
            let mut ct = vec![0; plen as usize + 16];
            self.file.read_exact(&mut ct)?;
            let aad = crypto::chunk_aad(&self.header.container_id, b.id, i, i + 1 == n);
            let p = crypto::crypt(&key, &crypto::chunk_nonce(i), &ct, &aad, false)?;
            buf.extend_from_slice(&p)
        }
        let base = first * cs;
        Ok(buf[(start - base) as usize..(start - base + len) as usize].to_vec())
    }
    /// Stream one blob's decoded plaintext into `sink` without materialising the
    /// whole resource. This is the export path: a sealed writer consumes the
    /// chunks as they arrive and never needs a plaintext spool on disk. The
    /// digest and length are checked against the index before returning.
    pub fn stream_blob_id<F>(&mut self, blob_id: u64, mut sink: F) -> Result<()>
    where
        F: FnMut(&[u8]) -> Result<()>,
    {
        let b = self.index.blob(blob_id)?.clone();
        let sealed = self.dek.is_some();
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut emit = |chunk: &[u8]| -> Result<()> {
            hasher.update(chunk);
            total += chunk.len() as u64;
            sink(chunk)
        };
        if !sealed && b.compression == "none" {
            if b.stored_len != b.encoded_len {
                return Err(NspError::CorruptedIndex(
                    "unsealed stored_len mismatch".into(),
                ));
            }
            self.file.seek(SeekFrom::Start(b.offset))?;
            let mut remaining = b.raw_len;
            let mut buf = [0u8; CHUNK_SIZE];
            while remaining > 0 {
                let take = remaining.min(CHUNK_SIZE as u64) as usize;
                self.file.read_exact(&mut buf[..take])?;
                emit(&buf[..take])?;
                remaining -= take as u64;
            }
        } else if !sealed && b.compression == "zstd" {
            if b.stored_len != b.encoded_len {
                return Err(NspError::CorruptedIndex(
                    "unsealed stored_len mismatch".into(),
                ));
            }
            self.file.seek(SeekFrom::Start(b.offset))?;
            {
                let mut decoder =
                    zstd::stream::read::Decoder::new(self.file.by_ref().take(b.encoded_len))
                        .map_err(|e| NspError::Compression(e.to_string()))?;
                let mut buf = [0u8; CHUNK_SIZE];
                loop {
                    let read = decoder.read(&mut buf)?;
                    if read == 0 {
                        break;
                    }
                    emit(&buf[..read])?;
                }
            }
        } else {
            // Sealed blobs are authenticated chunk-by-chunk and then decoded in RAM;
            // no plaintext ever reaches a temporary file.
            let encoded = self.read_encoded(&b, sealed)?;
            let raw = if b.compression == "zstd" {
                zstd::bulk::decompress(
                    &encoded,
                    usize::try_from(b.raw_len)
                        .map_err(|_| NspError::CorruptedIndex("raw_len too large".into()))?,
                )
                .map_err(|e| NspError::Compression(e.to_string()))?
            } else {
                encoded
            };
            if raw.len() as u64 != b.raw_len {
                return Err(NspError::CorruptedIndex("decoded length mismatch".into()));
            }
            for chunk in raw.chunks(CHUNK_SIZE) {
                emit(chunk)?;
            }
        }
        drop(emit);
        if total != b.raw_len {
            return Err(NspError::CorruptedIndex("decoded length mismatch".into()));
        }
        let digest = format!("{:x}", hasher.finalize());
        if digest != b.sha256.to_ascii_lowercase() {
            return Err(NspError::AuthFailed);
        }
        Ok(())
    }
    pub fn index_offset(&self) -> u64 {
        self.index_offset
    }
}
/// The decrypted index is plaintext metadata and lives only as long as the
/// active gateway session. Wipe every string it owns on drop; the `DEK` is
/// already a `Zeroizing` array, and the file handle owns no plaintext.
impl Drop for UnlockedNsp {
    fn drop(&mut self) {
        fn wipe_json(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::String(text) => text.zeroize(),
                serde_json::Value::Array(items) => {
                    for mut item in std::mem::take(items) {
                        wipe_json(&mut item)
                    }
                }
                serde_json::Value::Object(map) => {
                    for (mut key, mut item) in std::mem::take(map) {
                        key.zeroize();
                        wipe_json(&mut item)
                    }
                }
                _ => {}
            }
        }
        for entry in &mut self.index.entries {
            entry.url.zeroize();
            entry.mime.zeroize();
            entry.entry_type.zeroize();
            entry.layer.zeroize();
        }
        for blob in &mut self.index.blobs {
            blob.compression.zeroize();
            blob.sha256.zeroize();
        }
        wipe_json(&mut self.index.package.0);
    }
}
