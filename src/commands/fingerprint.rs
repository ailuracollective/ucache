//! `ucache fingerprint` — print the cache key for the declared files.

use crate::commands::command_error;
use crate::support::config::{self, Overrides};
use crate::support::fingerprint::compute_fingerprint;
use coconsole::{command, Args, CommandError, CommandOutput};
use serde::Serialize;
use std::fmt;

#[derive(Args)]
pub(crate) struct FingerprintFlags {
    #[flag(help = "Path to ucache.toml (default: ./ucache.toml when present)")]
    config: Option<String>,
    #[flag(help = "Named [[cache]] entry to select from the config file")]
    cache: Option<String>,
    #[flag(help = "Cache key/namespace (overrides config)")]
    key: Option<String>,
    #[flag(help = "Reference file determining cache validity; repeatable")]
    file: Vec<String>,
    #[flag(help = "Hash missing reference files as absent instead of failing")]
    allow_missing: bool,
}

/// JSON-capable output: text rendering via `Display`, machine
/// rendering via serde under the framework's `--json` layer.
#[derive(Debug, Clone, Serialize, CommandOutput)]
#[coconsole(json)]
pub(crate) struct FingerprintOutput {
    status: String,
    key: String,
    cache_key: String,
    fingerprint: String,
    files: Vec<String>,
    paths: Vec<String>,
    exclude: Vec<String>,
    os: String,
    arch: String,
}

crate::commands::impl_json_output!(FingerprintOutput);

// The #[command] macro generates a private `fingerprint` module;
/// re-export its descriptor for registration in `commands::run`.
pub use self::fingerprint::COMMAND;

impl fmt::Display for FingerprintOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "fingerprint: {}", self.fingerprint)?;
        writeln!(f, "cache-key: {}", self.cache_key)?;
        writeln!(f, "key: {}", self.key)?;
        write!(f, "files: {}", self.files.join(", "))
    }
}

#[command]
fn fingerprint(#[args] flags: FingerprintFlags) -> Result<FingerprintOutput, CommandError> {
    let overrides = Overrides {
        cache: flags.cache,
        key: flags.key,
        files: flags.file,
        ..Default::default()
    };
    let resolved = config::load(flags.config.as_deref(), &overrides).map_err(command_error)?;
    resolved.require_files().map_err(command_error)?;
    let cwd = std::env::current_dir()
        .map_err(|e| CommandError::general(format!("cannot determine working directory: {e}")))?;
    let fp = compute_fingerprint(&resolved.key, &resolved.files, &cwd, flags.allow_missing)
        .map_err(command_error)?;
    Ok(FingerprintOutput {
        status: "ok".to_string(),
        key: fp.key,
        cache_key: fp.cache_key,
        fingerprint: fp.fingerprint,
        files: fp.files,
        paths: resolved.paths.clone(),
        exclude: resolved.exclude.clone(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    })
}
