//! Coconsole command surface: one module per command, composed here.
//!
//! Handlers stay thin: they resolve config, call `support`, and map
//! outcomes to output structs / exit codes.

/// Implement coconsole's `NativeValue` seam for a JSON-capable
/// `CommandOutput` struct (the framework's documented extension point
/// for custom outputs; see its machine-output tests).
macro_rules! impl_json_output {
    ($name:ty) => {
        impl coconsole::__internal::NativeValue for $name {
            fn preserved_value(self) -> coconsole::__internal::PreservedNative {
                coconsole::__internal::normalize_command_output_preserved(self)
            }
        }
    };
}
pub(crate) use impl_json_output;

pub mod asset_name;
pub mod checksums;
pub mod clear;
pub mod fingerprint;
pub mod info;
pub mod restore;
pub mod save;
pub mod stage_binary;

/// Flags every cache command accepts (config merges underneath them).
#[derive(Debug, Default, coconsole::Args)]
pub(crate) struct CommonFlags {
    #[flag(help = "Path to ucache.toml (default: ./ucache.toml when present)")]
    pub config: Option<String>,
    #[flag(help = "Named [[cache]] entry to select from the config file")]
    pub cache: Option<String>,
    #[flag(help = "Cache key/namespace (overrides config)")]
    pub key: Option<String>,
    #[flag(help = "Reference file determining cache validity; repeatable")]
    pub file: Vec<String>,
    #[flag(help = "Cache path: file or directory to store/restore; repeatable")]
    pub path: Vec<String>,
    #[flag(help = "Exclusion glob applied to cache paths; repeatable")]
    pub exclude: Vec<String>,
    #[flag(help = "Backend: local or github (default: auto-detect from the environment)")]
    pub backend: Option<String>,
    #[flag(help = "Local cache directory (local backend)")]
    pub cache_dir: Option<String>,
    #[flag(help = "Hash missing reference files as absent instead of failing")]
    pub allow_missing: bool,
}

impl CommonFlags {
    pub fn overrides(&self) -> crate::support::config::Overrides {
        crate::support::config::Overrides {
            cache: self.cache.clone(),
            key: self.key.clone(),
            files: self.file.clone(),
            paths: self.path.clone(),
            exclude: self.exclude.clone(),
            backend: self.backend.clone(),
            cache_dir: self.cache_dir.clone(),
        }
    }

    pub fn load(&self) -> Result<crate::support::config::ResolvedConfig, CommandError> {
        crate::support::config::load(self.config.as_deref(), &self.overrides())
            .map_err(command_error)
    }

    pub fn cwd(&self) -> Result<std::path::PathBuf, CommandError> {
        std::env::current_dir()
            .map_err(|e| CommandError::general(format!("cannot determine working directory: {e}")))
    }

    pub fn fingerprint(
        &self,
        resolved: &crate::support::config::ResolvedConfig,
        cwd: &std::path::Path,
    ) -> Result<crate::support::fingerprint::Fingerprint, CommandError> {
        crate::support::fingerprint::compute_fingerprint(
            &resolved.key,
            &resolved.files,
            cwd,
            self.allow_missing,
        )
        .map_err(command_error)
    }
}

use crate::support::CacheError;
use coconsole::{Application, CommandError, Commands};
use std::process::ExitCode;

/// Map a support error to a coconsole error with the right exit code:
/// usage/input problems exit 2, operational failures exit 1.
pub(crate) fn command_error(error: CacheError) -> CommandError {
    match error {
        CacheError::Usage(message) => CommandError::invalid_usage(message),
        CacheError::Operational(message) => CommandError::general(message),
    }
}

/// Compose the application and run it over process arguments.
pub fn run() -> ExitCode {
    let commands = Commands::compose(|commands| {
        commands.register(restore::COMMAND);
        commands.register(save::COMMAND);
        commands.register(clear::COMMAND);
        commands.register(info::COMMAND);
        commands.register(fingerprint::COMMAND);
        commands.register(asset_name::COMMAND);
        commands.register(stage_binary::COMMAND);
        commands.register(checksums::COMMAND);
    })
    .expect("ucache command composition is static and must not fail");

    Application::new("ucache")
        .version(env!("CARGO_PKG_VERSION"))
        .commands(commands)
        .expect("ucache application composition is static and must not fail")
        .run()
}
