//! `ucache checksums <dir>` — print the `checksums.txt` manifest for
//! a directory of release assets, in the exact format the action
//! entry point parses when verifying a downloaded binary.

use crate::commands::command_error;
use crate::support::release;
use coconsole::{command, Args, CommandError};
use std::path::Path;

#[derive(Args)]
pub(crate) struct ChecksumsFlags {
    #[arg(help = "Directory whose files to checksum")]
    dir: String,
}

pub use self::checksums::COMMAND;

#[command]
fn checksums(#[args] flags: ChecksumsFlags) -> Result<String, CommandError> {
    release::checksums_for_dir(Path::new(&flags.dir)).map_err(command_error)
}
