//! Declarative `ucache.toml` configuration plus CLI overrides.
//!
//! ```toml
//! version = 1
//!
//! [cache]
//! key = "project-dependencies"
//! files = ["Cargo.lock", "rust-toolchain.toml"]
//! paths = ["~/.cargo/registry", "target"]
//! exclude = ["target/debug/incremental/**"]
//! ```
//!
//! Coconsole's `coconsole-config` crate is currently only a scaffold
//! with no loading API, so parsing lives here on `toml`+`serde`
//! (documented framework limitation; revisit on a coconsole bump).
//! This loader is deliberately the only place that knows TOML:
//! commands and backends consume [`ResolvedConfig`], so when
//! Coconsole grows native configuration support the loader can be
//! swapped without touching them. Unknown fields are rejected so
//! typos fail validation loudly.

use super::error::{CacheError, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Default config file name looked up in the working directory.
pub const DEFAULT_CONFIG: &str = "ucache.toml";
/// The only config format version this binary understands.
pub const SUPPORTED_VERSION: u32 = 1;

/// Where cache entries live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Local,
    Github,
}

impl BackendKind {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Ok(Self::Local),
            "github" | "github-actions" => Ok(Self::Github),
            other => Err(CacheError::usage(format!(
                "unknown backend '{other}' (expected 'local' or 'github')"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Github => "github",
        }
    }
}

/// Pick the backend from the environment: inside GitHub Actions the
/// cache service variables are present; everywhere else local storage
/// is the predictable default.
pub fn detect_backend() -> BackendKind {
    let has_url = std::env::var_os("ACTIONS_CACHE_URL").is_some()
        || std::env::var_os("ACTIONS_RESULTS_URL").is_some();
    let has_token = std::env::var_os("ACTIONS_RUNTIME_TOKEN").is_some();
    if has_url && has_token {
        BackendKind::Github
    } else {
        BackendKind::Local
    }
}

/// Whether this process is running as a GitHub Actions step
/// (`GITHUB_ACTIONS=true` is set by the runner on hosted and
/// self-hosted runners alike, including plain `run:` steps).
pub fn in_github_actions() -> bool {
    matches!(std::env::var("GITHUB_ACTIONS"), Ok(v) if v.eq_ignore_ascii_case("true"))
}

/// Guard predicate: an *implicitly* detected local backend inside
/// GitHub Actions means the cache-service credentials were not
/// injected (they never reach `run:` steps), so the cache would
/// silently live on the ephemeral runner filesystem. Explicit
/// `--backend local` (or config) stays allowed.
pub(crate) fn implicit_local_in_github_actions(
    backend: BackendKind,
    backend_explicit: bool,
    in_gha: bool,
) -> bool {
    backend == BackendKind::Local && !backend_explicit && in_gha
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheSection {
    /// Optional entry name, required when a file defines several
    /// `[[cache]]` entries; selected with `--cache <name>`.
    #[serde(default)]
    name: Option<String>,
    key: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    backend: Option<String>,
    #[serde(default)]
    cache_dir: Option<String>,
}

/// Command-line overrides merged over the config file. Empty `Vec`s
/// mean "not provided" (repeatable flags cannot express an explicit
/// empty override, which is fine: an empty file list is invalid anyway).
#[derive(Debug, Default, Clone)]
pub struct Overrides {
    /// Named `[[cache]]` entry to select from the config file.
    pub cache: Option<String>,
    pub key: Option<String>,
    pub files: Vec<String>,
    pub paths: Vec<String>,
    pub exclude: Vec<String>,
    pub backend: Option<String>,
    pub cache_dir: Option<String>,
}

/// Fully resolved, merged configuration for one invocation.
#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    /// Selected entry name (`None` for a legacy single `[cache]`).
    pub name: Option<String>,
    pub key: String,
    pub files: Vec<String>,
    pub paths: Vec<String>,
    pub exclude: Vec<String>,
    pub backend: BackendKind,
    /// Whether the backend came from an explicit flag/config value
    /// (as opposed to environment detection). Consumed at the
    /// backend boundary, not by the loader's other callers.
    pub backend_explicit: bool,
    pub cache_dir: Option<PathBuf>,
}

/// Load and merge configuration.
///
/// `config_flag` is an explicit `--config` path; without it,
/// `./ucache.toml` is used when present. Validation here is structural
/// (version, non-empty key); per-operation requirements (files/paths
/// present) are checked by [`ResolvedConfig::require_paths`] etc.
pub fn load(config_flag: Option<&str>, overrides: &Overrides) -> Result<ResolvedConfig> {
    let (path, text) = match config_flag {
        Some(given) => {
            let p = PathBuf::from(given);
            let text = std::fs::read_to_string(&p).map_err(|e| {
                CacheError::usage(format!("cannot read config file {}: {e}", p.display()))
            })?;
            (Some(p), Some(text))
        }
        None => {
            let p = PathBuf::from(DEFAULT_CONFIG);
            match std::fs::read_to_string(&p) {
                Ok(text) => (Some(p), Some(text)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, None),
                Err(e) => {
                    return Err(CacheError::usage(format!(
                        "cannot read config file {}: {e}",
                        p.display()
                    )));
                }
            }
        }
    };

    let mut sections = vec![CacheSection::default()];
    if let Some(text) = text {
        sections = parse_config(&text, path.as_deref())?;
    }
    let section = select_section(&sections, overrides.cache.as_deref(), path.as_deref())?;

    let key = overrides.key.clone().unwrap_or(section.key);
    if key.trim().is_empty() {
        return Err(CacheError::usage(
            "cache key is required: set [cache] key in ucache.toml or pass --key",
        ));
    }
    let files = if overrides.files.is_empty() {
        section.files
    } else {
        overrides.files.clone()
    };
    let paths = if overrides.paths.is_empty() {
        section.paths
    } else {
        overrides.paths.clone()
    };
    let mut exclude = section.exclude;
    exclude.extend(overrides.exclude.iter().cloned());

    let backend_explicit = overrides.backend.is_some() || section.backend.is_some();
    let backend_raw = overrides
        .backend
        .clone()
        .or(section.backend)
        .unwrap_or_else(|| detect_backend().as_str().to_string());
    let backend = BackendKind::parse(&backend_raw)?;
    let cache_dir = overrides
        .cache_dir
        .clone()
        .or(section.cache_dir)
        .map(PathBuf::from);

    Ok(ResolvedConfig {
        name: section.name.clone(),
        key,
        files,
        paths,
        exclude,
        backend,
        backend_explicit,
        cache_dir,
    })
}

fn config_where(path: Option<&Path>) -> String {
    path.map(|p| p.display().to_string())
        .unwrap_or_else(|| DEFAULT_CONFIG.to_string())
}

/// Parse config text into one section per cache entry: a legacy
/// single `[cache]` table yields one unnamed section, while
/// `[[cache]]` yields one per entry (each must be named).
fn parse_config(text: &str, path: Option<&Path>) -> Result<Vec<CacheSection>> {
    let where_ = config_where(path);
    let invalid =
        |message: String| CacheError::usage(format!("invalid config {where_}: {message}"));
    let value: toml::Value = toml::from_str(text).map_err(|e| invalid(e.to_string()))?;
    let table = value
        .as_table()
        .ok_or_else(|| invalid("top level must be a table".to_string()))?;
    for key in table.keys() {
        if key != "version" && key != "cache" {
            return Err(invalid(format!("unknown field '{key}'")));
        }
    }
    let version = table
        .get("version")
        .and_then(toml::Value::as_integer)
        .ok_or_else(|| invalid(format!("missing version (expected {SUPPORTED_VERSION})")))?;
    if version != i64::from(SUPPORTED_VERSION) {
        return Err(CacheError::usage(format!(
            "unsupported config version {version} (expected {SUPPORTED_VERSION})"
        )));
    }
    let section_from = |item: &toml::Value| -> Result<CacheSection> {
        CacheSection::deserialize(item.clone()).map_err(|e| invalid(e.to_string()))
    };
    match table.get("cache") {
        None => Ok(vec![CacheSection::default()]),
        Some(toml::Value::Table(_)) => Ok(vec![section_from(table.get("cache").unwrap())?]),
        Some(toml::Value::Array(items)) => {
            if items.is_empty() {
                return Err(invalid("cache array is empty".to_string()));
            }
            items.iter().map(section_from).collect()
        }
        Some(_) => Err(invalid(
            "cache must be a table ([cache]) or an array of tables ([[cache]])".to_string(),
        )),
    }
}

/// Pick the section to operate on: the `--cache` selection when
/// given, the only section when there is exactly one, otherwise an
/// error listing the available names.
fn select_section(
    sections: &[CacheSection],
    want: Option<&str>,
    path: Option<&Path>,
) -> Result<CacheSection> {
    let where_ = config_where(path);
    if sections.len() > 1 {
        let mut seen: Vec<String> = Vec::new();
        for section in sections {
            match &section.name {
                Some(name) if !name.trim().is_empty() => {
                    if seen.contains(name) {
                        return Err(CacheError::usage(format!(
                            "duplicate cache name '{name}' in {where_}"
                        )));
                    }
                    seen.push(name.clone());
                }
                _ => {
                    return Err(CacheError::usage(format!(
                        "every [[cache]] entry in {where_} needs a name"
                    )));
                }
            }
        }
    }
    let names: Vec<String> = sections.iter().filter_map(|s| s.name.clone()).collect();
    match want {
        Some(want) => sections
            .iter()
            .find(|s| s.name.as_deref() == Some(want))
            .cloned()
            .ok_or_else(|| {
                CacheError::usage(if names.is_empty() {
                    format!("unknown cache '{want}' in {where_}: this config has a single unnamed cache")
                } else {
                    format!("unknown cache '{want}' in {where_} (available: {})", names.join(", "))
                })
            }),
        None if sections.len() == 1 => Ok(sections[0].clone()),
        None => Err(CacheError::usage(format!(
            "multiple caches defined in {where_} ({}): pass --cache <name> to select one",
            names.join(", ")
        ))),
    }
}

impl ResolvedConfig {
    /// Operations that hash (fingerprint/restore/save/info) need the
    /// declared reference files.
    pub fn require_files(&self) -> Result<&[String]> {
        if self.files.is_empty() {
            return Err(CacheError::usage(
                "no reference files declared: set [cache] files in ucache.toml or pass --file",
            ));
        }
        Ok(&self.files)
    }

    /// Restore/save additionally need at least one cache path.
    pub fn require_paths(&self) -> Result<&[String]> {
        self.require_files()?;
        if self.paths.is_empty() {
            return Err(CacheError::usage(
                "no cache paths declared: set [cache] paths in ucache.toml or pass --path",
            ));
        }
        Ok(&self.paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn write(dir: &Path, name: &str, content: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn parses_spec_example_and_applies_overrides() {
        let dir = tempfile_self();
        let cfg = write(
            &dir,
            "ucache.toml",
            "version = 1\n\n[cache]\nkey = \"project-dependencies\"\nfiles = [\"Cargo.lock\", \"rust-toolchain.toml\", \".cargo/config.toml\"]\npaths = [\"~/.cargo/registry\", \"~/.cargo/git\", \"target\"]\nexclude = [\"target/debug/incremental/**\"]\n",
        );
        let resolved = load(
            Some(cfg.to_string_lossy().as_ref()),
            &Overrides {
                key: Some("override".into()),
                exclude: vec!["extra/**".into()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(resolved.key, "override");
        assert_eq!(resolved.files.len(), 3);
        assert_eq!(resolved.paths.len(), 3);
        assert_eq!(
            resolved.exclude,
            vec!["target/debug/incremental/**", "extra/**"]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_unknown_version_and_unknown_fields() {
        let dir = tempfile_self();
        let bad_version = write(&dir, "v2.toml", "version = 2\n[cache]\nkey = \"k\"\n");
        let err = load(
            Some(bad_version.to_string_lossy().as_ref()),
            &Overrides::default(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("unsupported config version 2"),
            "{err}"
        );

        let bad_field = write(
            &dir,
            "bad.toml",
            "version = 1\n[cache]\nkey = \"k\"\npath = [\"x\"]\n",
        );
        let err = load(
            Some(bad_field.to_string_lossy().as_ref()),
            &Overrides::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("invalid config"), "{err}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_key_is_a_usage_error() {
        let dir = tempfile_self();
        let cfg = write(&dir, "ucache.toml", "version = 1\n[cache]\nkey = \"\"\n");
        let err = load(Some(cfg.to_string_lossy().as_ref()), &Overrides::default()).unwrap_err();
        assert!(err.to_string().contains("cache key is required"), "{err}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn implicit_local_in_github_actions_only_when_detected() {
        assert!(implicit_local_in_github_actions(
            BackendKind::Local,
            false,
            true
        ));
        assert!(!implicit_local_in_github_actions(
            BackendKind::Local,
            true,
            true
        ));
        assert!(!implicit_local_in_github_actions(
            BackendKind::Local,
            false,
            false
        ));
        assert!(!implicit_local_in_github_actions(
            BackendKind::Github,
            false,
            true
        ));
    }

    #[test]
    fn selects_named_cache_entries() {
        let dir = tempfile_self();
        let cfg = write(
            &dir,
            "ucache.toml",
            "version = 1\n\n[[cache]]\nname = \"web\"\nkey = \"web-deps\"\nfiles = [\"package-lock.json\"]\npaths = [\"node_modules\"]\n\n[[cache]]\nname = \"api\"\nkey = \"api-deps\"\nfiles = [\"Cargo.lock\"]\npaths = [\"target\"]\n",
        );
        let path_s = cfg.to_string_lossy().into_owned();

        let web = load(
            Some(&path_s),
            &Overrides {
                cache: Some("web".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(web.name.as_deref(), Some("web"));
        assert_eq!(web.key, "web-deps");
        assert_eq!(web.paths, vec!["node_modules".to_string()]);

        let ambiguous = load(Some(&path_s), &Overrides::default()).unwrap_err();
        assert!(
            ambiguous.to_string().contains("--cache <name>"),
            "{ambiguous}"
        );

        let unknown = load(
            Some(&path_s),
            &Overrides {
                cache: Some("nope".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            unknown.to_string().contains("available: web, api"),
            "{unknown}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn tempfile_self() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ucache-config-test-{}",
            crate::support::temp::unique_test_suffix()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
