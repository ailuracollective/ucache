//! `ucache save` — archive the declared paths under the current
//! fingerprint and store them through the selected backend.
//!
//! Cache keys are immutable: if an entry already exists for this
//! fingerprint the save is a no-op reported as `status: "exists"`
//! (exit 0) — nothing is silently overwritten, and concurrent jobs
//! racing the same key do not fail.

use crate::commands::{command_error, CommonFlags};
use crate::support::archive::create_archive;
use crate::support::backends::{cache_version, Backend, SaveOutcome};
use crate::support::meta::{CacheMeta, MetaEntry};
use crate::support::paths::{collect_declared_paths, EntryKind};
use crate::support::temp::TempFile;
use coconsole::{command, Args, CommandError, CommandOutput};
use serde::Serialize;
use std::fmt;

#[derive(Args)]
pub(crate) struct SaveFlags {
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

impl SaveFlags {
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
pub(crate) struct SaveOutput {
    status: String,
    key: String,
    cache_key: String,
    fingerprint: String,
    backend: String,
    paths: Vec<String>,
    archive_bytes: u64,
    message: String,
}

crate::commands::impl_json_output!(SaveOutput);

impl fmt::Display for SaveOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "status: {}", self.status)?;
        writeln!(f, "cache-key: {}", self.cache_key)?;
        writeln!(f, "backend: {}", self.backend)?;
        writeln!(f, "paths: {}", self.paths.join(", "))?;
        write!(f, "message: {}", self.message)
    }
}

pub use self::save::COMMAND;

#[command]
fn save(#[args] flags: SaveFlags) -> Result<SaveOutput, CommandError> {
    let resolved = flags.common().load()?;
    resolved.require_paths().map_err(command_error)?;
    let cwd = flags.common().cwd()?;
    let fp = flags.common().fingerprint(&resolved, &cwd)?;
    let collected =
        collect_declared_paths(&resolved.paths, &cwd, &resolved.exclude).map_err(command_error)?;
    if collected.is_empty() {
        return Err(CommandError::invalid_usage(
            "nothing to save: every declared cache path is empty or fully excluded",
        ));
    }

    let mut meta_entries = Vec::with_capacity(resolved.paths.len());
    for (idx, declared) in resolved.paths.iter().enumerate() {
        let root = format!("entry{idx}");
        let kind = collected
            .iter()
            .find(|e| e.archive_name == root)
            .map(|e| match e.kind {
                EntryKind::File => "file",
                EntryKind::Dir => "dir",
                EntryKind::Symlink => "symlink",
            })
            .unwrap_or("dir");
        meta_entries.push(MetaEntry {
            archive_root: root,
            declared_path: declared.clone(),
            kind: kind.to_string(),
        });
    }
    let meta = CacheMeta::new(
        fp.key.clone(),
        fp.fingerprint.clone(),
        fp.cache_key.clone(),
        meta_entries,
    );

    let archive_file = TempFile::new_in(&cwd, "ucache-save", ".tar.gz");
    let (info, final_meta) =
        create_archive(&collected, meta, archive_file.path()).map_err(command_error)?;
    let mut sidecar_meta = final_meta;
    sidecar_meta.archive_sha256 = Some(info.sha256.clone());

    let backend = Backend::from_resolved(&resolved, &cwd).map_err(command_error)?;
    let version = cache_version();
    let (status, message) = match backend
        .put(&fp.cache_key, version, archive_file.path(), &sidecar_meta)
        .map_err(command_error)?
    {
        SaveOutcome::Saved => (
            "saved".to_string(),
            format!("saved {} path(s) to cache", resolved.paths.len()),
        ),
        SaveOutcome::Exists => (
            "exists".to_string(),
            format!(
                "cache entry already exists for key {}; not overwritten",
                fp.cache_key
            ),
        ),
    };

    Ok(SaveOutput {
        status,
        key: fp.key,
        cache_key: fp.cache_key,
        fingerprint: fp.fingerprint,
        backend: backend.kind().as_str().to_string(),
        paths: resolved.paths.clone(),
        archive_bytes: info.bytes,
        message,
    })
}
