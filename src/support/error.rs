//! The one error type support modules report through.
//!
//! The command layer maps the two kinds to coconsole outcomes:
//! `Usage` → `CommandError::invalid_usage` (exit 2: bad config, invalid
//! input, missing reference files) and `Operational` →
//! `CommandError::general` (exit 1: backend failures, corrupt archives).

use std::fmt;

#[derive(Debug)]
pub enum CacheError {
    /// Caller/input problem: fixable by changing flags or config.
    Usage(String),
    /// Runtime/backend problem: nothing trustworthy was stored or restored.
    Operational(String),
}

impl CacheError {
    pub fn usage(message: impl Into<String>) -> Self {
        Self::Usage(message.into())
    }

    pub fn operational(message: impl Into<String>) -> Self {
        Self::Operational(message.into())
    }
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) | Self::Operational(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for CacheError {}

pub type Result<T> = std::result::Result<T, CacheError>;
