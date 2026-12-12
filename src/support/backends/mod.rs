//! Cache storage backends. Only two exist by design: local filesystem
//! and GitHub Actions Cache Service. Selection is a plain enum
//! dispatch — no plugin architecture.

pub mod github;
pub mod local;

use super::config::{
    implicit_local_in_github_actions, in_github_actions, BackendKind, ResolvedConfig,
};
use super::error::{CacheError, Result};
use super::meta::CacheMeta;
use super::temp::TempFile;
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
        // Guard at the backend boundary (not in the config loader, so
        // a future Coconsole-native config layer inherits it for
        // free): an implicitly-detected local backend inside GitHub
        // Actions means the cache-service credentials never reached
        // this process — typically a plain `run:` step, which the
        // runner does not inject them into. Silently falling back to
        // the ephemeral runner filesystem would pretend to cache.
        if implicit_local_in_github_actions(
            resolved.backend,
            resolved.backend_explicit,
            in_github_actions(),
        ) {
            return Err(CacheError::operational(
                "running in GitHub Actions but no cache-service credentials were found \
                 (ACTIONS_CACHE_URL/ACTIONS_RESULTS_URL + ACTIONS_RUNTIME_TOKEN are only \
                 injected into action entry processes, not run: steps), so the backend \
                 fell back to local storage that does not persist across runners. Use \
                 the ailuracollective/ucache actions on hosted runners, pass \
                 --backend github with the service variables set, or pass --backend \
                 local explicitly if a cache on this runner is intended",
            ));
        }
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

/// Format version sent to backends next to the cache key.
///
/// Deliberately *not* derived from the declared path list (v1 bound
/// entries to their exact path list, so adding/removing a path
/// silently invalidated everything): the archive metadata records
/// the saved paths and restore installs exactly those, so a changed
/// path list no longer invalidates the fingerprint entry. Bump this
/// string when the archive or protocol layout changes incompatibly;
/// entries saved under older versions simply miss once and re-save.
pub fn cache_version() -> &'static str {
    "ucache-archive-v2"
}
