//! Deterministic cache fingerprints (SHA-256) over reference files.
//!
//! The user explicitly declares which files determine cache validity —
//! ucache never guesses languages or package managers. Framing (v1):
//! domain prefix, key namespace, OS, arch, then per file in sorted
//! order: framed normalized path, present/missing tag, and for present
//! files the length followed by the streamed content. Declaration
//! order and duplicates therefore never change the result, while any
//! content change (or rename) does.

use super::error::{CacheError, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

const DOMAIN: &[u8] = b"ucache-fingerprint-v1\0";

/// A computed fingerprint plus everything derived from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    /// Sanitized user key/namespace.
    pub key: String,
    /// Backend entry key: `<key>-<os>-<arch>-<fingerprint>`.
    pub cache_key: String,
    /// SHA-256 hex digest.
    pub fingerprint: String,
    /// Normalized reference files, sorted and deduplicated.
    pub files: Vec<String>,
}

/// Validate/sanitize a cache key namespace: ASCII alphanumerics, `.`,
/// `_` kept; other runs collapse to one `-`; edges trimmed; max 100
/// chars. Blank keys are an error.
pub fn sanitize_key(raw: &str) -> Result<String> {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_dash = true;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' {
            out.push(ch);
            last_was_dash = false;
        } else if !last_was_dash {
            out.push('-');
            last_was_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.chars().count() > 100 {
        out = out.chars().take(100).collect();
        while out.ends_with('-') {
            out.pop();
        }
    }
    if out.is_empty() {
        return Err(CacheError::usage("cache key must not be empty"));
    }
    Ok(out)
}

/// Normalize a declared file path for hashing: trim, unify separators
/// to `/`, strip leading `./`. Never absolutized (portable hashes).
pub fn normalize_path(raw: &str) -> String {
    let mut normalized = raw.trim().replace('\\', "/");
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest.to_string();
    }
    while normalized.ends_with('/') && normalized.len() > 1 {
        normalized.pop();
    }
    normalized
}

fn update_framed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Compute the fingerprint for `key` over `files` resolved from `cwd`.
/// Missing files are a usage error unless `allow_missing` hashes their
/// absence instead.
pub fn compute_fingerprint(
    key: &str,
    files: &[String],
    cwd: &Path,
    allow_missing: bool,
) -> Result<Fingerprint> {
    let namespace = sanitize_key(key)?;
    if files.is_empty() {
        return Err(CacheError::usage(
            "at least one reference file is required (declare files in ucache.toml or pass --file)",
        ));
    }
    let mut set = BTreeSet::new();
    for raw in files {
        let normalized = normalize_path(raw);
        if normalized.is_empty() {
            return Err(CacheError::usage(
                "empty reference file path is not allowed",
            ));
        }
        set.insert(normalized);
    }
    let list: Vec<String> = set.into_iter().collect();

    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    update_framed(&mut hasher, namespace.as_bytes());
    update_framed(&mut hasher, std::env::consts::OS.as_bytes());
    update_framed(&mut hasher, std::env::consts::ARCH.as_bytes());

    let mut buffer = [0u8; 8192];
    for relative in &list {
        let full = cwd.join(relative);
        update_framed(&mut hasher, relative.as_bytes());
        match fs::metadata(&full) {
            Ok(metadata) if metadata.is_dir() => {
                return Err(CacheError::usage(format!(
                    "reference is a directory, not a file: {relative} \
                     (list the individual files that determine validity)"
                )));
            }
            Ok(metadata) if metadata.is_file() => {
                hasher.update(b"present\0");
                hasher.update(metadata.len().to_be_bytes());
                let mut file = fs::File::open(&full).map_err(|e| {
                    CacheError::usage(format!("cannot read reference file {relative}: {e}"))
                })?;
                loop {
                    let read = file.read(&mut buffer).map_err(|e| {
                        CacheError::usage(format!("cannot read reference file {relative}: {e}"))
                    })?;
                    if read == 0 {
                        break;
                    }
                    hasher.update(&buffer[..read]);
                }
            }
            Ok(_) => {
                return Err(CacheError::usage(format!(
                    "reference is not a regular file: {relative}"
                )));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !allow_missing {
                    return Err(CacheError::usage(format!(
                        "reference file not found: {relative} \
                         (declare existing files, or pass --allow-missing to hash its absence)"
                    )));
                }
                hasher.update(b"missing\0");
            }
            Err(e) => {
                return Err(CacheError::usage(format!(
                    "cannot stat reference file {relative}: {e}"
                )));
            }
        }
    }

    let fingerprint = hex_lower(&hasher.finalize());
    let cache_key = format!(
        "{namespace}-{}-{}-{fingerprint}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    Ok(Fingerprint {
        key: namespace,
        cache_key,
        fingerprint,
        files: list,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ucache-fp-test-{}",
            crate::support::temp::unique_test_suffix()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, content) in files {
            std::fs::write(dir.join(name), content).unwrap();
        }
        dir
    }

    #[test]
    fn deterministic_regardless_of_declaration_order() {
        let dir = fixture(&[("a.lock", "one\n"), ("b.lock", "two\n")]);
        let f1 =
            compute_fingerprint("deps", &["a.lock".into(), "b.lock".into()], &dir, false).unwrap();
        let f2 = compute_fingerprint(
            "deps",
            &["b.lock".into(), "a.lock".into(), "b.lock".into()],
            &dir,
            false,
        )
        .unwrap();
        assert_eq!(f1, f2);
        assert_eq!(f1.fingerprint.len(), 64);

        std::fs::write(dir.join("a.lock"), "changed\n").unwrap();
        let f3 =
            compute_fingerprint("deps", &["a.lock".into(), "b.lock".into()], &dir, false).unwrap();
        assert_ne!(f1.fingerprint, f3.fingerprint);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_files_are_explicit() {
        let dir = fixture(&[("here.lock", "x\n")]);
        let err = compute_fingerprint("k", &["gone.lock".into()], &dir, false).unwrap_err();
        assert!(err.to_string().contains("gone.lock"), "{err}");
        let allowed = compute_fingerprint("k", &["gone.lock".into()], &dir, true).unwrap();
        let present = compute_fingerprint("k", &["here.lock".into()], &dir, true).unwrap();
        assert_ne!(allowed.fingerprint, present.fingerprint);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sanitize_and_normalize() {
        assert_eq!(sanitize_key("My Deps!").unwrap(), "My-Deps");
        assert!(sanitize_key("  ").is_err());
        assert_eq!(normalize_path("./a\\b.lock"), "a/b.lock");
    }
}
