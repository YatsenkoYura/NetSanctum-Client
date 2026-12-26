use crate::nsp2::{
    crypto::{self, KeySlot},
    error::{NspError, Result},
    index::{BlobMeta, EntryMeta, NspIndex, PackageMeta},
    spec::{
        CHUNK_SIZE, FLAG_PADDED, FLAG_SEALED, FOOTER_SIZE, Footer, HEADER_SIZE, Header,
        MAX_INDEX_LEN, PADDED_ALIGNMENT, sha256,
    },
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, KeyInit},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub struct NspWriter {
    target: PathBuf,
    tmp: PathBuf,
    file: File,
    header: Header,
    dek: Option<Zeroizing<[u8; 32]>>,
    pass: Option<Zeroizing<String>>,
    blobs: Vec<BlobMeta>,
    entries: Vec<EntryMeta>,
    dedup: HashMap<String, u64>,
    padded: bool,
    m: u32,
    t: u32,
    p: u32,
}
impl NspWriter {
    pub fn create(
        path: impl AsRef<Path>,
        sealed: bool,
        passphrase: Option<&str>,
        padded: Option<bool>,
    ) -> Result<Self> {
        Self::with_options(path, sealed, passphrase, padded, 65536, 3, 1, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn with_options(
        path: impl AsRef<Path>,
        sealed: bool,
        passphrase: Option<&str>,
        padded: Option<bool>,
        m: u32,
        t: u32,
        p: u32,
        container_id: Option<[u8; 16]>,
    ) -> Result<Self> {
        if sealed && passphrase.is_none() {
            return Err(NspError::InvalidContainer(
                "sealed writer needs passphrase".into(),
            ));
        }
        if sealed && (!(16384..=524288).contains(&m) || t == 0 || t > 16 || p == 0 || p > 8) {
            return Err(NspError::Argon2LimitExceeded);
        }
        let target = path.as_ref().to_owned();
        let mut tmp = target.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&tmp)?;
        let id = match container_id {
            Some(x) => x,
            None => {
                let mut x = [0; 16];
                getrandom::fill(&mut x)
                    .map_err(|e| NspError::InvalidContainer(format!("random source: {e}")))?;
                x
            }
        };
        let padded = padded.unwrap_or(sealed);
        let flags = (if sealed { FLAG_SEALED } else { 0 }) | (if padded { FLAG_PADDED } else { 0 });
        let header = Header::new(flags, id);
        let mut w = Self {
            target,
            tmp,
            file,
            header: header.clone(),
            dek: None,
            pass: passphrase.map(|x| Zeroizing::new(x.to_owned())),
            blobs: vec![],
            entries: vec![],
            dedup: HashMap::new(),
            padded,
            m,
            t,
            p,
        };
        w.file.write_all(&header.raw)?;
        if sealed {
            let mut d = Zeroizing::new([0; 32]);
            getrandom::fill(&mut *d)
                .map_err(|e| NspError::InvalidContainer(format!("random source: {e}")))?;
            w.dek = Some(d)
        }
        Ok(w)
    }
    pub fn add_bytes(
        &mut self,
        url: &str,
        data: &[u8],
        mime: &str,
        entry_type: &str,
        layer: &str,
    ) -> Result<()> {
        self.add_stream(
            url,
            &mut std::io::Cursor::new(data),
            mime,
            entry_type,
            layer,
        )
    }
    /// Copy one unsealed source blob into this sealed writer as a single,
    /// directly encrypted blob. The source stream is the only plaintext path:
    /// nothing is spooled to a temporary file and the target sees ciphertext
    /// only. Returns the new blob id so entries can be re-pointed at it.
    pub fn add_sealed_blob_from_unsealed(
        &mut self,
        source: &mut crate::nsp2::reader::UnlockedNsp,
        blob: &BlobMeta,
    ) -> Result<u64> {
        if self.dek.is_none() {
            return Err(NspError::InvalidContainer(
                "sealed writer has no DEK".into(),
            ));
        }
        if let Some(&id) = self.dedup.get(&blob.sha256) {
            return Ok(id);
        }
        let id = self.blobs.len() as u64;
        let offset = self.file.stream_position()?;
        let dek = self.dek.as_ref().expect("sealed writer has DEK").clone();
        let container_id = self.header.container_id;
        let key = crypto::blob_key(&dek, &container_id, id)?;
        let raw_len = blob.raw_len;
        let chunk_count = if raw_len == 0 {
            1
        } else {
            raw_len.div_ceil(CHUNK_SIZE as u64)
        };
        let mut pending = Vec::<u8>::new();
        let mut written = 0u64;
        let mut chunk_index = 0u64;
        {
            let file = &mut self.file;
            let mut emit = |chunk: &[u8]| -> Result<()> {
                pending.extend_from_slice(chunk);
                while pending.len() >= CHUNK_SIZE {
                    if written + CHUNK_SIZE as u64 > raw_len {
                        return Err(NspError::CorruptedIndex(
                            "source blob exceeds its recorded length".into(),
                        ));
                    }
                    let is_last = written + CHUNK_SIZE as u64 == raw_len;
                    let plaintext: Vec<u8> = pending.drain(..CHUNK_SIZE).collect();
                    write_sealed_chunk(
                        file,
                        &key,
                        &container_id,
                        id,
                        chunk_index,
                        &plaintext,
                        is_last,
                    )?;
                    chunk_index += 1;
                    written += CHUNK_SIZE as u64;
                }
                Ok(())
            };
            source.stream_blob_id(blob.id, &mut emit)?;
        }
        if raw_len == 0 {
            write_sealed_chunk(&mut self.file, &key, &container_id, id, 0, &[], true)?;
        } else if !pending.is_empty() {
            if written + pending.len() as u64 != raw_len {
                return Err(NspError::CorruptedIndex(
                    "source blob length mismatch".into(),
                ));
            }
            write_sealed_chunk(
                &mut self.file,
                &key,
                &container_id,
                id,
                chunk_index,
                &pending,
                true,
            )?;
            written = raw_len;
        }
        if written != raw_len {
            return Err(NspError::CorruptedIndex(
                "source blob length mismatch".into(),
            ));
        }
        let stored_len = raw_len + chunk_count * 16;
        self.blobs.push(BlobMeta {
            id,
            offset,
            stored_len,
            encoded_len: raw_len,
            raw_len,
            compression: "none".into(),
            chunk_size: CHUNK_SIZE as u64,
            sha256: blob.sha256.clone(),
        });
        self.dedup.insert(blob.sha256.clone(), id);
        Ok(id)
    }
    /// Register an entry that points at an already-written blob.
    pub fn add_entry_alias(
        &mut self,
        url: &str,
        blob_id: u64,
        mime: &str,
        entry_type: &str,
        layer: &str,
    ) -> Result<()> {
        if url.is_empty() {
            return Err(NspError::InvalidContainer("resource URL is empty".into()));
        }
        if !self.blobs.iter().any(|blob| blob.id == blob_id) {
            return Err(NspError::CorruptedIndex(
                "entry references missing blob".into(),
            ));
        }
        self.entries.push(EntryMeta {
            url: url.into(),
            blob_id,
            mime: mime.into(),
            entry_type: entry_type.into(),
            layer: layer.into(),
        });
        Ok(())
    }
    /// Write one resource straight into an unsealed container, uncompressed:
    /// `feed` hands over the contents piece by piece. Unlike `add_stream` it
    /// needs no second copy of a large file on the disk or in memory.
    pub fn add_unsealed(
        &mut self,
        url: &str,
        mime: &str,
        feed: impl FnOnce(&mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()>,
    ) -> Result<()> {
        if self.dek.is_some() || url.is_empty() {
            return Err(NspError::InvalidContainer(
                "a direct write needs an unsealed container and a resource URL".into(),
            ));
        }
        let offset = self.file.stream_position()?;
        let mut hasher = Sha256::new();
        let mut raw_len = 0u64;
        let file = &mut self.file;
        feed(&mut |chunk| {
            file.write_all(chunk)?;
            hasher.update(chunk);
            raw_len += chunk.len() as u64;
            Ok(())
        })?;
        let sha256 = format!("{:x}", hasher.finalize());
        let blob_id = match self.dedup.get(&sha256) {
            Some(&present) => {
                self.file.set_len(offset)?;
                self.file.seek(SeekFrom::Start(offset))?;
                present
            }
            None => {
                let id = self.blobs.len() as u64;
                self.blobs.push(BlobMeta {
                    id,
                    offset,
                    stored_len: raw_len,
                    encoded_len: raw_len,
                    raw_len,
                    compression: "none".into(),
                    chunk_size: 0,
                    sha256: sha256.clone(),
                });
                self.dedup.insert(sha256, id);
                id
            }
        };
        self.add_entry_alias(url, blob_id, mime, "asset", "content")
    }
    pub fn add_stream<R: Read>(
        &mut self,
        url: &str,
        source: &mut R,
        mime: &str,
        entry_type: &str,
        layer: &str,
    ) -> Result<()> {
        if url.is_empty() {
            return Err(NspError::InvalidContainer("resource URL is empty".into()));
        }
        let mut spool = tempfile::tempfile()?;
        let mut hasher = Sha256::new();
        let mut raw_len = 0u64;
        let mut buf = vec![0; CHUNK_SIZE];
        loop {
            let n = source.read(&mut buf)?;
            if n == 0 {
                break;
            }
            spool.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            raw_len += n as u64
        }
        let sha = format!("{:x}", hasher.finalize());
        if let Some(&id) = self.dedup.get(&sha) {
            self.entries.push(EntryMeta {
                url: url.into(),
                blob_id: id,
                mime: mime.into(),
                entry_type: entry_type.into(),
                layer: layer.into(),
            });
            return Ok(());
        }
        let id = self.blobs.len() as u64;
        let offset = self.file.stream_position()?;
        let compress = should_compress(mime);
        let (encoded_len, stored_len, compression) = if compress {
            let raw = read_all(&mut spool, raw_len)?;
            let encoded =
                zstd::bulk::compress(&raw, 0).map_err(|e| NspError::Compression(e.to_string()))?;
            let en = encoded.len() as u64;
            self.write_encoded(id, &encoded)?;
            (
                en,
                self.file.stream_position()? - offset,
                "zstd".to_string(),
            )
        } else {
            self.write_spooled(id, &mut spool, raw_len)?;
            (
                raw_len,
                self.file.stream_position()? - offset,
                "none".to_string(),
            )
        };
        self.blobs.push(BlobMeta {
            id,
            offset,
            stored_len,
            encoded_len,
            raw_len,
            compression,
            chunk_size: if self.dek.is_some() {
                CHUNK_SIZE as u64
            } else {
                0
            },
            sha256: sha.clone(),
        });
        self.dedup.insert(sha, id);
        self.entries.push(EntryMeta {
            url: url.into(),
            blob_id: id,
            mime: mime.into(),
            entry_type: entry_type.into(),
            layer: layer.into(),
        });
        Ok(())
    }
    fn write_encoded(&mut self, id: u64, data: &[u8]) -> Result<()> {
        if let Some(dek) = &self.dek {
            let key = crypto::blob_key(dek, &self.header.container_id, id)?;
            let n = if data.is_empty() {
                1
            } else {
                data.len().div_ceil(CHUNK_SIZE)
            };
            for i in 0..n {
                let s = i * CHUNK_SIZE;
                let e = data.len().min(s + CHUNK_SIZE);
                let pt = if data.is_empty() {
                    &[][..]
                } else {
                    &data[s..e]
                };
                let aad = crypto::chunk_aad(&self.header.container_id, id, i as u64, i + 1 == n);
                let ct = crypto::crypt(&key, &crypto::chunk_nonce(i as u64), pt, &aad, true)?;
                self.file.write_all(&ct)?
            }
        } else {
            for c in data.chunks(CHUNK_SIZE) {
                self.file.write_all(c)?
            }
        }
        Ok(())
    }
    fn write_spooled(&mut self, id: u64, spool: &mut File, len: u64) -> Result<()> {
        spool.seek(SeekFrom::Start(0))?;
        if let Some(dek) = &self.dek {
            let key = crypto::blob_key(dek, &self.header.container_id, id)?;
            let n = if len == 0 {
                1
            } else {
                len.div_ceil(CHUNK_SIZE as u64)
            };
            for i in 0..n {
                let l = if len == 0 {
                    0
                } else {
                    (len - i * CHUNK_SIZE as u64).min(CHUNK_SIZE as u64) as usize
                };
                let mut pt = vec![0; l];
                spool.read_exact(&mut pt)?;
                let aad = crypto::chunk_aad(&self.header.container_id, id, i, i + 1 == n);
                let ct = crypto::crypt(&key, &crypto::chunk_nonce(i), &pt, &aad, true)?;
                self.file.write_all(&ct)?
            }
        } else {
            let mut b = vec![0; CHUNK_SIZE];
            loop {
                let n = spool.read(&mut b)?;
                if n == 0 {
                    break;
                }
                self.file.write_all(&b[..n])?
            }
        }
        Ok(())
    }
    pub fn finish(mut self, package_info: Value) -> Result<u64> {
        let mut runtime = self
            .entries
            .iter()
            .filter(|e| e.layer == "runtime")
            .collect::<Vec<_>>();
        runtime.sort_by(|a, b| a.url.cmp(&b.url));
        let mut records = Vec::new();
        for e in runtime {
            let sha = &self.blobs[e.blob_id as usize].sha256;
            records.push(format!("{},{}", e.url, sha))
        }
        let rt_sha = format!("{:x}", Sha256::digest(records.join("\n").as_bytes()));
        let mut pkg = package_info.as_object().cloned().unwrap_or_default();
        let mut rt = pkg
            .get("runtime")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        rt.insert("embedded".into(), json!(true));
        rt.insert("sha256".into(), json!(rt_sha));
        pkg.insert("runtime".into(), Value::Object(rt));
        let ix = NspIndex {
            package: PackageMeta(Value::Object(pkg)),
            blobs: self.blobs,
            entries: self.entries,
        };
        let json = ix.to_bytes()?;
        let compressed =
            zstd::bulk::compress(&json, 0).map_err(|e| NspError::Compression(e.to_string()))?;
        if compressed.len() as u64 > MAX_INDEX_LEN {
            return Err(NspError::InvalidContainer("index exceeds 64 MiB".into()));
        }
        if self.padded {
            let pos = self.file.stream_position()?;
            let aligned = pos.div_ceil(PADDED_ALIGNMENT) * PADDED_ALIGNMENT;
            let mut left = aligned - pos;
            let mut pad = [0u8; 4096];
            while left > 0 {
                let n = left.min(pad.len() as u64) as usize;
                getrandom::fill(&mut pad[..n])
                    .map_err(|e| NspError::InvalidContainer(format!("random source: {e}")))?;
                self.file.write_all(&pad[..n])?;
                left -= n as u64
            }
        }
        let index_offset = self.file.stream_position()?;
        if let Some(dek) = &self.dek {
            let pass = self.pass.as_ref().unwrap();
            let (_slot, slot_bytes) = make_slot(dek, &self.header, pass, self.m, self.t, self.p)?;
            let index_salt = random32()?;
            let index_len = compressed.len() as u64 + 16;
            let slots_offset = index_offset + index_len;
            let footer = Footer::new(
                index_offset,
                index_len,
                slots_offset,
                slot_bytes.len() as u32,
                self.header.flags,
                index_salt,
            );
            let key = crypto::index_key(dek, &self.header.container_id, &index_salt)?;
            let mut aad = Vec::with_capacity(104);
            aad.extend_from_slice(&self.header.raw);
            aad.extend_from_slice(&footer.raw);
            let enc = crypto::crypt(&key, &[0; 12], &compressed, &aad, true)?;
            self.file.write_all(&enc)?;
            self.file.write_all(&slot_bytes)?;
            self.file.write_all(&footer.raw)?;
        } else {
            let len = compressed.len() as u64;
            let hash = sha256(&compressed);
            let footer = Footer::new(index_offset, len, 0, 0, self.header.flags, hash);
            self.file.write_all(&compressed)?;
            self.file.write_all(&footer.raw)?
        }
        self.file.flush()?;
        self.file.sync_all()?;
        let total = self.file.metadata()?.len();
        drop(self.file);
        #[cfg(unix)]
        if self.header.flags & FLAG_SEALED != 0 {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&self.tmp, &self.target)?;
        if let Some(parent) = self.target.parent()
            && let Ok(d) = File::open(parent)
        {
            let _ = d.sync_all();
        }
        Ok(total)
    }
}
fn write_sealed_chunk(
    file: &mut File,
    key: &[u8; 32],
    container_id: &[u8; 16],
    blob_id: u64,
    chunk_index: u64,
    plaintext: &[u8],
    is_last: bool,
) -> Result<()> {
    let aad = crypto::chunk_aad(container_id, blob_id, chunk_index, is_last);
    let ciphertext = crypto::crypt(
        key,
        &crypto::chunk_nonce(chunk_index),
        plaintext,
        &aad,
        true,
    )?;
    file.write_all(&ciphertext)?;
    Ok(())
}
fn should_compress(m: &str) -> bool {
    let m = m
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    [
        "text/",
        "application/json",
        "application/javascript",
        "image/svg+xml",
    ]
    .iter()
    .any(|p| m.starts_with(p))
}
fn read_all(f: &mut File, len: u64) -> Result<Vec<u8>> {
    let n = usize::try_from(len)
        .map_err(|_| NspError::InvalidContainer("resource too large to compress".into()))?;
    let mut v = vec![0; n];
    f.seek(SeekFrom::Start(0))?;
    f.read_exact(&mut v)?;
    Ok(v)
}
fn random32() -> Result<[u8; 32]> {
    let mut x = [0; 32];
    getrandom::fill(&mut x)
        .map_err(|e| NspError::InvalidContainer(format!("random source: {e}")))?;
    Ok(x)
}
fn make_slot(
    dek: &[u8; 32],
    header: &Header,
    pass: &str,
    m: u32,
    t: u32,
    p: u32,
) -> Result<(KeySlot, Vec<u8>)> {
    let mut salt = [0; 16];
    let mut nonce = [0; 12];
    getrandom::fill(&mut salt).map_err(|e| NspError::InvalidContainer(e.to_string()))?;
    getrandom::fill(&mut nonce).map_err(|e| NspError::InvalidContainer(e.to_string()))?;
    let s = KeySlot {
        nfc_marked: true,
        m_cost_kib: m,
        t_cost: t,
        p_cost: p,
        salt,
        nonce,
        wrapped_dek: [0; 48],
    };
    let kek = crypto::derive_kek(pass, &s)?;
    let aad = crypto::slot_aad(header, &s);
    let cipher = ChaCha20Poly1305::new((&*kek).into());
    let wrapped = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            chacha20poly1305::aead::Payload {
                msg: dek,
                aad: &aad,
            },
        )
        .map_err(|_| NspError::AuthFailed)?;
    let slot = KeySlot {
        wrapped_dek: wrapped
            .as_slice()
            .try_into()
            .map_err(|_| NspError::AuthFailed)?,
        ..s
    };
    let enc = |b: &[u8]| URL_SAFE_NO_PAD.encode(b);
    let value = json!({"version":1,"slots":[{"slot_id":0,"type":"argon2id","pass_norm":"nfc","kdf":{"version":19,"m_cost_kib":m,"t_cost":t,"p_cost":p},"salt_b64":enc(&salt),"nonce_b64":enc(&nonce),"wrapped_dek_b64":enc(&slot.wrapped_dek)}]});
    Ok((slot, serde_json::to_vec(&value)?))
}

pub fn rekey_nsp2(
    path: impl AsRef<Path>,
    old_passphrase: &str,
    new_passphrase: &str,
) -> Result<u64> {
    let path = path.as_ref();
    let mut src = File::open(path)?;
    let size = src.metadata()?.len();
    if size < (HEADER_SIZE + FOOTER_SIZE) as u64 {
        return Err(NspError::InvalidContainer("file too short".into()));
    }
    let mut h = [0; HEADER_SIZE];
    src.read_exact(&mut h)?;
    let header = Header::parse(h)?;
    if header.flags & FLAG_SEALED == 0 {
        return Err(NspError::InvalidContainer(
            "cannot rekey unsealed container".into(),
        ));
    }
    let mut fr = [0; FOOTER_SIZE];
    src.seek(SeekFrom::Start(size - FOOTER_SIZE as u64))?;
    src.read_exact(&mut fr)?;
    let footer = Footer::parse(fr)?;
    if footer.flags != header.flags {
        return Err(NspError::FlagsMismatch);
    }
    if footer.index_len > MAX_INDEX_LEN
        || footer.keyslots_len > 64 * 1024
        || footer.index_offset + footer.index_len != footer.keyslots_offset
        || footer.keyslots_offset + footer.keyslots_len as u64 != size - FOOTER_SIZE as u64
    {
        return Err(NspError::InvalidContainer("invalid sealed layout".into()));
    }
    src.seek(SeekFrom::Start(footer.keyslots_offset))?;
    let mut sb = vec![0; footer.keyslots_len as usize];
    src.read_exact(&mut sb)?;
    let slots = crypto::KeySlots::parse(&sb)?;
    let dek = crypto::unwrap_dek(&slots, &header, old_passphrase)?;
    src.seek(SeekFrom::Start(footer.index_offset))?;
    let mut enc = vec![0; footer.index_len as usize];
    src.read_exact(&mut enc)?;
    let oldkey = crypto::index_key(&dek, &header.container_id, &footer.index_hash_or_salt)?;
    let mut aad = Vec::with_capacity(104);
    aad.extend_from_slice(&header.raw);
    aad.extend_from_slice(&footer.raw);
    let compressed = crypto::crypt(&oldkey, &[0; 12], &enc, &aad, false)?;
    let slot = slots.0.first().unwrap();
    let (_, newslots) = make_slot(
        &dek,
        &header,
        new_passphrase,
        slot.m_cost_kib,
        slot.t_cost,
        slot.p_cost,
    )?;
    let salt = random32()?;
    let nlen = compressed.len() as u64 + 16;
    let no = footer.index_offset + nlen;
    let nf = Footer::new(
        footer.index_offset,
        nlen,
        no,
        newslots.len() as u32,
        header.flags,
        salt,
    );
    let nk = crypto::index_key(&dek, &header.container_id, &salt)?;
    let mut na = Vec::with_capacity(104);
    na.extend_from_slice(&header.raw);
    na.extend_from_slice(&nf.raw);
    let newenc = crypto::crypt(&nk, &[0; 12], &compressed, &na, true)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut dst = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&tmp)?;
    src.seek(SeekFrom::Start(0))?;
    let mut remain = footer.index_offset;
    let mut b = [0; CHUNK_SIZE];
    while remain > 0 {
        let n = remain.min(CHUNK_SIZE as u64) as usize;
        src.read_exact(&mut b[..n])?;
        dst.write_all(&b[..n])?;
        remain -= n as u64
    }
    dst.write_all(&newenc)?;
    dst.write_all(&newslots)?;
    dst.write_all(&nf.raw)?;
    dst.flush()?;
    dst.sync_all()?;
    let total = dst.metadata()?.len();
    drop(dst);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, path)?;
    if let Some(p) = path.parent()
        && let Ok(d) = File::open(p)
    {
        let _ = d.sync_all();
    }
    Ok(total)
}
