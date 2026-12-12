//! tar.gz archive creation and verified extraction.
//!
//! Creation hashes every regular file for the metadata, then writes a
//! deterministic-order tar (entries were sorted during collection)
//! with permissions preserved. Extraction verifies everything before
//! touching destinations: path safety, gzip integrity, the embedded
//! meta, and a SHA-256 per file — into a staging directory the caller
//! installs from only after [`verify_and_extract`] succeeds, so a
//! corrupt archive never leaves partial restores behind.

use super::error::{CacheError, Result};
use super::meta::{CacheMeta, META_NAME};
use super::paths::{is_safe_archive_path, resolve_declared, CollectedEntry, EntryKind};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

/// Result of writing an archive file.
#[derive(Debug, Clone)]
pub struct ArchiveInfo {
    pub bytes: u64,
    pub sha256: String,
}

fn corrupt(message: impl Into<String>) -> CacheError {
    CacheError::operational(format!("corrupt cache archive: {}", message.into()))
}

fn hash_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)
        .map_err(|e| CacheError::operational(format!("cannot read {}: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| CacheError::operational(format!("cannot read {}: {e}", path.display())))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// SHA-256 hex of a whole file (used for archive-level verification).
pub fn sha256_file(path: &Path) -> Result<String> {
    hash_file(path)
}

struct HashWriter<W: Write> {
    inner: W,
    hasher: Sha256,
    bytes: u64,
}

impl<W: Write> Write for HashWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.bytes += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn header_for(entry: &CollectedEntry) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_mode(entry.mode);
    header.set_mtime(entry.mtime);
    header.set_entry_type(match entry.kind {
        EntryKind::File => tar::EntryType::Regular,
        EntryKind::Dir => tar::EntryType::Directory,
        EntryKind::Symlink => tar::EntryType::Symlink,
    });
    header.set_size(if entry.kind == EntryKind::File {
        entry.size
    } else {
        0
    });
    header
}

/// Write `entries` plus `meta` (with per-file hashes filled in) as a
/// gzipped tar at `dest`. Returns archive info and the final meta.
pub fn create_archive(
    entries: &[CollectedEntry],
    mut meta: CacheMeta,
    dest: &Path,
) -> Result<(ArchiveInfo, CacheMeta)> {
    for entry in entries {
        if entry.kind == EntryKind::File {
            let digest = hash_file(&entry.source)?;
            meta.file_hashes.insert(entry.archive_name.clone(), digest);
        }
    }

    let file = fs::File::create(dest).map_err(|e| {
        CacheError::operational(format!("cannot create archive {}: {e}", dest.display()))
    })?;
    let counting = HashWriter {
        inner: file,
        hasher: Sha256::new(),
        bytes: 0,
    };
    let gz = GzEncoder::new(counting, Compression::default());
    let mut builder = tar::Builder::new(gz);

    let meta_json = serde_json::to_string(&meta)
        .map_err(|e| CacheError::operational(format!("cannot serialize cache metadata: {e}")))?;
    let mut meta_header = tar::Header::new_gnu();
    meta_header.set_mode(0o644);
    meta_header.set_mtime(meta.created_unix);
    meta_header.set_size(meta_json.len() as u64);
    meta_header.set_entry_type(tar::EntryType::Regular);
    builder
        .append_data(&mut meta_header, META_NAME, meta_json.as_bytes())
        .map_err(|e| CacheError::operational(format!("cannot write archive: {e}")))?;

    for entry in entries {
        let mut header = header_for(entry);
        match entry.kind {
            EntryKind::Dir => {
                builder
                    .append_data(&mut header, &entry.archive_name, io::empty())
                    .map_err(|e| CacheError::operational(format!("cannot write archive: {e}")))?;
            }
            EntryKind::Symlink => {
                let target = entry.link_target.clone().unwrap_or_default();
                header.set_link_name(&target).map_err(|e| {
                    CacheError::operational(format!(
                        "cannot store symlink {}: {e}",
                        entry.source.display()
                    ))
                })?;
                builder
                    .append_data(&mut header, &entry.archive_name, io::empty())
                    .map_err(|e| CacheError::operational(format!("cannot write archive: {e}")))?;
            }
            EntryKind::File => {
                let mut file = fs::File::open(&entry.source).map_err(|e| {
                    CacheError::operational(format!("cannot read {}: {e}", entry.source.display()))
                })?;
                builder
                    .append_data(&mut header, &entry.archive_name, &mut file)
                    .map_err(|e| CacheError::operational(format!("cannot write archive: {e}")))?;
            }
        }
    }

    let gz = builder
        .into_inner()
        .map_err(|e| CacheError::operational(format!("cannot finish archive: {e}")))?;
    let counting = gz
        .finish()
        .map_err(|e| CacheError::operational(format!("cannot finish archive: {e}")))?;
    let info = ArchiveInfo {
        bytes: counting.bytes,
        sha256: hex_lower(&counting.hasher.finalize()),
    };
    Ok((info, meta))
}

/// Read only the embedded metadata from an archive (first entry),
/// without extracting anything. Used by backends whose stored entry
/// must be materialized as a local file before verification.
pub fn read_meta(archive: &Path) -> Result<CacheMeta> {
    let file = fs::File::open(archive)
        .map_err(|e| corrupt(format!("cannot read archive {}: {e}", archive.display())))?;
    let gz = GzDecoder::new(file);
    let mut tar = tar::Archive::new(gz);
    for entry in tar
        .entries()
        .map_err(|e| corrupt(format!("cannot read archive entries: {e}")))?
    {
        let mut entry = entry.map_err(|e| corrupt(format!("cannot read archive entry: {e}")))?;
        let path = entry
            .path()
            .map_err(|e| corrupt(format!("bad entry path: {e}")))?
            .into_owned();
        if path == Path::new(META_NAME) {
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .map_err(|e| corrupt(format!("cannot read cache metadata: {e}")))?;
            return serde_json::from_str(&text)
                .map_err(|e| corrupt(format!("invalid cache metadata: {e}")));
        }
    }
    Err(corrupt("archive has no cache metadata"))
}

/// Verify and extract `archive` into `staging_dir` (must exist).
/// Returns the embedded metadata. On any failure the staging content
/// is untrusted and must be discarded by the caller.
pub fn verify_and_extract(archive: &Path, staging_dir: &Path) -> Result<CacheMeta> {
    let file = fs::File::open(archive)
        .map_err(|e| corrupt(format!("cannot read archive {}: {e}", archive.display())))?;
    let gz = GzDecoder::new(file);
    let mut tar = tar::Archive::new(gz);
    let mut meta: Option<CacheMeta> = None;

    let entries = tar
        .entries()
        .map_err(|e| corrupt(format!("cannot read archive entries: {e}")))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| corrupt(format!("cannot read archive entry: {e}")))?;
        let path = entry
            .path()
            .map_err(|e| corrupt(format!("bad entry path: {e}")))?
            .into_owned();
        if !is_safe_archive_path(&path) {
            return Err(corrupt(format!(
                "unsafe entry path in archive: {}",
                path.display()
            )));
        }
        if path == Path::new(META_NAME) {
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .map_err(|e| corrupt(format!("cannot read cache metadata: {e}")))?;
            meta = Some(
                serde_json::from_str(&text)
                    .map_err(|e| corrupt(format!("invalid cache metadata: {e}")))?,
            );
            continue;
        }
        entry
            .unpack_in(staging_dir)
            .map_err(|e| corrupt(format!("cannot extract {}: {e}", path.display())))?;
    }

    let meta = meta.ok_or_else(|| corrupt("archive has no cache metadata"))?;
    if meta.format != super::meta::META_FORMAT {
        return Err(corrupt(format!(
            "unsupported cache metadata format {}",
            meta.format
        )));
    }
    for (archive_name, expected) in &meta.file_hashes {
        let extracted = staging_dir.join(archive_name);
        let actual = hash_file(&extracted)
            .map_err(|e| corrupt(format!("extracted file {archive_name} is unreadable: {e}")))?;
        if &actual != expected {
            return Err(corrupt(format!(
                "checksum mismatch for {archive_name} (archive was corrupted or tampered)"
            )));
        }
    }
    Ok(meta)
}

/// Move extracted top-level entries into their declared destinations,
/// replacing what is there (previous version kept as a backup until
/// its replacement landed). Cross-device moves fall back to a copy.
pub fn install_extracted(meta: &CacheMeta, staging_dir: &Path, cwd: &Path) -> Result<()> {
    for (idx, entry) in meta.entries.iter().enumerate() {
        let source = staging_dir.join(&entry.archive_root);
        let dest = resolve_declared(&entry.declared_path, cwd);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                CacheError::operational(format!(
                    "cannot create parent directory {}: {e}",
                    parent.display()
                ))
            })?;
        }
        let backup = dest.with_extension(format!("ucache-backup-{}-{idx}", std::process::id()));
        let mut replaced = false;
        if dest.symlink_metadata().is_ok() {
            let _ = remove_path(&backup);
            fs::rename(&dest, &backup).map_err(|e| {
                CacheError::operational(format!(
                    "cannot set aside existing {}: {e}",
                    dest.display()
                ))
            })?;
            replaced = true;
        }
        match fs::rename(&source, &dest).or_else(|_| copy_recursive(&source, &dest)) {
            Ok(()) => {
                if replaced {
                    let _ = remove_path(&backup);
                }
            }
            Err(e) => {
                if replaced {
                    let _ = fs::rename(&backup, &dest);
                }
                return Err(CacheError::operational(format!(
                    "cannot install restored {}: {e}",
                    dest.display()
                )));
            }
        }
    }
    Ok(())
}

fn remove_path(path: &Path) -> io::Result<()> {
    let metadata = path.symlink_metadata()?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn copy_recursive(source: &Path, dest: &Path) -> io::Result<()> {
    let metadata = source.symlink_metadata()?;
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        #[cfg(unix)]
        {
            let target = fs::read_link(source)?;
            std::os::unix::fs::symlink(&target, dest)?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "cannot recreate symlink {} on this platform",
                    dest.display()
                ),
            ))
        }
    } else if file_type.is_dir() {
        fs::create_dir_all(dest)?;
        for child in fs::read_dir(source)? {
            let child = child?;
            copy_recursive(&child.path(), &dest.join(child.file_name()))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(
                dest,
                fs::Permissions::from_mode(metadata.permissions().mode()),
            );
        }
        Ok(())
    } else {
        fs::copy(source, dest)?;
        Ok(())
    }
}
