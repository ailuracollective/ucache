//! `ucache` — universal file cache CLI.
//!
//! Layout by nature (no "core" module): `commands/` holds one
//! coconsole command per file; `support/` holds the shared machinery
//! (config, fingerprint, paths, archives, backends, errors).

// The coconsole macros resolve their generated paths through the
// consumer crate root (`crate::__internal`), exactly as in the
// framework's own complex_cli example.
pub use coconsole::__internal;

mod commands;
mod support;

fn main() -> std::process::ExitCode {
    commands::run()
}
