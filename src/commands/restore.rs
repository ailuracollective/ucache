//! `ucache restore` — fetch the cache entry for the current
//! fingerprint and install it back to the declared paths.
//!
//! A miss is a successful outcome (`status: "miss"`, exit 0): the
//! caller then installs fresh state and runs `save`. A corrupt or
//! incompatible entry fails (exit 1) with nothing installed.

use crate::commands::{command_error, CommonFlags};
use crate::support::archive::{install_extracted, sha256_file, verify_and_extract};
use crate::support::backends::{cache_version, Backend};
use crate::support::error::CacheError;
use crate::support::temp::TempDir;
use coconsole::{command, Args, CommandError, CommandOutput};
use serde::Serialize;
use std::fmt;

// NOTE: coconsole Args groups cannot nest, so common flags are
// declared flat per command and folded into CommonFlags below.
#[derive(Args)]
pub(crate) struct RestoreFlags {
    #[flag(help = "Path to ucache.toml (default: ./ucache.toml when present)")]
    config: Option<String>,
    #[flag(help = "Named [[cache]] entry to select from the config file")]
    cache: Option<String>,
    #[flag(help = "Cache key/namespace (overrides config)")]
    key: Option<String>,
    #[flag(help = "Reference file determining cache validity; repeatable")]
    file: Vec<String>,
    #[flag(help = "Cache path: file or directory to store/restore; repeatable")]
    path: Vec<String>,
    #[flag(help = "Exclusion glob applied to cache paths; repeatable")]
    exclude: Vec<String>,
    #[flag(help = "Backend: local or github (default: auto-detect from the environment)")]
    backend: Option<String>,
    #[flag(help = "Local cache directory (local backend)")]
    cache_dir: Option<String>,
    #[flag(help = "Hash missing reference files as absent instead of failing")]
    allow_missing: bool,
}

impl RestoreFlags {
    fn common(&self) -> CommonFlags {
        CommonFlags {
            config: self.config.clone(),
            cache: self.cache.clone(),
            key: self.key.clone(),
            file: self.file.clone(),
            path: self.path.clone(),
            exclude: self.exclude.clone(),
            backend: self.backend.clone(),
            cache_dir: self.cache_dir.clone(),
            allow_missing: self.allow_missing,
        }
    }
}

#[derive(Debug, Clone, Serialize, CommandOutput)]
#[coconsole(json)]
pub(crate) struct RestoreOutput {
    status: String,
    key: String,
    cache_key: String,
    fingerprint: String,
    backend: String,
    restored_paths: Vec<String>,
    archive_bytes: u64,
    message: String,
}

crate::commands::impl_json_output!(RestoreOutput);

impl fmt::Display for RestoreOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "status: {}", self.status)?;
        writeln!(f, "cache-key: {}", self.cache_key)?;
        writeln!(f, "backend: {}", self.backend)?;
        if self.restored_paths.is_empty() {
            write!(f, "message: {}", self.message)
        } else {
            writeln!(f, "restored paths: {}", self.restored_paths.join(", "))?;
            write!(f, "message: {}", self.message)
        }
    }
}

pub use self::restore::COMMAND;

#[command]
fn restore(#[args] flags: RestoreFlags) -> Result<RestoreOutput, CommandError> {
    let resolved = flags.common().load()?;
    resolved.require_paths().map_err(command_error)?;
    let cwd = flags.common().cwd()?;
    let fp = flags.common().fingerprint(&resolved, &cwd)?;
    let backend = Backend::from_resolved(&resolved, &cwd).map_err(command_error)?;

    let base = RestoreOutput {
        status: "miss".to_string(),
        key: fp.key.clone(),
        cache_key: fp.cache_key.clone(),
        fingerprint: fp.fingerprint.clone(),
        backend: backend.kind().as_str().to_string(),
        restored_paths: Vec::new(),
        archive_bytes: 0,
        message: format!(
            "no cache entry found for key {} (nothing restored)",
            fp.cache_key
        ),
    };
    let version = cache_version();
    let Some(stored) = backend.get(&fp.cache_key, version).map_err(command_error)? else {
        return Ok(base);
    };

    if let Some(expected) = &stored.meta.archive_sha256 {
        let actual = sha256_file(&stored.archive_path).map_err(command_error)?;
        if &actual != expected {
            return Err(command_error(CacheError::operational(format!(
                "cache archive checksum mismatch (expected {expected}, got {actual}); \
                 refusing to restore"
            ))));
        }
    }

    let staging = TempDir::new_in(&cwd, "ucache-restore").map_err(|e| {
        command_error(CacheError::operational(format!(
            "cannot create restore staging directory: {e}"
        )))
    })?;
    let meta = verify_and_extract(&stored.archive_path, staging.path()).map_err(command_error)?;
    if meta.cache_key != fp.cache_key || meta.fingerprint != fp.fingerprint || meta.key != fp.key {
        return Err(command_error(CacheError::operational(
            "cache entry metadata does not match the requested fingerprint \
             (incompatible cache); refusing to restore",
        )));
    }
    install_extracted(&meta, staging.path(), &cwd).map_err(command_error)?;

    let restored_paths: Vec<String> = meta
        .entries
        .iter()
        .map(|entry| entry.declared_path.clone())
        .collect();
    let archive_bytes = std::fs::metadata(&stored.archive_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let count = restored_paths.len();
    Ok(RestoreOutput {
        status: "hit".to_string(),
        restored_paths,
        archive_bytes,
        message: format!("restored {count} path(s) from cache"),
        ..base
    })
}
