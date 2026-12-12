//! Local filesystem backend.
//!
//! Layout: `<root>/<cache-key>/archive.tar.gz` + `<root>/<cache-key>/meta.json`.
//! Root resolution: `--cache-dir` / config, then `$UCACHE_CACHE_DIR`,
//! then `$XDG_CACHE_HOME/ucache`, then `~/.cache/ucache`, else
//! `./.ucache-cache`. Saves stage into a sibling temp directory and
//! rename into place; an existing entry is never overwritten.

use super::{SaveOutcome, StoredEntry};
use crate::support::error::{CacheError, Result};
use crate::support::meta::CacheMeta;
use crate::support::temp::TempDir;
use std::fs;
use std::path::{Path, PathBuf};

pub struct LocalBackend {
    root: PathBuf,
}

const ARCHIVE_NAME: &str = "archive.tar.gz";
const SIDECAR_NAME: &str = "meta.json";

impl LocalBackend {
    pub fn new(cache_dir: Option<PathBuf>, cwd: &Path) -> Self {
        let root = cache_dir
            .or_else(|| std::env::var_os("UCACHE_CACHE_DIR").map(PathBuf::from))
            .or_else(|| {
                std::env::var_os("XDG_CACHE_HOME")
                    .filter(|v| !v.is_empty())
                    .map(|v| PathBuf::from(v).join("ucache"))
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|v| PathBuf::from(v).join(".cache").join("ucache"))
            })
            .unwrap_or_else(|| PathBuf::from(".ucache-cache"));
        let root = if root.is_absolute() {
            root
        } else {
            cwd.join(root)
        };
        Self { root }
    }

    fn entry_dir(&self, cache_key: &str) -> PathBuf {
        self.root.join(cache_key)
    }

    pub fn get(&self, cache_key: &str) -> Result<Option<StoredEntry>> {
        let dir = self.entry_dir(cache_key);
        let archive_path = dir.join(ARCHIVE_NAME);
        let sidecar = dir.join(SIDECAR_NAME);
        if !archive_path.exists() || !sidecar.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(&sidecar).map_err(|e| {
            CacheError::operational(format!(
                "cannot read cache metadata {}: {e}",
                sidecar.display()
            ))
        })?;
        let meta: CacheMeta = serde_json::from_str(&text).map_err(|e| {
            CacheError::operational(format!("corrupt cache metadata {}: {e}", sidecar.display()))
        })?;
        Ok(Some(StoredEntry {
            archive_path,
            meta,
            temp: None,
        }))
    }

    pub fn put(&self, cache_key: &str, archive: &Path, meta: &CacheMeta) -> Result<SaveOutcome> {
        let entry_dir = self.entry_dir(cache_key);
        if entry_dir.exists() {
            return Ok(SaveOutcome::Exists);
        }
        fs::create_dir_all(&self.root).map_err(|e| {
            CacheError::operational(format!(
                "cannot create cache directory {}: {e}",
                self.root.display()
            ))
        })?;
        let staging = TempDir::new_in(&self.root, &format!("tmp-{cache_key}"))
            .map_err(|e| CacheError::operational(format!("cannot stage cache entry: {e}")))?;
        fs::copy(archive, staging.path().join(ARCHIVE_NAME))
            .map_err(|e| CacheError::operational(format!("cannot store cache archive: {e}")))?;
        let meta_text = serde_json::to_string_pretty(meta).map_err(|e| {
            CacheError::operational(format!("cannot serialize cache metadata: {e}"))
        })?;
        fs::write(staging.path().join(SIDECAR_NAME), meta_text)
            .map_err(|e| CacheError::operational(format!("cannot store cache metadata: {e}")))?;
        match fs::rename(staging.path(), &entry_dir) {
            Ok(()) => Ok(SaveOutcome::Saved),
            Err(_) if entry_dir.exists() => Ok(SaveOutcome::Exists),
            Err(e) => Err(CacheError::operational(format!(
                "cannot install cache entry {}: {e}",
                entry_dir.display()
            ))),
        }
    }

    pub fn delete(&self, cache_key: &str) -> Result<bool> {
        let dir = self.entry_dir(cache_key);
        if !dir.exists() {
            return Ok(false);
        }
        fs::remove_dir_all(&dir).map_err(|e| {
            CacheError::operational(format!("cannot remove cache entry {}: {e}", dir.display()))
        })?;
        Ok(true)
    }

    pub fn list(&self) -> Result<Vec<CacheMeta>> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let read = fs::read_dir(&self.root).map_err(|e| {
            CacheError::operational(format!(
                "cannot list cache directory {}: {e}",
                self.root.display()
            ))
        })?;
        for entry in read {
            let entry = entry.map_err(|e| {
                CacheError::operational(format!("cannot list cache directory: {e}"))
            })?;
            let sidecar = entry.path().join(SIDECAR_NAME);
            if let Ok(text) = fs::read_to_string(&sidecar) {
                if let Ok(meta) = serde_json::from_str::<CacheMeta>(&text) {
                    out.push(meta);
                }
            }
        }
        out.sort_by(|a, b| a.cache_key.cmp(&b.cache_key));
        Ok(out)
    }

    pub fn clear_all(&self) -> Result<usize> {
        let entries = self.list()?;
        let mut removed = 0;
        for meta in &entries {
            if self.delete(&meta.cache_key)? {
                removed += 1;
            }
        }
        Ok(removed)
    }
}
