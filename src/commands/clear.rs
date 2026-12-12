//! `ucache clear` — remove locally managed cache entries. The GitHub
//! backend does not support deletion through the cache protocol
//! (entries expire under GitHub's eviction policy), so `clear` there
//! reports unsupported instead of pretending to work.

use crate::commands::{command_error, CommonFlags};
use crate::support::backends::Backend;
use coconsole::{command, Args, CommandError, CommandOutput};
use serde::Serialize;
use std::fmt;

#[derive(Args)]
pub(crate) struct ClearFlags {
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
    #[flag(help = "Remove every entry in the local cache")]
    all: bool,
}

impl ClearFlags {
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
pub(crate) struct ClearOutput {
    status: String,
    backend: String,
    key: Option<String>,
    cache_key: Option<String>,
    removed: usize,
    message: String,
}

crate::commands::impl_json_output!(ClearOutput);

impl fmt::Display for ClearOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "status: {}", self.status)?;
        writeln!(f, "backend: {}", self.backend)?;
        writeln!(f, "removed: {}", self.removed)?;
        write!(f, "message: {}", self.message)
    }
}

pub use self::clear::COMMAND;

#[command]
fn clear(#[args] flags: ClearFlags) -> Result<ClearOutput, CommandError> {
    let resolved = flags.common().load()?;
    let cwd = flags.common().cwd()?;
    let backend = Backend::from_resolved(&resolved, &cwd).map_err(command_error)?;

    if flags.all {
        let removed = backend.clear_all().map_err(command_error)?;
        return Ok(ClearOutput {
            status: "cleared".to_string(),
            backend: backend.kind().as_str().to_string(),
            key: None,
            cache_key: None,
            removed,
            message: format!("removed {removed} cache entrie(s)"),
        });
    }

    resolved.require_files().map_err(command_error)?;
    let fp = flags.common().fingerprint(&resolved, &cwd)?;
    let removed = backend.delete(&fp.cache_key).map_err(command_error)? as usize;
    Ok(ClearOutput {
        status: if removed > 0 {
            "cleared".to_string()
        } else {
            "not_found".to_string()
        },
        backend: backend.kind().as_str().to_string(),
        key: Some(fp.key),
        cache_key: Some(fp.cache_key.clone()),
        removed,
        message: if removed > 0 {
            format!(
                "removed cache entry {fp_cache_key}",
                fp_cache_key = fp.cache_key
            )
        } else {
            "no cache entry found for the current fingerprint".to_string()
        },
    })
}
