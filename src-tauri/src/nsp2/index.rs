use crate::nsp2::error::{NspError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlobMeta {
    pub id: u64,
    pub offset: u64,
    pub stored_len: u64,
    pub encoded_len: u64,
    pub raw_len: u64,
    pub compression: String,
    pub chunk_size: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EntryMeta {
    pub url: String,
    pub blob_id: u64,
    pub mime: String,
    #[serde(rename = "type")]
    pub entry_type: String,
    pub layer: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RuntimeMeta {
    #[serde(default)]
    pub embedded: bool,
    #[serde(default)]
    pub sha256: String,
}
#[derive(Clone, Debug, Default)]
pub struct PackageMeta(pub Value);
#[derive(Clone, Debug, Default)]
pub struct NspIndex {
    pub package: PackageMeta,
    pub blobs: Vec<BlobMeta>,
    pub entries: Vec<EntryMeta>,
}
impl NspIndex {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(bytes)?;
        let o = v
            .as_object()
            .ok_or_else(|| NspError::CorruptedIndex("root must be object".into()))?;
        let blobs: Vec<BlobMeta> = serde_json::from_value(
            o.get("blobs")
                .cloned()
                .ok_or_else(|| NspError::CorruptedIndex("blobs missing".into()))?,
        )?;
        let entries: Vec<EntryMeta> = serde_json::from_value(
            o.get("entries")
                .cloned()
                .ok_or_else(|| NspError::CorruptedIndex("entries missing".into()))?,
        )?;
        for b in &blobs {
            if !matches!(b.compression.as_str(), "none" | "zstd")
                || b.sha256.len() != 64
                || !b.sha256.bytes().all(|x| x.is_ascii_hexdigit())
            {
                return Err(NspError::CorruptedIndex("invalid blob metadata".into()));
            }
        }
        let mut p = o.clone();
        p.remove("blobs");
        p.remove("entries");
        Ok(Self {
            package: PackageMeta(Value::Object(p)),
            blobs,
            entries,
        })
    }
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut o = self.package.0.as_object().cloned().unwrap_or_default();
        o.insert("blobs".into(), serde_json::to_value(&self.blobs)?);
        o.insert("entries".into(), serde_json::to_value(&self.entries)?);
        Ok(serde_json::to_vec(&Value::Object(o))?)
    }
    pub fn entry(&self, url: &str) -> Result<&EntryMeta> {
        self.entries
            .iter()
            .find(|e| e.url == url)
            .ok_or_else(|| NspError::NotFound(url.into()))
    }
    /// Gateway lookup: an exact `path?query` match wins, then the clean path is
    /// tried so `?package_id=...` (and any other extra parameter) falls back to
    /// the stored resource. The fallback only ever uses the path component of
    /// the request; it never rewrites the entry's canonical spelling.
    pub fn resolve(&self, request_url: &str) -> Option<&EntryMeta> {
        if let Some(entry) = self.entries.iter().find(|e| e.url == request_url) {
            return Some(entry);
        }
        let path = request_url.split('?').next().unwrap_or(request_url);
        if path == request_url {
            return None;
        }
        self.entries.iter().find(|e| e.url == path)
    }
    pub fn blob(&self, id: u64) -> Result<&BlobMeta> {
        self.blobs
            .iter()
            .find(|b| b.id == id)
            .ok_or_else(|| NspError::CorruptedIndex("entry references missing blob".into()))
    }
    pub fn equivalent_entry(&self, url: &str) -> Option<&EntryMeta> {
        let expected = normalize_url(url)?;
        self.entries
            .iter()
            .find(|e| normalize_url(&e.url).as_deref() == Some(expected.as_str()))
    }
}

fn normalize_url(value: &str) -> Option<String> {
    let base = url::Url::parse("http://offline.invalid/").ok()?;
    let mut url = base.join(value).ok()?;
    let mut query = url
        .query_pairs()
        .filter(|(k, _)| k != "package_id" && k != "sort_by" && k != "v")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect::<Vec<_>>();
    query.sort();
    url.set_query(None);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Some(match url.query() {
        Some(q) => format!("{}?{}", url.path(), q),
        None => url.path().to_owned(),
    })
}
