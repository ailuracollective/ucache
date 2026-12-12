//! `ucache asset-name` — print the release asset file name for a
//! target triple (or the host when omitted). This is the single
//! tested definition of the naming convention workflows used to
//! reconstruct in shell; the action entry point mirrors the host
//! mapping because it must name the asset before downloading it.

use crate::commands::command_error;
use crate::support::release;
use coconsole::{command, Args, CommandError};

#[derive(Args)]
pub(crate) struct AssetNameFlags {
    #[flag(help = "Target triple, e.g. x86_64-unknown-linux-gnu (default: host)")]
    target: Option<String>,
}

pub use self::asset_name::COMMAND;

#[command]
fn asset_name(#[args] flags: AssetNameFlags) -> Result<String, CommandError> {
    match &flags.target {
        Some(target) => release::asset_name_for_target(target),
        None => release::asset_name_for_host(),
    }
    .map_err(command_error)
}
