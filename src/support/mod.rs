//! Shared support used by every command: errors, declarative config,
//! fingerprinting, path walking, archives, and cache backends.
//!
//! Modules by responsibility — there is intentionally no "core":
//! `error`, `config`, `fingerprint`, `paths`, `archive`, `meta`,
//! `backends` (local + GitHub Actions).

pub mod archive;
pub mod backends;
pub mod config;
pub mod error;
pub mod fingerprint;
pub mod meta;
pub mod paths;
pub mod release;
pub mod temp;

pub use error::CacheError;
