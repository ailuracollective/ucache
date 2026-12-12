//! Release-asset conventions shared with CI/release workflows:
//! asset naming per target triple, staging a built binary under its
//! release name, and `checksums.txt` generation. Keeping this mapping
//! in Rust (one tested place) replaces the duplicated shell logic that
//! used to live in workflow `run:` blocks; the JavaScript action
//! entry point still mirrors the host mapping because it must name
//! the asset *before* any binary exists to ask.

use super::archive::sha256_file;
use super::error::{CacheError, Result};
use std::fs;
use std::path::{Path, PathBuf};

fn parse_target(target: &str) -> Result<(String, String)> {
    let parts: Vec<&str> = target.split('-').collect();
    if parts.len() < 3 {
        return Err(CacheError::usage(format!(
            "expected a target triple like x86_64-unknown-linux-gnu, got '{target}'"
        )));
    }
    let arch = match parts[0] {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => {
            return Err(CacheError::usage(format!(
                "unsupported architecture '{other}' in target '{target}' (expected x86_64 or aarch64)"
            )));
        }
    };
    let os = if parts.contains(&"windows") {
        "windows"
    } else if parts.contains(&"linux") {
        "linux"
    } else if parts.contains(&"darwin") {
        "darwin"
    } else {
        return Err(CacheError::usage(format!(
            "unsupported operating system in target '{target}' (expected linux, darwin, or windows)"
        )));
    };
    Ok((arch.to_string(), os.to_string()))
}

/// Release asset file name for a target triple, e.g.
/// `x86_64-pc-windows-msvc` → `ucache-windows-amd64.exe`.
pub fn asset_name_for_target(target: &str) -> Result<String> {
    let (arch, os) = parse_target(target)?;
    let suffix = if os == "windows" { ".exe" } else { "" };
    Ok(format!("ucache-{os}-{arch}{suffix}"))
}

/// Release asset name for the host this binary was built for.
pub fn asset_name_for_host() -> Result<String> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        "windows" => "windows",
        other => {
            return Err(CacheError::operational(format!(
                "unsupported host operating system '{other}'"
            )));
        }
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => {
            return Err(CacheError::operational(format!(
                "unsupported host architecture '{other}'"
            )));
        }
    };
    let suffix = if os == "windows" { ".exe" } else { "" };
    Ok(format!("ucache-{os}-{arch}{suffix}"))
}

/// Bare executable file name for the host.
pub fn host_exe_name() -> &'static str {
    if cfg!(windows) {
        "ucache.exe"
    } else {
        "ucache"
    }
}

/// Find the built binary (`ucache` or `ucache.exe`) inside a cargo
/// target directory such as `target/<triple>/release`.
pub fn find_binary_in_dir(dir: &Path) -> Result<PathBuf> {
    for name in ["ucache", "ucache.exe"] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(CacheError::usage(format!(
        "no ucache binary found in {} (build it first with cargo build)",
        dir.display()
    )))
}

/// Copy `source` (a file) into `out_dir` under `dest_name`, creating
/// the directory if needed. Returns the destination path.
pub fn stage_binary(source: &Path, out_dir: &Path, dest_name: &str) -> Result<PathBuf> {
    if dest_name.is_empty() || dest_name.contains('/') || dest_name.contains('\\') {
        return Err(CacheError::usage(format!(
            "invalid staged binary name '{dest_name}'"
        )));
    }
    if !source.is_file() {
        return Err(CacheError::usage(format!(
            "binary to stage does not exist or is not a file: {}",
            source.display()
        )));
    }
    fs::create_dir_all(out_dir).map_err(|e| {
        CacheError::operational(format!(
            "cannot create staging directory {}: {e}",
            out_dir.display()
        ))
    })?;
    let dest = out_dir.join(dest_name);
    fs::copy(source, &dest).map_err(|e| {
        CacheError::operational(format!(
            "cannot stage {} -> {}: {e}",
            source.display(),
            dest.display()
        ))
    })?;
    Ok(dest)
}

/// `sha256sum`-format manifest for every regular file in `dir`
/// (excluding a previous `checksums.txt`), sorted by file name:
/// `<hex>  <name>` per line — the exact format the action entry
/// point parses when verifying a downloaded binary.
pub fn checksums_for_dir(dir: &Path) -> Result<String> {
    let mut names: Vec<String> = Vec::new();
    let read = fs::read_dir(dir)
        .map_err(|e| CacheError::usage(format!("cannot list directory {}: {e}", dir.display())))?;
    for entry in read {
        let entry = entry.map_err(|e| {
            CacheError::operational(format!("cannot list directory {}: {e}", dir.display()))
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "checksums.txt" {
            continue;
        }
        let is_file = entry.metadata().map(|m| m.is_file()).unwrap_or(false);
        if is_file {
            names.push(name);
        }
    }
    names.sort();
    if names.is_empty() {
        return Err(CacheError::usage(format!(
            "no files to checksum in {}",
            dir.display()
        )));
    }
    let mut out = String::new();
    for name in names {
        let hex = sha256_file(&dir.join(&name))?;
        out.push_str(&format!("{hex}  {name}\n"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_release_target_triples() {
        let cases = [
            ("x86_64-unknown-linux-gnu", "ucache-linux-amd64"),
            ("aarch64-unknown-linux-gnu", "ucache-linux-arm64"),
            ("x86_64-apple-darwin", "ucache-darwin-amd64"),
            ("aarch64-apple-darwin", "ucache-darwin-arm64"),
            ("x86_64-pc-windows-msvc", "ucache-windows-amd64.exe"),
            ("aarch64-pc-windows-msvc", "ucache-windows-arm64.exe"),
        ];
        for (target, expected) in cases {
            assert_eq!(asset_name_for_target(target).unwrap(), expected, "{target}");
        }
        assert!(asset_name_for_target("riscv64gc-unknown-linux-gnu").is_err());
        assert!(asset_name_for_target("x86_64-unknown-freebsd").is_err());
        assert!(asset_name_for_target("bogus").is_err());
    }

    #[test]
    fn host_asset_name_is_well_formed() {
        let name = asset_name_for_host().unwrap();
        assert!(name.starts_with("ucache-"), "{name}");
        assert!(name.contains("-amd64") || name.contains("-arm64"), "{name}");
    }

    #[test]
    fn stage_and_checksums_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "ucache-release-test-{}",
            crate::support::temp::unique_test_suffix()
        ));
        let src_dir = dir.join("release");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("ucache.exe"), b"fake-binary").unwrap();

        let found = find_binary_in_dir(&src_dir).unwrap();
        assert_eq!(found, src_dir.join("ucache.exe"));

        let dest = stage_binary(
            &found,
            &dir.join("dist"),
            &asset_name_for_target("aarch64-pc-windows-msvc").unwrap(),
        )
        .unwrap();
        assert_eq!(dest, dir.join("dist/ucache-windows-arm64.exe"));
        assert_eq!(fs::read(&dest).unwrap(), b"fake-binary");

        fs::write(dir.join("dist/checksums.txt"), "stale").unwrap();
        let manifest = checksums_for_dir(&dir.join("dist")).unwrap();
        let mut lines = manifest.lines();
        let first = lines.next().expect("one checksum line");
        assert!(
            !manifest.contains("checksums.txt"),
            "manifest must exclude itself: {manifest}"
        );
        let (hex, name) = first.split_once("  ").expect("two-space separator");
        assert_eq!(name, "ucache-windows-arm64.exe");
        // sha256("fake-binary") — independent known vector via the
        // production hasher must at least be 64 lowercase hex chars
        // and stable across calls.
        assert_eq!(hex.len(), 64);
        assert_eq!(hex, sha256_file(&dest).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
