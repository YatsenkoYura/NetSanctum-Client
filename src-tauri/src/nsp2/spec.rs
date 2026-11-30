use crate::nsp2::error::{NspError, Result};
use sha2::{Digest, Sha256};

pub const MAGIC: &[u8; 4] = b"NSP2";
pub const FOOTER_MAGIC: &[u8; 4] = b"NSP!";
pub const FORMAT_VERSION: u16 = 2;
pub const HEADER_SIZE: usize = 32;
pub const FOOTER_SIZE: usize = 72;
pub const FLAG_SEALED: u16 = 0x0001;
pub const FLAG_PADDED: u16 = 0x0002;
pub const CHUNK_SIZE: usize = 65_536;
pub const PADDED_ALIGNMENT: u64 = 262_144;
pub const MAX_INDEX_LEN: u64 = 64 * 1024 * 1024;
pub const MAX_KEYSLOTS_LEN: u32 = 64 * 1024;
pub const MIN_M_COST_KIB: u32 = 16_384;
pub const MAX_M_COST_KIB: u32 = 524_288;
pub const MIN_T_COST: u32 = 1;
pub const MAX_T_COST: u32 = 16;
pub const MIN_P_COST: u32 = 1;
pub const MAX_P_COST: u32 = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub flags: u16,
    pub container_id: [u8; 16],
    pub raw: [u8; HEADER_SIZE],
}
impl Header {
    pub fn new(flags: u16, container_id: [u8; 16]) -> Self {
        let mut raw = [0; HEADER_SIZE];
        raw[..4].copy_from_slice(MAGIC);
        raw[4..6].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        raw[6..8].copy_from_slice(&flags.to_le_bytes());
        raw[8..24].copy_from_slice(&container_id);
        Self {
            flags,
            container_id,
            raw,
        }
    }
    pub fn parse(raw: [u8; HEADER_SIZE]) -> Result<Self> {
        if &raw[..4] != MAGIC {
            return Err(NspError::InvalidMagic);
        }
        let version = u16::from_le_bytes(raw[4..6].try_into().unwrap());
        if version != FORMAT_VERSION {
            return Err(NspError::InvalidVersion(version));
        }
        if raw[24..].iter().any(|b| *b != 0) {
            return Err(NspError::InvalidContainer(
                "reserved header bytes are nonzero".into(),
            ));
        }
        Ok(Self {
            flags: u16::from_le_bytes(raw[6..8].try_into().unwrap()),
            container_id: raw[8..24].try_into().unwrap(),
            raw,
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Footer {
    pub index_offset: u64,
    pub index_len: u64,
    pub keyslots_offset: u64,
    pub keyslots_len: u32,
    pub flags: u16,
    pub format_version: u16,
    pub index_hash_or_salt: [u8; 32],
    pub raw: [u8; FOOTER_SIZE],
}
impl Footer {
    pub fn new(
        index_offset: u64,
        index_len: u64,
        keyslots_offset: u64,
        keyslots_len: u32,
        flags: u16,
        index_hash_or_salt: [u8; 32],
    ) -> Self {
        let mut raw = [0; FOOTER_SIZE];
        raw[0..8].copy_from_slice(&index_offset.to_le_bytes());
        raw[8..16].copy_from_slice(&index_len.to_le_bytes());
        raw[16..24].copy_from_slice(&keyslots_offset.to_le_bytes());
        raw[24..28].copy_from_slice(&keyslots_len.to_le_bytes());
        raw[28..30].copy_from_slice(&flags.to_le_bytes());
        raw[30..32].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        raw[32..64].copy_from_slice(&index_hash_or_salt);
        let crc = crc32fast::hash(&raw[..64]);
        raw[64..68].copy_from_slice(&crc.to_le_bytes());
        raw[68..72].copy_from_slice(FOOTER_MAGIC);
        Self {
            index_offset,
            index_len,
            keyslots_offset,
            keyslots_len,
            flags,
            format_version: FORMAT_VERSION,
            index_hash_or_salt,
            raw,
        }
    }
    pub fn parse(raw: [u8; FOOTER_SIZE]) -> Result<Self> {
        if &raw[68..72] != FOOTER_MAGIC {
            return Err(NspError::InvalidFooterMagic);
        }
        if crc32fast::hash(&raw[..64]) != u32::from_le_bytes(raw[64..68].try_into().unwrap()) {
            return Err(NspError::CrcMismatch);
        }
        let format_version = u16::from_le_bytes(raw[30..32].try_into().unwrap());
        if format_version != FORMAT_VERSION {
            return Err(NspError::InvalidVersion(format_version));
        }
        Ok(Self {
            index_offset: u64::from_le_bytes(raw[0..8].try_into().unwrap()),
            index_len: u64::from_le_bytes(raw[8..16].try_into().unwrap()),
            keyslots_offset: u64::from_le_bytes(raw[16..24].try_into().unwrap()),
            keyslots_len: u32::from_le_bytes(raw[24..28].try_into().unwrap()),
            flags: u16::from_le_bytes(raw[28..30].try_into().unwrap()),
            format_version,
            index_hash_or_salt: raw[32..64].try_into().unwrap(),
            raw,
        })
    }
}
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
