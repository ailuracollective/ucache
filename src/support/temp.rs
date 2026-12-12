//! Scratch directories/files that clean themselves up on drop, even
//! when an operation fails halfway (no partial state left behind).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Process-unique suffix for test fixtures. Tests run as threads in
/// one process, so pid+nanos alone can collide on coarse clocks
/// (observed on macOS); the atomic counter makes it unconditional.
#[cfg(test)]
pub fn unique_test_suffix() -> String {
    unique_suffix()
}

fn unique_suffix() -> String {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}-{n}", std::process::id())
}

/// A temporary directory removed recursively when dropped.
#[derive(Debug)]
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new_in(parent: &Path, prefix: &str) -> std::io::Result<Self> {
        let path = parent.join(format!(".{prefix}-{}", unique_suffix()));
        std::fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A temporary file path removed when dropped (created on first write).
#[derive(Debug)]
pub struct TempFile {
    path: PathBuf,
}

impl TempFile {
    pub fn new_in(parent: &Path, prefix: &str, suffix: &str) -> Self {
        Self {
            path: parent.join(format!(".{prefix}-{}{suffix}", unique_suffix())),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
