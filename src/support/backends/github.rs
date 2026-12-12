//! GitHub Actions Cache Service backend — both wire protocols the
//! runner uses (`actions/toolkit` cacheHttpClient):
//!
//! - **v1** (`_apis/artifactcache`): lookup returns 204 on miss,
//!   reserve → chunked `PATCH` uploads → commit.
//! - **v2** (Twirp JSON on the results service): `GetCacheEntryDownloadURL`
//!   returns a signed download URL (or `ok: false` on miss),
//!   `CreateCacheEntry` returns a signed upload URL for Azure Blob
//!   storage, then `FinalizeCacheEntryUpload` commits by size.
//!
//! Auth is `Authorization: Bearer $ACTIONS_RUNTIME_TOKEN`; base URLs
//! come from `$ACTIONS_CACHE_URL` / `$ACTIONS_RESULTS_URL`. Keys are
//! immutable in both: `put` never overwrites an existing entry,
//! including losing a reserve race to a concurrent job.
//!
//! All HTTP goes through the narrow [`CacheHttp`] seam so protocol
//! behavior is unit-tested with mockall-generated doubles; the only
//! production implementation is [`UreqTransport`].

use super::{SaveOutcome, StoredEntry};
use crate::support::archive::read_meta;
use crate::support::error::{CacheError, Result};
use crate::support::meta::CacheMeta;
use crate::support::temp::TempFile;
use serde::Deserialize;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

const UPLOAD_CHUNK: usize = 8 * 1024 * 1024;
/// Cap for JSON/error bodies read from the cache service.
const MAX_JSON_BODY: u64 = 64 * 1024;
/// Azure single-PUT threshold used by the toolkit's SDK path.
const SINGLE_PUT_MAX: u64 = 128 * 1024 * 1024;
const TWIRP_SERVICE: &str = "github.actions.results.api.v1.CacheService";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceVersion {
    V1,
    V2,
}

/// Minimal HTTP surface the backend needs. Kept deliberately coarse:
/// JSON endpoints return `(status, body)`, downloads stream to a file,
/// and signed uploads move a whole archive file.
#[cfg_attr(test, mockall::automock)]
pub(crate) trait CacheHttp: Send + Sync {
    fn get_json(&self, url: &str) -> Result<(u16, String)>;
    fn post_json(&self, url: &str, body: &[u8]) -> Result<(u16, String)>;
    fn patch(&self, url: &str, content_range: &str, body: &[u8]) -> Result<u16>;
    fn download(&self, url: &str, dest: &Path) -> Result<u64>;
    /// Upload `archive` to a signed Azure Blob URL (single PUT for
    /// small archives, block list for large ones).
    fn put_signed(&self, url: &str, archive: &Path) -> Result<()>;
}

struct UreqTransport {
    agent: ureq::Agent,
    bearer: String,
}

impl UreqTransport {
    fn read_limited(response: &mut ureq::http::Response<ureq::Body>) -> Result<String> {
        let reader = response.body_mut().as_reader();
        let mut text = String::new();
        reader
            .take(MAX_JSON_BODY)
            .read_to_string(&mut text)
            .map_err(|e| operational(format!("cannot read cache service response: {e}")))?;
        Ok(text)
    }

    fn ensure_success(status: u16, what: &str, body: &str) -> Result<()> {
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(operational(format!(
                "{what} failed with status {status}: {}",
                body_or_empty(body)
            )))
        }
    }
}

impl CacheHttp for UreqTransport {
    fn get_json(&self, url: &str) -> Result<(u16, String)> {
        let mut response = self
            .agent
            .get(url)
            .header("Authorization", &self.bearer)
            .header("Accept", "application/json;api-version=6.0-preview.1")
            .call()
            .map_err(|e| operational(format!("cache service request failed: {e}")))?;
        let status = response.status().as_u16();
        Ok((status, Self::read_limited(&mut response)?))
    }

    fn post_json(&self, url: &str, body: &[u8]) -> Result<(u16, String)> {
        let mut response = self
            .agent
            .post(url)
            .header("Authorization", &self.bearer)
            .header("Accept", "application/json;api-version=6.0-preview.1")
            .header("Content-Type", "application/json")
            .send(body)
            .map_err(|e| operational(format!("cache service request failed: {e}")))?;
        let status = response.status().as_u16();
        Ok((status, Self::read_limited(&mut response)?))
    }

    fn patch(&self, url: &str, content_range: &str, body: &[u8]) -> Result<u16> {
        let response = self
            .agent
            .patch(url)
            .header("Authorization", &self.bearer)
            .header("Accept", "application/json;api-version=6.0-preview.1")
            .header("Content-Type", "application/octet-stream")
            .header("Content-Range", content_range)
            .send(body)
            .map_err(|e| operational(format!("cache upload failed: {e}")))?;
        Ok(response.status().as_u16())
    }

    fn download(&self, url: &str, dest: &Path) -> Result<u64> {
        let mut request = self.agent.get(url);
        // Signed (SAS) URLs carry their own auth in the query string;
        // an Authorization header can make Azure reject them.
        if !url.contains("sig=") {
            request = request.header("Authorization", &self.bearer);
        }
        let mut response = request
            .call()
            .map_err(|e| operational(format!("cache download failed: {e}")))?;
        let status = response.status().as_u16();
        if status != 200 {
            let body = Self::read_limited(&mut response).unwrap_or_default();
            return Err(operational(format!(
                "cache download failed with status {status}: {}",
                body_or_empty(&body)
            )));
        }
        let expected_len = response
            .headers()
            .get("Content-Length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        let mut out = fs::File::create(dest).map_err(|e| {
            operational(format!(
                "cannot create download file {}: {e}",
                dest.display()
            ))
        })?;
        let mut reader = response.body_mut().as_reader();
        let written = io::copy(&mut reader, &mut out)
            .map_err(|e| operational(format!("cache download interrupted: {e}")))?;
        if let Some(expected) = expected_len {
            if written != expected {
                return Err(operational(format!(
                    "cache download truncated: got {written} of {expected} bytes"
                )));
            }
        }
        Ok(written)
    }

    fn put_signed(&self, url: &str, archive: &Path) -> Result<()> {
        let size = fs::metadata(archive)
            .map(|m| m.len())
            .map_err(|e| operational(format!("cannot stat archive {}: {e}", archive.display())))?;
        if size <= SINGLE_PUT_MAX {
            let bytes = fs::read(archive).map_err(|e| {
                operational(format!("cannot read archive {}: {e}", archive.display()))
            })?;
            let mut response = self
                .agent
                .put(url)
                .header("x-ms-blob-type", "BlockBlob")
                .header("x-ms-version", "2020-04-08")
                .header("Content-Type", "application/octet-stream")
                .send(&bytes[..])
                .map_err(|e| operational(format!("cache upload failed: {e}")))?;
            let status = response.status().as_u16();
            let body = Self::read_limited(&mut response).unwrap_or_default();
            return Self::ensure_success(status, "cache upload", &body);
        }

        // Large archives: Azure block upload (stage blocks, commit list).
        let mut file = fs::File::open(archive)
            .map_err(|e| operational(format!("cannot read archive {}: {e}", archive.display())))?;
        let separator = if url.contains('?') { '&' } else { '?' };
        let mut block_ids: Vec<String> = Vec::new();
        let mut index: u64 = 0;
        loop {
            let mut chunk = vec![0u8; UPLOAD_CHUNK];
            let read = file.read(&mut chunk).map_err(|e| {
                operational(format!("cannot read archive {}: {e}", archive.display()))
            })?;
            if read == 0 {
                break;
            }
            chunk.truncate(read);
            let block_id = base64_encode(format!("{index:06}").as_bytes());
            block_ids.push(block_id.clone());
            let block_url = format!(
                "{url}{separator}comp=block&blockid={}",
                percent_encode(&block_id)
            );
            let mut response = self
                .agent
                .put(&block_url)
                .header("x-ms-version", "2020-04-08")
                .header("Content-Type", "application/octet-stream")
                .send(&chunk[..])
                .map_err(|e| operational(format!("cache upload failed: {e}")))?;
            let status = response.status().as_u16();
            let body = Self::read_limited(&mut response).unwrap_or_default();
            Self::ensure_success(status, "cache block upload", &body)?;
            index += 1;
        }

        let xml = block_list_xml(&block_ids);
        let list_url = format!("{url}{separator}comp=blocklist");
        let mut response = self
            .agent
            .put(&list_url)
            .header("x-ms-version", "2020-04-08")
            .header("Content-Type", "application/xml")
            .send(xml.as_bytes())
            .map_err(|e| operational(format!("cache upload failed: {e}")))?;
        let status = response.status().as_u16();
        let body = Self::read_limited(&mut response).unwrap_or_default();
        Self::ensure_success(status, "cache block list commit", &body)
    }
}

pub struct GitHubBackend {
    base_url: String,
    transport: Box<dyn CacheHttp>,
    version: ServiceVersion,
}

#[derive(Debug, Deserialize)]
struct EntryResponse {
    #[serde(rename = "archiveLocation")]
    archive_location: String,
}

#[derive(Debug, Deserialize)]
struct ReserveResponse {
    #[serde(rename = "cacheId")]
    cache_id: u64,
}

#[derive(Debug, Default, Deserialize)]
struct TwirpGetResponse {
    #[serde(default)]
    ok: bool,
    // The Go twirp service emits proto field names (snake_case);
    // accept camelCase too, as the toolkit's generated client does.
    #[serde(rename = "signed_download_url", alias = "signedDownloadUrl", default)]
    signed_download_url: String,
}

#[derive(Debug, Default, Deserialize)]
struct TwirpCreateResponse {
    #[serde(default)]
    ok: bool,
    #[serde(rename = "signed_upload_url", alias = "signedUploadUrl", default)]
    signed_upload_url: String,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Default, Deserialize)]
struct TwirpFinalizeResponse {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    message: String,
}

fn operational(message: impl Into<String>) -> CacheError {
    CacheError::operational(message.into())
}

fn body_or_empty(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "(empty response body)".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Percent-encode everything outside the RFC 3986 unreserved set
/// (cache keys and versions are already in that set in practice).
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let mut buf = [0u8; 3];
        buf[..chunk.len()].copy_from_slice(chunk);
        out.push(BASE64[(buf[0] >> 2) as usize] as char);
        out.push(BASE64[(((buf[0] & 0x03) << 4) | (buf[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(((buf[1] & 0x0f) << 2) | (buf[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[(buf[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// HTTP agent with an explicit `ring` crypto provider: ureq is built
/// with `rustls-no-provider`, so no aws-lc-rs C crypto is linked into
/// release binaries (megabytes saved) and rustls never has to guess
/// a process-wide default. `ring::default_provider` is deprecated
/// upstream only because it lacks post-quantum key exchange, which
/// these endpoints do not require — the size trade-off is deliberate.
#[allow(deprecated)]
fn build_agent() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::Rustls)
                    .unversioned_rustls_crypto_provider(std::sync::Arc::new(
                        rustls::crypto::ring::default_provider(),
                    ))
                    .build(),
            )
            .build(),
    )
}

impl GitHubBackend {
    /// Build from the runner environment. Fails operationally (not a
    /// usage error) when the required variables are absent, naming them.
    pub fn from_env() -> Result<Self> {
        let v2 = std::env::var_os("ACTIONS_CACHE_SERVICE_V2")
            .is_some_and(|v| !v.is_empty() && v != "false");
        let version = if v2 {
            ServiceVersion::V2
        } else {
            ServiceVersion::V1
        };
        let url_var = match version {
            ServiceVersion::V2 => "ACTIONS_RESULTS_URL",
            ServiceVersion::V1 => "ACTIONS_CACHE_URL",
        };
        let base = std::env::var(url_var)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var("ACTIONS_RESULTS_URL").ok())
            .filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var("ACTIONS_CACHE_URL").ok())
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| {
                operational(format!(
                    "github backend requires {url_var} (and ACTIONS_RUNTIME_TOKEN) in the environment"
                ))
            })?;
        let token = std::env::var("ACTIONS_RUNTIME_TOKEN")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| {
                operational("github backend requires ACTIONS_RUNTIME_TOKEN in the environment")
            })?;
        let base_url = if base.ends_with('/') {
            base
        } else {
            format!("{base}/")
        };
        let agent = build_agent();
        Ok(Self {
            base_url,
            transport: Box::new(UreqTransport {
                agent,
                bearer: format!("Bearer {token}"),
            }),
            version,
        })
    }

    fn api_url(&self, resource: &str) -> String {
        format!("{}_apis/artifactcache/{resource}", self.base_url)
    }

    fn twirp_url(&self, method: &str) -> String {
        format!("{}twirp/{TWIRP_SERVICE}/{method}", self.base_url)
    }

    // ---- shared entry materialization ---------------------------------

    fn materialize(&self, archive_location: &str) -> Result<StoredEntry> {
        let temp = TempFile::new_in(
            &std::env::temp_dir(),
            &format!("ucache-dl-{}", std::process::id()),
            ".tar.gz",
        );
        self.transport.download(archive_location, temp.path())?;
        let meta = read_meta(temp.path())?;
        Ok(StoredEntry {
            archive_path: temp.path().to_path_buf(),
            meta,
            temp: Some(temp),
        })
    }

    pub fn get(&self, key: &str, version: &str) -> Result<Option<StoredEntry>> {
        match self.version {
            ServiceVersion::V1 => self.get_v1(key, version),
            ServiceVersion::V2 => self.get_v2(key, version),
        }
    }

    pub fn put(
        &self,
        key: &str,
        version: &str,
        archive: &Path,
        meta: &CacheMeta,
    ) -> Result<SaveOutcome> {
        if meta.cache_key != key {
            return Err(operational(format!(
                "internal mismatch: metadata key {} != cache key {key}",
                meta.cache_key
            )));
        }
        match self.version {
            ServiceVersion::V1 => self.put_v1(key, version, archive),
            ServiceVersion::V2 => self.put_v2(key, version, archive),
        }
    }

    // ---- v1 ------------------------------------------------------------

    fn get_entry_v1(&self, key: &str, version: &str) -> Result<Option<EntryResponse>> {
        let resource = format!(
            "cache?keys={}&version={}",
            percent_encode(key),
            percent_encode(version)
        );
        let (status, body) = self.transport.get_json(&self.api_url(&resource))?;
        match status {
            204 => Ok(None),
            200 => {
                let parsed: EntryResponse = serde_json::from_str(&body)
                    .map_err(|e| operational(format!("invalid cache service response: {e}")))?;
                Ok(Some(parsed))
            }
            other => Err(operational(format!(
                "cache service responded with {other} while looking up key {key}: {}",
                body_or_empty(&body)
            ))),
        }
    }

    fn get_v1(&self, key: &str, version: &str) -> Result<Option<StoredEntry>> {
        match self.get_entry_v1(key, version)? {
            Some(entry) => Ok(Some(self.materialize(&entry.archive_location)?)),
            None => Ok(None),
        }
    }

    fn reserve_v1(&self, key: &str, version: &str, size: u64) -> Result<u64> {
        let body = serde_json::json!({
            "key": key,
            "version": version,
            "cacheSize": size,
        })
        .to_string();
        let (status, text) = self
            .transport
            .post_json(&self.api_url("caches"), body.as_bytes())?;
        if status != 200 {
            return Err(operational(format!(
                "cache service refused to reserve key {key} (status {status}): {}",
                body_or_empty(&text)
            )));
        }
        let parsed: ReserveResponse = serde_json::from_str(&text)
            .map_err(|e| operational(format!("invalid reserve response: {e}")))?;
        Ok(parsed.cache_id)
    }

    fn upload_v1(&self, cache_id: u64, archive: &Path) -> Result<()> {
        let mut file = fs::File::open(archive)
            .map_err(|e| operational(format!("cannot read archive {}: {e}", archive.display())))?;
        let url = self.api_url(&format!("caches/{cache_id}"));
        let mut offset: u64 = 0;
        loop {
            let mut chunk = vec![0u8; UPLOAD_CHUNK];
            let read = file.read(&mut chunk).map_err(|e| {
                operational(format!("cannot read archive {}: {e}", archive.display()))
            })?;
            if read == 0 {
                break;
            }
            chunk.truncate(read);
            let end = offset + read as u64 - 1;
            let status = self
                .transport
                .patch(&url, &format!("bytes {offset}-{end}/*"), &chunk)?;
            if !(200..300).contains(&status) {
                return Err(operational(format!(
                    "cache upload chunk rejected with status {status}"
                )));
            }
            offset += read as u64;
        }
        Ok(())
    }

    fn commit_v1(&self, cache_id: u64, size: u64) -> Result<()> {
        let body = serde_json::json!({ "size": size }).to_string();
        let (status, text) = self.transport.post_json(
            &self.api_url(&format!("caches/{cache_id}")),
            body.as_bytes(),
        )?;
        if !(200..300).contains(&status) {
            return Err(operational(format!(
                "cache service refused to commit cache (status {status}): {}",
                body_or_empty(&text)
            )));
        }
        Ok(())
    }

    fn put_v1(&self, key: &str, version: &str, archive: &Path) -> Result<SaveOutcome> {
        if self.get_entry_v1(key, version)?.is_some() {
            return Ok(SaveOutcome::Exists);
        }
        let size = archive_size(archive)?;
        let cache_id = match self.reserve_v1(key, version, size) {
            Ok(id) => id,
            Err(e) => {
                // Lost a race with a concurrent job: the entry now
                // exists, and immutable keys make that a clean no-op.
                if self.get_entry_v1(key, version)?.is_some() {
                    return Ok(SaveOutcome::Exists);
                }
                return Err(e);
            }
        };
        self.upload_v1(cache_id, archive)?;
        self.commit_v1(cache_id, size)?;
        Ok(SaveOutcome::Saved)
    }

    // ---- v2 ------------------------------------------------------------

    fn twirp_post<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        payload: serde_json::Value,
    ) -> Result<T> {
        let body = payload.to_string();
        let (status, text) = self
            .transport
            .post_json(&self.twirp_url(method), body.as_bytes())?;
        if !(200..300).contains(&status) {
            return Err(operational(format!(
                "cache service {method} failed with status {status}: {}",
                body_or_empty(&text)
            )));
        }
        serde_json::from_str(&text)
            .map_err(|e| operational(format!("invalid {method} response: {e}")))
    }

    fn lookup_v2(&self, key: &str, version: &str) -> Result<Option<String>> {
        let response: TwirpGetResponse = self.twirp_post(
            "GetCacheEntryDownloadURL",
            serde_json::json!({ "key": key, "version": version }),
        )?;
        if response.ok && !response.signed_download_url.is_empty() {
            Ok(Some(response.signed_download_url))
        } else {
            Ok(None)
        }
    }

    fn get_v2(&self, key: &str, version: &str) -> Result<Option<StoredEntry>> {
        match self.lookup_v2(key, version)? {
            Some(location) => Ok(Some(self.materialize(&location)?)),
            None => Ok(None),
        }
    }

    fn put_v2(&self, key: &str, version: &str, archive: &Path) -> Result<SaveOutcome> {
        if self.lookup_v2(key, version)?.is_some() {
            return Ok(SaveOutcome::Exists);
        }
        let size = archive_size(archive)?;
        let created: TwirpCreateResponse = match self.twirp_post(
            "CreateCacheEntry",
            serde_json::json!({ "key": key, "version": version }),
        ) {
            Ok(created) => created,
            Err(e) => {
                // 409 already_exists: a concurrent job (or an orphaned
                // reservation from a failed earlier upload) already
                // owns this key. Lookup may still miss for an
                // unfinalized reservation, but immutable keys make
                // either case a clean no-overwrite outcome.
                let message = e.to_string();
                if message.contains("already_exists") || message.contains("status 409") {
                    return Ok(SaveOutcome::Exists);
                }
                return Err(e);
            }
        };
        if !created.ok || created.signed_upload_url.is_empty() {
            // Lost a reserve race (or the key is taken): clean no-op
            // when the entry now exists, otherwise a real failure.
            if self.lookup_v2(key, version)?.is_some() {
                return Ok(SaveOutcome::Exists);
            }
            return Err(operational(format!(
                "cache service refused to reserve key {key}: {}",
                body_or_empty(&created.message)
            )));
        }
        self.transport
            .put_signed(&created.signed_upload_url, archive)?;
        let finalized: TwirpFinalizeResponse = self.twirp_post(
            "FinalizeCacheEntryUpload",
            serde_json::json!({
                "key": key,
                "version": version,
                "size_bytes": size.to_string(),
            }),
        )?;
        if !finalized.ok {
            return Err(operational(format!(
                "cache service refused to finalize key {key}: {}",
                body_or_empty(&finalized.message)
            )));
        }
        Ok(SaveOutcome::Saved)
    }
}

/// Put Block List body: flat `<Latest>` elements, per the Azure REST
/// contract (the nested CommittedBlocks/Block/Name shape is the
/// *response* format of Get Block List and is rejected with
/// InvalidXmlDocument).
fn block_list_xml(block_ids: &[String]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><BlockList>");
    for block_id in block_ids {
        xml.push_str(&format!("<Latest>{block_id}</Latest>"));
    }
    xml.push_str("</BlockList>");
    xml
}

fn archive_size(archive: &Path) -> Result<u64> {
    fs::metadata(archive)
        .map(|m| m.len())
        .map_err(|e| operational(format!("cannot stat archive {}: {e}", archive.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::archive::create_archive;
    use crate::support::meta::MetaEntry;
    use crate::support::paths::{CollectedEntry, EntryKind};
    use mockall::predicate::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn backend(mock: MockCacheHttp) -> GitHubBackend {
        GitHubBackend {
            base_url: "http://mock/".to_string(),
            transport: Box::new(mock),
            version: ServiceVersion::V1,
        }
    }

    fn backend_v2(mock: MockCacheHttp) -> GitHubBackend {
        GitHubBackend {
            base_url: "http://mock/".to_string(),
            transport: Box::new(mock),
            version: ServiceVersion::V2,
        }
    }

    /// A real tiny archive on disk, built by the production writer.
    fn fixture_archive() -> (PathBuf, CacheMeta) {
        let dir = std::env::temp_dir().join(format!(
            "ucache-gh-unit-{}",
            crate::support::temp::unique_test_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("app.bin");
        fs::write(&src, b"binary-bytes").unwrap();
        let entry = CollectedEntry {
            source: src,
            archive_name: "entry0/app.bin".to_string(),
            kind: EntryKind::File,
            mode: 0o644,
            mtime: 0,
            size: 12,
            link_target: None,
        };
        let meta = CacheMeta::new(
            "deps".into(),
            "fp".into(),
            "deps-linux-x86_64-fp".into(),
            vec![MetaEntry {
                archive_root: "entry0".into(),
                declared_path: "target".into(),
                kind: "dir".into(),
            }],
        );
        let dest = dir.join("fixture.tar.gz");
        let (_info, final_meta) = create_archive(&[entry], meta, &dest).unwrap();
        (dest, final_meta)
    }

    #[test]
    fn agent_builds_with_ring_provider() {
        // Construction alone exercises provider selection: with no
        // aws-lc-rs in the graph, ureq must use the explicit ring
        // provider instead of panicking on a missing default.
        let _agent = build_agent();
    }

    #[test]
    fn save_reserves_uploads_and_commits() {
        let (archive, meta) = fixture_archive();
        let mut mock = MockCacheHttp::new();
        mock.expect_get_json()
            .withf(|url| url.contains("_apis/artifactcache/cache?keys=deps-"))
            .return_once(|_| Ok((204, String::new())));
        mock.expect_post_json()
            .withf(|url, body| {
                url.ends_with("_apis/artifactcache/caches")
                    && String::from_utf8_lossy(body).contains("\"cacheSize\"")
            })
            .return_once(|_, _| Ok((200, "{\"cacheId\":42}".to_string())));
        mock.expect_patch()
            .withf(|url, range, _| url.ends_with("caches/42") && range.starts_with("bytes 0-"))
            .return_once(|_, _, _| Ok(200));
        mock.expect_post_json()
            .withf(|url, body| {
                url.ends_with("caches/42") && String::from_utf8_lossy(body).contains("\"size\"")
            })
            .return_once(|_, _| Ok((200, "{}".to_string())));

        let backend = backend(mock);
        let outcome = backend
            .put("deps-linux-x86_64-fp", "v1", &archive, &meta)
            .unwrap();
        assert_eq!(outcome, SaveOutcome::Saved);
        let _ = fs::remove_dir_all(archive.parent().unwrap());
    }

    #[test]
    fn save_never_reserves_when_entry_already_exists() {
        let (archive, meta) = fixture_archive();
        let mut mock = MockCacheHttp::new();
        // No reserve/patch/commit expectations: any such call fails the test.
        mock.expect_get_json()
            .return_once(|_| Ok((200, "{\"archiveLocation\":\"http://mock/dl\"}".to_string())));
        let backend = backend(mock);
        let outcome = backend
            .put("deps-linux-x86_64-fp", "v1", &archive, &meta)
            .unwrap();
        assert_eq!(outcome, SaveOutcome::Exists);
        let _ = fs::remove_dir_all(archive.parent().unwrap());
    }

    #[test]
    fn save_lost_reserve_race_reports_exists() {
        let (archive, meta) = fixture_archive();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let mut mock = MockCacheHttp::new();
        mock.expect_get_json().returning(move |_| {
            if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok((204, String::new()))
            } else {
                Ok((200, "{\"archiveLocation\":\"http://mock/dl\"}".to_string()))
            }
        });
        mock.expect_post_json()
            .return_once(|_, _| Ok((400, "{\"message\":\"already exists\"}".to_string())));
        let backend = backend(mock);
        let outcome = backend
            .put("deps-linux-x86_64-fp", "v1", &archive, &meta)
            .unwrap();
        assert_eq!(outcome, SaveOutcome::Exists);
        let _ = fs::remove_dir_all(archive.parent().unwrap());
    }

    #[test]
    fn get_miss_never_downloads() {
        let mut mock = MockCacheHttp::new();
        mock.expect_get_json()
            .return_once(|_| Ok((204, String::new())));
        let backend = backend(mock);
        assert!(backend.get("deps-linux-x86_64-fp", "v1").unwrap().is_none());
    }

    #[test]
    fn get_downloads_archive_and_reads_meta() {
        let (archive, meta) = fixture_archive();
        let bytes = fs::read(&archive).unwrap();
        let mut mock = MockCacheHttp::new();
        mock.expect_get_json()
            .return_once(|_| Ok((200, "{\"archiveLocation\":\"http://mock/dl\"}".to_string())));
        mock.expect_download()
            .with(eq("http://mock/dl"), always())
            .returning(move |_, dest| {
                fs::write(dest, &bytes)
                    .map_err(|e| CacheError::operational(format!("mock download failed: {e}")))?;
                Ok(bytes.len() as u64)
            });
        let backend = backend(mock);
        let stored = backend
            .get("deps-linux-x86_64-fp", "v1")
            .unwrap()
            .expect("entry exists");
        assert_eq!(stored.meta, meta);
        let downloaded = stored.archive_path.clone();
        drop(stored);
        assert!(
            !downloaded.exists(),
            "temp download must be cleaned on drop"
        );
        let _ = fs::remove_dir_all(archive.parent().unwrap());
    }

    #[test]
    fn block_list_xml_is_flat_latest_elements() {
        assert_eq!(
            block_list_xml(&["AAAAAA==".to_string(), "AQAAAA==".to_string()]),
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><BlockList><Latest>AAAAAA==</Latest><Latest>AQAAAA==</Latest></BlockList>"
        );
    }

    #[test]
    fn v2_save_creates_uploads_signed_and_finalizes() {
        let (archive, meta) = fixture_archive();
        let mut mock = MockCacheHttp::new();
        mock.expect_post_json()
            .withf(|url, _| url.contains("GetCacheEntryDownloadURL"))
            .return_once(|_, _| Ok((200, "{\"ok\":false}".to_string())));
        mock.expect_post_json()
            .withf(|url, _| url.contains("CreateCacheEntry"))
            .return_once(|_, _| {
                // snake_case on the wire, exactly as the Go service sends it
                Ok((
                    200,
                    "{\"ok\":true,\"signed_upload_url\":\"http://mock/upload\"}".to_string(),
                ))
            });
        mock.expect_put_signed()
            .with(eq("http://mock/upload"), always())
            .return_once(|_, _| Ok(()));
        mock.expect_post_json()
            .withf(|url, body| {
                url.contains("FinalizeCacheEntryUpload")
                    && String::from_utf8_lossy(body).contains("\"size_bytes\"")
            })
            .return_once(|_, _| Ok((200, "{\"ok\":true,\"entry_id\":\"7\"}".to_string())));

        let backend = backend_v2(mock);
        let outcome = backend
            .put("deps-linux-x86_64-fp", "v1", &archive, &meta)
            .unwrap();
        assert_eq!(outcome, SaveOutcome::Saved);
        let _ = fs::remove_dir_all(archive.parent().unwrap());
    }

    #[test]
    fn v2_create_conflict_reports_exists_without_uploading() {
        let (archive, meta) = fixture_archive();
        let mut mock = MockCacheHttp::new();
        mock.expect_post_json()
            .withf(|url, _| url.contains("GetCacheEntryDownloadURL"))
            .return_once(|_, _| Ok((200, "{\"ok\":false}".to_string())));
        mock.expect_post_json()
            .withf(|url, _| url.contains("CreateCacheEntry"))
            .return_once(|_, _| {
                Ok((
                    409,
                    "{\"code\":\"already_exists\",\"msg\":\"cache entry with the same key, version, and scope already exists\"}"
                        .to_string(),
                ))
            });
        // No put_signed/finalize expectations: any such call fails.
        let backend = backend_v2(mock);
        let outcome = backend
            .put("deps-linux-x86_64-fp", "v1", &archive, &meta)
            .unwrap();
        assert_eq!(outcome, SaveOutcome::Exists);
        let _ = fs::remove_dir_all(archive.parent().unwrap());
    }

    #[test]
    fn v2_get_miss_is_ok_false_without_download() {
        let mut mock = MockCacheHttp::new();
        mock.expect_post_json()
            .withf(|url, _| {
                url.starts_with("http://mock/twirp/github.actions.results.api.v1.CacheService/GetCacheEntryDownloadURL")
            })
            .return_once(|_, _| Ok((200, "{\"ok\":false}".to_string())));
        let backend = backend_v2(mock);
        assert!(backend.get("deps-linux-x86_64-fp", "v1").unwrap().is_none());
    }

    #[test]
    fn v2_get_downloads_signed_url_and_reads_meta() {
        let (archive, meta) = fixture_archive();
        let bytes = fs::read(&archive).unwrap();
        let mut mock = MockCacheHttp::new();
        mock.expect_post_json()
            .withf(|url, _| url.contains("GetCacheEntryDownloadURL"))
            .return_once(|_, _| {
                Ok((
                    200,
                    "{\"ok\":true,\"matchedKey\":\"deps-linux-x86_64-fp\",\"signedDownloadUrl\":\"http://mock/dl\"}"
                        .to_string(),
                ))
            });
        mock.expect_download()
            .with(eq("http://mock/dl"), always())
            .returning(move |_, dest| {
                fs::write(dest, &bytes)
                    .map_err(|e| CacheError::operational(format!("mock download failed: {e}")))?;
                Ok(bytes.len() as u64)
            });
        let backend = backend_v2(mock);
        let stored = backend
            .get("deps-linux-x86_64-fp", "v1")
            .unwrap()
            .expect("entry exists");
        assert_eq!(stored.meta, meta);
        let _ = fs::remove_dir_all(archive.parent().unwrap());
    }
}
