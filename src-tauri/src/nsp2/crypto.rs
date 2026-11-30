use crate::nsp2::{
    error::{NspError, Result},
    spec::{
        Header, MAX_M_COST_KIB, MAX_P_COST, MAX_T_COST, MIN_M_COST_KIB, MIN_P_COST, MIN_T_COST,
    },
};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use hkdf::Hkdf;
use sha2::Sha256;
use unicode_normalization::{UnicodeNormalization, is_nfc};
use zeroize::Zeroizing;

#[derive(Clone, Debug)]
pub struct KeySlot {
    /// `true` when the slot says it was written under the NFC rule
    /// (`"pass_norm": "nfc"`). Unmarked slots predate the rule and may have been
    /// derived from the raw typed bytes.
    pub nfc_marked: bool,
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub salt: [u8; 16],
    pub nonce: [u8; 12],
    pub wrapped_dek: [u8; 48],
}
#[derive(Clone, Debug)]
pub struct KeySlots(pub Vec<KeySlot>);
impl KeySlots {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > 64 * 1024 {
            return Err(NspError::InvalidContainer("KeySlots exceed 64 KiB".into()));
        }
        let v: serde_json::Value = serde_json::from_slice(bytes)?;
        let arr = v
            .get("slots")
            .and_then(|x| x.as_array())
            .ok_or_else(|| NspError::InvalidContainer("KeySlots.slots missing".into()))?;
        if !(1..=8).contains(&arr.len()) {
            return Err(NspError::InvalidContainer(
                "KeySlots must contain 1..=8 slots".into(),
            ));
        }
        let mut slots = Vec::with_capacity(arr.len());
        // Parse and validate every slot before any KDF invocation.
        for x in arr {
            if x.get("type").and_then(|x| x.as_str()) != Some("argon2id") {
                return Err(NspError::InvalidContainer(
                    "unsupported keyslot type".into(),
                ));
            }
            let k = x
                .get("kdf")
                .ok_or_else(|| NspError::InvalidContainer("keyslot kdf missing".into()))?;
            let num = |name: &str| {
                k.get(name)
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or(NspError::Argon2LimitExceeded)
            };
            let nfc_marked = match x.get("pass_norm") {
                None | Some(serde_json::Value::Null) => false,
                Some(serde_json::Value::String(rule)) if rule == "nfc" => true,
                // Fail closed on a rule this reader cannot reproduce.
                Some(_) => {
                    return Err(NspError::InvalidContainer(
                        "unsupported keyslot pass_norm".into(),
                    ));
                }
            };
            let version = num("version")?;
            let m = num("m_cost_kib")?;
            let t = num("t_cost")?;
            let p = num("p_cost")?;
            if version != 19
                || !(MIN_M_COST_KIB..=MAX_M_COST_KIB).contains(&m)
                || !(MIN_T_COST..=MAX_T_COST).contains(&t)
                || !(MIN_P_COST..=MAX_P_COST).contains(&p)
            {
                return Err(NspError::Argon2LimitExceeded);
            }
            let dec = |name: &str| -> Result<Vec<u8>> {
                let s = x
                    .get(name)
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| NspError::InvalidContainer(format!("keyslot {name} missing")))?;
                URL_SAFE_NO_PAD
                    .decode(s)
                    .map_err(|_| NspError::InvalidContainer(format!("invalid base64url {name}")))
            };
            let salt: [u8; 16] = dec("salt_b64")?
                .try_into()
                .map_err(|_| NspError::InvalidContainer("invalid salt length".into()))?;
            let nonce: [u8; 12] = dec("nonce_b64")?
                .try_into()
                .map_err(|_| NspError::InvalidContainer("invalid nonce length".into()))?;
            let wrapped_dek: [u8; 48] = dec("wrapped_dek_b64")?
                .try_into()
                .map_err(|_| NspError::InvalidContainer("invalid wrapped DEK length".into()))?;
            slots.push(KeySlot {
                nfc_marked,
                m_cost_kib: m,
                t_cost: t,
                p_cost: p,
                salt,
                nonce,
                wrapped_dek,
            });
        }
        Ok(Self(slots))
    }
}
pub fn slot_aad(header: &Header, s: &KeySlot) -> [u8; 82] {
    let mut a = [0; 82];
    a[..32].copy_from_slice(&header.raw);
    a[32..50].copy_from_slice(b"nsp2:slot:argon2id");
    a[50..54].copy_from_slice(&19u32.to_le_bytes());
    a[54..58].copy_from_slice(&s.m_cost_kib.to_le_bytes());
    a[58..62].copy_from_slice(&s.t_cost.to_le_bytes());
    a[62..66].copy_from_slice(&s.p_cost.to_le_bytes());
    a[66..82].copy_from_slice(&s.salt);
    a
}
/// The canonical secret NSP2 derives its KEK from: the passphrase in NFC, as
/// UTF-8. Vault unlocks with NFC too, so the phrase proven to the server and the
/// one that must open the file offline have to normalize alike.
pub fn passphrase_bytes(pass: &str) -> Zeroizing<Vec<u8>> {
    if is_nfc(pass) {
        Zeroizing::new(pass.as_bytes().to_vec())
    } else {
        Zeroizing::new(pass.nfc().collect::<String>().into_bytes())
    }
}
/// The spellings to try for one slot. A slot marked `pass_norm = "nfc"` was
/// written under the NFC rule: one candidate, one Argon2 run, whatever was typed.
/// An unmarked slot predates the rule and may have derived its KEK from the exact
/// typed bytes, so a non-NFC passphrase gets NFC first and the raw bytes second.
/// ASCII and NFC input yield a single candidate either way.
pub(crate) fn passphrase_candidates(pass: &str, nfc_marked: bool) -> Vec<Zeroizing<Vec<u8>>> {
    let canonical = passphrase_bytes(pass);
    if nfc_marked || canonical.as_slice() == pass.as_bytes() {
        vec![canonical]
    } else {
        vec![canonical, Zeroizing::new(pass.as_bytes().to_vec())]
    }
}
fn derive_kek_bytes(secret: &[u8], s: &KeySlot) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(s.m_cost_kib, s.t_cost, s.p_cost, Some(32))
        .map_err(|_| NspError::Argon2LimitExceeded)?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut k = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(secret, &s.salt, &mut *k)
        .map_err(|_| NspError::Argon2LimitExceeded)?;
    Ok(k)
}
pub fn derive_kek(pass: &str, s: &KeySlot) -> Result<Zeroizing<[u8; 32]>> {
    derive_kek_bytes(&passphrase_bytes(pass), s)
}
pub fn unwrap_dek(slots: &KeySlots, header: &Header, pass: &str) -> Result<Zeroizing<[u8; 32]>> {
    for s in &slots.0 {
        let aad = slot_aad(header, s);
        for secret in &passphrase_candidates(pass, s.nfc_marked) {
            let kek = derive_kek_bytes(secret, s)?;
            let cipher = ChaCha20Poly1305::new((&*kek).into());
            if let Ok(pt) = cipher.decrypt(
                Nonce::from_slice(&s.nonce),
                Payload {
                    msg: &s.wrapped_dek,
                    aad: &aad,
                },
            ) {
                if let Ok(key) = <[u8; 32]>::try_from(pt.as_slice()) {
                    return Ok(Zeroizing::new(key));
                }
            }
        }
    }
    Err(NspError::WrongPassphrase)
}
pub fn hkdf_key(
    dek: &[u8; 32],
    container_id: &[u8; 16],
    info: &[u8],
) -> Result<Zeroizing<[u8; 32]>> {
    let h = Hkdf::<Sha256>::new(Some(container_id), dek);
    let mut out = Zeroizing::new([0u8; 32]);
    h.expand(info, &mut *out)
        .map_err(|_| NspError::InvalidContainer("HKDF failure".into()))?;
    Ok(out)
}
pub fn index_key(dek: &[u8; 32], id: &[u8; 16], salt: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
    let mut i = b"nsp2:index:".to_vec();
    i.extend_from_slice(salt);
    hkdf_key(dek, id, &i)
}
pub fn blob_key(dek: &[u8; 32], id: &[u8; 16], blob_id: u64) -> Result<Zeroizing<[u8; 32]>> {
    let mut i = b"nsp2:blob:".to_vec();
    i.extend_from_slice(&blob_id.to_le_bytes());
    hkdf_key(dek, id, &i)
}
pub fn crypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    input: &[u8],
    aad: &[u8],
    encrypt: bool,
) -> Result<Vec<u8>> {
    let c = ChaCha20Poly1305::new(key.into());
    let p = Payload { msg: input, aad };
    let r = if encrypt {
        c.encrypt(Nonce::from_slice(nonce), p)
    } else {
        c.decrypt(Nonce::from_slice(nonce), p)
    };
    r.map_err(|_| NspError::AuthFailed)
}
pub fn chunk_nonce(i: u64) -> [u8; 12] {
    let mut n = [0; 12];
    n[4..].copy_from_slice(&i.to_le_bytes());
    n
}
pub fn chunk_aad(id: &[u8; 16], blob: u64, chunk: u64, last: bool) -> [u8; 33] {
    let mut a = [0; 33];
    a[..16].copy_from_slice(id);
    a[16..24].copy_from_slice(&blob.to_le_bytes());
    a[24..32].copy_from_slice(&chunk.to_le_bytes());
    a[32] = u8::from(last);
    a
}
