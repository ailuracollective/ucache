//! Cache storage backends. Only two exist by design: local filesystem
//! and GitHub Actions Cache Service. Selection is a plain enum
//! dispatch — no plugin architecture.

pub mod github;
pub mod local;

use super::config::{BackendKind, ResolvedConfig};
use super::error::{CacheError, Result};
use super::fingerprint::normalize_path;
use super::meta::CacheMeta;
use super::temp::TempFile;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// An archive plus its metadata, ready to verify and extract.
#[derive(Debug)]
pub struct StoredEntry {
    /// Local path of the archive file.
    pub archive_path: PathBuf,
    pub meta: CacheMeta,
    /// Download scratch file for remote entries (deleted on drop).
    /// Held purely as an RAII guard for the entry's lifetime.
    #[allow(dead_code)]
    pub temp: Option<TempFile>,
}

/// Outcome of a save attempt against an immutable key.
#[derive(Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    /// An entry already exists; nothing was overwritten.
    Exists,
}

pub enum Backend {
    Local(local::LocalBackend),
    Github(github::GitHubBackend),
}

impl Backend {
    pub fn from_resolved(resolved: &ResolvedConfig, cwd: &Path) -> Result<Self> {
        match resolved.backend {
            BackendKind::Local => Ok(Self::Local(local::LocalBackend::new(
                resolved.cache_dir.clone(),
                cwd,
            ))),
            BackendKind::Github => Ok(Self::Github(github::GitHubBackend::from_env()?)),
        }
    }

    pub fn kind(&self) -> BackendKind {
        match self {
            Self::Local(_) => BackendKind::Local,
            Self::Github(_) => BackendKind::Github,
        }
    }

    pub fn get(&self, cache_key: &str, version: &str) -> Result<Option<StoredEntry>> {
        match self {
            Self::Local(backend) => backend.get(cache_key),
            Self::Github(backend) => backend.get(cache_key, version),
        }
    }

    pub fn put(
        &self,
        cache_key: &str,
        version: &str,
        archive: &Path,
        meta: &CacheMeta,
    ) -> Result<SaveOutcome> {
        match self {
            Self::Local(backend) => backend.put(cache_key, archive, meta),
            Self::Github(backend) => backend.put(cache_key, version, archive, meta),
        }
    }

    pub fn delete(&self, cache_key: &str) -> Result<bool> {
        match self {
            Self::Local(backend) => backend.delete(cache_key),
            Self::Github(_) => Err(CacheError::operational(
                "clear is not supported by the github backend: entries expire under \
                 GitHub's cache eviction policy and cannot be deleted through the \
                 cache protocol",
            )),
        }
    }

    pub fn list(&self) -> Result<Vec<CacheMeta>> {
        match self {
            Self::Local(backend) => backend.list(),
            Self::Github(_) => Err(CacheError::operational(
                "listing all entries is not supported by the github backend \
                 (info works per cache key)",
            )),
        }
    }

    pub fn clear_all(&self) -> Result<usize> {
        match self {
            Self::Local(backend) => backend.clear_all(),
            Self::Github(_) => Err(CacheError::operational(
                "clear is not supported by the github backend: entries expire under \
                 GitHub's cache eviction policy and cannot be deleted through the \
                 cache protocol",
            )),
        }
    }
}

/// Version string sent to backends next to the cache key. It binds an
/// entry to the declared path list (as the GitHub protocol expects),
/// so the same key with different paths never restores. Deterministic:
/// SHA-256 over the normalized declared paths.
pub fn cache_version(declared_paths: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ucache-archive-v1\0");
    for raw in declared_paths {
        let normalized = normalize_path(raw);
        hasher.update((normalized.len() as u64).to_be_bytes());
        hasher.update(normalized.as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest.iter() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}
