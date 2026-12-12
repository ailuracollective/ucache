//! Cache entry metadata, stored as `ucache-meta.json` inside every
//! archive (and as a sidecar next to local entries for cheap `info`).
//!
//! The meta binds an archive to the fingerprint that produced it and
//! carries a SHA-256 per stored file, so restore can verify contents
//! after extraction and refuse anything inconsistent.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// File name of the metadata entry at the archive root.
pub const META_NAME: &str = "ucache-meta.json";
/// Metadata format version written by this binary.
pub const META_FORMAT: u32 = 1;

/// One top-level declared cache path inside the archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaEntry {
    /// Archive root for this path (`entry0`, `entry1`, …).
    pub archive_root: String,
    /// Declared path as written in config/CLI (may contain `~`).
    pub declared_path: String,
    /// `file`, `dir`, or `symlink`.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheMeta {
    pub format: u32,
    /// Sanitized key namespace.
    pub key: String,
    /// SHA-256 hex fingerprint of the reference files.
    pub fingerprint: String,
    /// Full backend cache key.
    pub cache_key: String,
    /// Seconds since the Unix epoch when the archive was created.
    pub created_unix: u64,
    pub os: String,
    pub arch: String,
    /// Top-level declared paths, in declaration order.
    pub entries: Vec<MetaEntry>,
    /// Archive-relative file path → SHA-256 hex of its contents.
    pub file_hashes: BTreeMap<String, String>,
    /// Whole-archive SHA-256. Only known after the archive is written,
    /// so it is `None` inside the archive itself and `Some` in the
    /// local sidecar, where pre-extraction verification needs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_sha256: Option<String>,
}

impl CacheMeta {
    pub fn new(
        key: String,
        fingerprint: String,
        cache_key: String,
        entries: Vec<MetaEntry>,
    ) -> Self {
        Self {
            format: META_FORMAT,
            key,
            fingerprint,
            cache_key,
            created_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            entries,
            file_hashes: BTreeMap::new(),
            archive_sha256: None,
        }
    }
}
