//! `ucache stage-binary` — copy a built binary into place.
//!
//! With no `--source`/`--source-dir` it copies the *running* binary
//! (`current_exe`) to `--out/<exe-name>` — the pattern CI uses to
//! stage the just-built binary for the dogfood bootstrap cache.
//! With `--target` the destination is the release asset name for
//! that triple, used by the release workflow to stage cross-built
//! artifacts from a host-built helper binary. `--source-dir` finds
//! `ucache`/`ucache.exe` inside a cargo target directory, so shell
//! never has to guess the `.exe` suffix.

use crate::commands::command_error;
use crate::support::error::CacheError;
use crate::support::release;
use coconsole::{command, Args, CommandError};
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct StageBinaryFlags {
    #[flag(help = "Output directory for the staged binary")]
    out: String,
    #[flag(help = "Binary file to stage (default: the running binary)")]
    source: Option<String>,
    #[flag(help = "Directory containing the built binary (ucache or ucache.exe)")]
    source_dir: Option<String>,
    #[flag(help = "Target triple: stage under its release asset name")]
    target: Option<String>,
}

pub use self::stage_binary::COMMAND;

#[command]
fn stage_binary(#[args] flags: StageBinaryFlags) -> Result<String, CommandError> {
    if flags.source.is_some() && flags.source_dir.is_some() {
        return Err(command_error(CacheError::usage(
            "pass only one of --source or --source-dir",
        )));
    }
    let source = match (&flags.source, &flags.source_dir) {
        (Some(file), None) => PathBuf::from(file),
        (None, Some(dir)) => {
            release::find_binary_in_dir(&PathBuf::from(dir)).map_err(command_error)?
        }
        (None, None) => std::env::current_exe()
            .map_err(|e| CommandError::general(format!("cannot locate the running binary: {e}")))?,
        (Some(_), Some(_)) => PathBuf::new(), // unreachable, handled above
    };
    let dest_name = match &flags.target {
        Some(target) => release::asset_name_for_target(target).map_err(command_error)?,
        None => release::host_exe_name().to_string(),
    };
    let dest = release::stage_binary(&source, &PathBuf::from(&flags.out), &dest_name)
        .map_err(command_error)?;
    Ok(dest.display().to_string())
}
