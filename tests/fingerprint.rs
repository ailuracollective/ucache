//! Integration tests for `ucache fingerprint` (config + CLI + JSON).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "ucache-fp-it-{}-{name}-{n}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn write(&self, relative: &str, content: &str) {
        let p = self.0.join(relative);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(dir: &TestDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ucache"))
        .args(args)
        .current_dir(dir.path())
        .env_remove("ACTIONS_CACHE_URL")
        .env_remove("ACTIONS_RUNTIME_TOKEN")
        .output()
        .expect("run ucache")
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("signal exit")
}
fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn fingerprint_cli_text_and_json() {
    let dir = TestDir::new("cli");
    dir.write("a.lock", "one\n");
    dir.write("b.lock", "two\n");

    let plain = run(
        &dir,
        &[
            "fingerprint",
            "--key",
            "deps",
            "--file",
            "a.lock",
            "--file",
            "b.lock",
        ],
    );
    assert_eq!(code(&plain), 0, "{}", text(&plain));
    let out = String::from_utf8_lossy(&plain.stdout).to_string();
    assert!(out.contains("fingerprint: "), "{out}");
    assert!(out.contains("cache-key: deps-"), "{out}");

    let json = run(
        &dir,
        &[
            "--json",
            "fingerprint",
            "--key",
            "deps",
            "--file",
            "b.lock",
            "--file",
            "a.lock",
        ],
    );
    assert_eq!(code(&json), 0, "{}", text(&json));
    let value: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("stdout must be one JSON document");
    assert_eq!(value["status"], "ok");
    assert_eq!(value["key"], "deps");
    assert_eq!(value["fingerprint"].as_str().unwrap().len(), 64);
    assert!(
        value["cache_key"].as_str().unwrap().starts_with("deps-"),
        "{value}"
    );
    assert_eq!(value["files"], serde_json::json!(["a.lock", "b.lock"]));
}

#[test]
fn fingerprint_from_config_matches_cli() {
    let dir = TestDir::new("config");
    dir.write("Cargo.lock", "# lock\n");
    dir.write(
        "ucache.toml",
        "version = 1\n\n[cache]\nkey = \"project-dependencies\"\nfiles = [\"Cargo.lock\"]\npaths = [\"target\"]\n",
    );

    let from_config = run(&dir, &["fingerprint"]);
    assert_eq!(code(&from_config), 0, "{}", text(&from_config));
    let from_cli = run(
        &dir,
        &[
            "fingerprint",
            "--key",
            "project-dependencies",
            "--file",
            "Cargo.lock",
        ],
    );
    assert_eq!(code(&from_cli), 0, "{}", text(&from_cli));
    assert_eq!(
        String::from_utf8_lossy(&from_config.stdout),
        String::from_utf8_lossy(&from_cli.stdout),
        "config and equivalent CLI flags must fingerprint identically"
    );
}

#[test]
fn fingerprint_errors_are_usage_errors() {
    let dir = TestDir::new("errors");
    dir.write("present.lock", "x\n");

    let missing = run(&dir, &["fingerprint", "--key", "k", "--file", "gone.lock"]);
    assert_eq!(
        code(&missing),
        2,
        "missing reference file: {}",
        text(&missing)
    );
    assert!(text(&missing).contains("gone.lock"), "{}", text(&missing));

    let allowed = run(
        &dir,
        &[
            "fingerprint",
            "--key",
            "k",
            "--file",
            "gone.lock",
            "--allow-missing",
        ],
    );
    assert_eq!(code(&allowed), 0, "{}", text(&allowed));

    dir.write(
        "ucache.toml",
        "version = 99\n[cache]\nkey = \"k\"\nfiles = [\"present.lock\"]\n",
    );
    let bad_version = run(&dir, &["fingerprint"]);
    assert_eq!(code(&bad_version), 2, "{}", text(&bad_version));
    assert!(
        text(&bad_version).contains("unsupported config version 99"),
        "{}",
        text(&bad_version)
    );
}
