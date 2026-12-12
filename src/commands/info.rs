//! `ucache info` — show metadata for the current cache entry, or
//! with `--all` for every locally stored entry.

use crate::commands::{command_error, CommonFlags};
use crate::support::backends::{cache_version, Backend};
use coconsole::{command, Args, CommandError, CommandOutput};
use serde::Serialize;
use std::fmt;

#[derive(Args)]
pub(crate) struct InfoFlags {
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
    #[flag(help = "List every entry in the backend instead of only the current key")]
    all: bool,
}

impl InfoFlags {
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

#[derive(Debug, Clone, Serialize)]
pub(crate) struct InfoEntry {
    key: String,
    cache_key: String,
    fingerprint: String,
    created_unix: u64,
    archive_bytes: u64,
    paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, CommandOutput)]
#[coconsole(json)]
pub(crate) struct InfoOutput {
    status: String,
    backend: String,
    name: Option<String>,
    key: Option<String>,
    cache_key: Option<String>,
    fingerprint: Option<String>,
    exists: bool,
    created_unix: Option<u64>,
    archive_bytes: Option<u64>,
    paths: Vec<String>,
    entries: Vec<InfoEntry>,
}

crate::commands::impl_json_output!(InfoOutput);

impl fmt::Display for InfoOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "status: {}", self.status)?;
        writeln!(f, "backend: {}", self.backend)?;
        if let Some(name) = &self.name {
            writeln!(f, "cache: {name}")?;
        }
        if let Some(cache_key) = &self.cache_key {
            writeln!(f, "cache-key: {cache_key}")?;
        }
        writeln!(f, "exists: {}", self.exists)?;
        if !self.entries.is_empty() {
            for entry in &self.entries {
                writeln!(
                    f,
                    "entry: key={} cache-key={} created={} bytes={}",
                    entry.key, entry.cache_key, entry.created_unix, entry.archive_bytes
                )?;
            }
        }
        if self.paths.is_empty() {
            write!(f, "paths: (none)")
        } else {
            write!(f, "paths: {}", self.paths.join(", "))
        }
    }
}

pub use self::info::COMMAND;

#[command]
fn info(#[args] flags: InfoFlags) -> Result<InfoOutput, CommandError> {
    let resolved = flags.common().load()?;
    let cwd = flags.common().cwd()?;
    let backend = Backend::from_resolved(&resolved, &cwd).map_err(command_error)?;

    if flags.all {
        let entries: Vec<InfoEntry> = backend
            .list()
            .map_err(command_error)?
            .into_iter()
            .map(|meta| InfoEntry {
                key: meta.key,
                cache_key: meta.cache_key,
                fingerprint: meta.fingerprint,
                created_unix: meta.created_unix,
                archive_bytes: 0,
                paths: meta
                    .entries
                    .iter()
                    .map(|e| e.declared_path.clone())
                    .collect(),
            })
            .collect();
        let exists = !entries.is_empty();
        return Ok(InfoOutput {
            status: if exists {
                "ok".into()
            } else {
                "not_found".into()
            },
            backend: backend.kind().as_str().to_string(),
            name: None,
            key: None,
            cache_key: None,
            fingerprint: None,
            exists,
            created_unix: None,
            archive_bytes: None,
            paths: Vec::new(),
            entries,
        });
    }

    resolved.require_files().map_err(command_error)?;
    let fp = flags.common().fingerprint(&resolved, &cwd)?;
    let version = cache_version();
    let stored = backend.get(&fp.cache_key, version).map_err(command_error)?;
    Ok(match stored {
        Some(stored) => InfoOutput {
            status: "ok".to_string(),
            backend: backend.kind().as_str().to_string(),
            name: resolved.name.clone(),
            key: Some(fp.key),
            cache_key: Some(fp.cache_key),
            fingerprint: Some(fp.fingerprint),
            exists: true,
            created_unix: Some(stored.meta.created_unix),
            archive_bytes: Some(
                std::fs::metadata(&stored.archive_path)
                    .map(|m| m.len())
                    .unwrap_or(0),
            ),
            paths: stored
                .meta
                .entries
                .iter()
                .map(|e| e.declared_path.clone())
                .collect(),
            entries: Vec::new(),
        },
        None => InfoOutput {
            status: "not_found".to_string(),
            backend: backend.kind().as_str().to_string(),
            name: resolved.name.clone(),
            key: Some(fp.key),
            cache_key: Some(fp.cache_key),
            fingerprint: Some(fp.fingerprint),
            exists: false,
            created_unix: None,
            archive_bytes: None,
            paths: resolved.paths.clone(),
            entries: Vec::new(),
        },
    })
}
