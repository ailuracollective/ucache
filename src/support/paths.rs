//! Declared cache-path handling: `~` expansion, overlap validation,
//! recursive walking with exclusion patterns and symlink policy.
//!
//! Policy: symlinks are stored as symlinks and never followed;
//! directories are walked in sorted order (empty directories kept);
//! excluded files/directories are pruned before descending. All
//! failures name the offending declared path.

use super::error::{CacheError, Result};
use glob::{MatchOptions, Pattern};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

/// One filesystem entry destined for the archive.
#[derive(Debug, Clone)]
pub struct CollectedEntry {
    pub source: PathBuf,
    /// Path inside the archive (`entry0/sub/file`), `/`-separated.
    pub archive_name: String,
    pub kind: EntryKind,
    pub mode: u32,
    pub mtime: u64,
    pub size: u64,
    pub link_target: Option<PathBuf>,
}

/// Expand a leading `~` (or `~/…`) using `$HOME` (or `%USERPROFILE%`).
pub fn expand_home(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let home = || {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
    };
    if trimmed == "~" {
        home().unwrap_or_else(|| PathBuf::from(trimmed))
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        match home() {
            Some(home) => home.join(rest),
            None => PathBuf::from(trimmed),
        }
    } else {
        PathBuf::from(trimmed)
    }
}

/// Resolve a declared path against `cwd` (after `~` expansion).
pub fn resolve_declared(raw: &str, cwd: &Path) -> PathBuf {
    let expanded = expand_home(raw);
    if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    }
}

fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn mode_of(metadata: &fs::Metadata, fallback: u32) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fallback;
        metadata.permissions().mode() & 0o7777
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        fallback
    }
}

fn mtime_of(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_excluded(relative_slash: &str, patterns: &[Pattern]) -> bool {
    let options = MatchOptions {
        case_sensitive: true,
        require_literal_separator: false,
        require_literal_leading_dot: false,
    };
    patterns.iter().any(|pattern| {
        let text = pattern.as_str();
        pattern.matches_with(relative_slash, options)
            || pattern.matches_with(&format!("{relative_slash}/"), options)
            || text.strip_suffix("/**").is_some_and(|prefix| {
                relative_slash == prefix || pattern.matches_with(relative_slash, options)
            })
    })
}

/// Collect every declared cache path into archive entries, honoring
/// exclusion patterns. Declared paths must exist, be non-overlapping,
/// and are walked recursively (symlinks stored, never followed).
pub fn collect_declared_paths(
    declared: &[String],
    cwd: &Path,
    exclude: &[String],
) -> Result<Vec<CollectedEntry>> {
    let mut patterns = Vec::with_capacity(exclude.len());
    for raw in exclude {
        patterns.push(
            Pattern::new(raw)
                .map_err(|e| CacheError::usage(format!("invalid exclude pattern '{raw}': {e}")))?,
        );
    }

    let resolved: Vec<PathBuf> = declared.iter().map(|d| resolve_declared(d, cwd)).collect();
    for i in 0..resolved.len() {
        for j in (i + 1)..resolved.len() {
            let (a, b) = (&resolved[i], &resolved[j]);
            if a == b || a.starts_with(b) || b.starts_with(a) {
                return Err(CacheError::usage(format!(
                    "cache paths overlap: '{}' and '{}' (declare each path once)",
                    declared[i], declared[j]
                )));
            }
        }
    }

    let mut out = Vec::new();
    for (idx, source) in resolved.iter().enumerate() {
        let root_name = format!("entry{idx}");
        visit(source, &root_name, cwd, &patterns, &mut out).map_err(|e| match e {
            CacheError::Usage(message) => {
                CacheError::Usage(format!("{} (declared path '{}')", message, declared[idx]))
            }
            other => other,
        })?;
    }
    Ok(out)
}

fn visit(
    path: &Path,
    archive_name: &str,
    cwd: &Path,
    patterns: &[Pattern],
    out: &mut Vec<CollectedEntry>,
) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|e| {
        CacheError::usage(format!(
            "cache path does not exist or is unreadable: {}: {e}",
            path.display()
        ))
    })?;
    let file_type = metadata.file_type();
    let base = CollectedEntry {
        source: path.to_path_buf(),
        archive_name: archive_name.to_string(),
        kind: EntryKind::File,
        mode: mode_of(&metadata, 0o644),
        mtime: mtime_of(&metadata),
        size: metadata.len(),
        link_target: None,
    };

    if file_type.is_symlink() {
        let target = fs::read_link(path).map_err(|e| {
            CacheError::usage(format!("cannot read symlink {}: {e}", path.display()))
        })?;
        out.push(CollectedEntry {
            kind: EntryKind::Symlink,
            mode: 0o777,
            size: 0,
            link_target: Some(target),
            ..base
        });
        return Ok(());
    }

    if file_type.is_dir() {
        out.push(CollectedEntry {
            kind: EntryKind::Dir,
            size: 0,
            ..base
        });
        let mut children: Vec<PathBuf> = fs::read_dir(path)
            .map_err(|e| {
                CacheError::usage(format!("cannot list directory {}: {e}", path.display()))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| {
                CacheError::usage(format!("cannot list directory {}: {e}", path.display()))
            })?
            .into_iter()
            .map(|entry| entry.path())
            .collect();
        children.sort();
        for child in children {
            let relative = child
                .strip_prefix(cwd)
                .map(slash)
                .unwrap_or_else(|_| slash(&child));
            if is_excluded(&relative, patterns) {
                continue;
            }
            let name = child
                .file_name()
                .map(|n| n.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            visit(
                &child,
                &format!("{archive_name}/{name}"),
                cwd,
                patterns,
                out,
            )?;
        }
        return Ok(());
    }

    if file_type.is_file() {
        out.push(base);
        return Ok(());
    }

    Err(CacheError::usage(format!(
        "cache path entry is neither file, directory, nor symlink: {}",
        path.display()
    )))
}

/// Components of a tar entry path must stay inside the extraction root.
pub fn is_safe_archive_path(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ucache-paths-test-{}",
            crate::support::temp::unique_test_suffix()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn walks_sorted_skips_excludes_and_keeps_empty_dirs() {
        let dir = fixture();
        std::fs::create_dir_all(dir.join("target/debug/incremental")).unwrap();
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        std::fs::write(dir.join("target/app.bin"), "bin").unwrap();
        std::fs::write(dir.join("target/debug/incremental/x.o"), "obj").unwrap();
        std::fs::write(dir.join("target/debug/lib.rlib"), "lib").unwrap();

        let entries = collect_declared_paths(
            &["target".into(), "empty".into()],
            &dir,
            &["target/debug/incremental/**".into()],
        )
        .unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.archive_name.as_str()).collect();
        assert!(
            names.contains(
                &"entry0/target.debug"
                    .replace("target.debug", "target/debug")
                    .as_str()
            ) || names.contains(&"entry0/debug"),
            "{names:?}"
        );
        assert!(names.iter().any(|n| n.ends_with("app.bin")), "{names:?}");
        assert!(names.iter().any(|n| n.ends_with("lib.rlib")), "{names:?}");
        assert!(
            !names.iter().any(|n| n.contains("incremental")),
            "{names:?}"
        );
        assert!(names.contains(&"entry1"), "empty dir root kept: {names:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_missing_and_overlapping_paths() {
        let dir = fixture();
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        let missing = collect_declared_paths(&["nope".into()], &dir, &[]).unwrap_err();
        assert!(missing.to_string().contains("nope"), "{missing}");
        let overlap = collect_declared_paths(&["a".into(), "a/b".into()], &dir, &[]).unwrap_err();
        assert!(overlap.to_string().contains("overlap"), "{overlap}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_stored_not_followed() {
        let dir = fixture();
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::fs::write(dir.join("real/file.txt"), "data").unwrap();
        std::os::unix::fs::symlink("real", dir.join("linkdir")).unwrap();
        let entries = collect_declared_paths(&["linkdir".into()], &dir, &[]).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EntryKind::Symlink);
        assert_eq!(entries[0].link_target.as_deref(), Some(Path::new("real")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
