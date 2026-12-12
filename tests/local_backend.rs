//! Integration tests for the local backend through the public CLI:
//! save/restore roundtrips, exclusion, immutability, invalidation,
//! corruption safety, clear/info, config files, concurrent saves.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Fixture {
    root: PathBuf,
    ws: PathBuf,
    cache: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "ucache-local-it-{}-{name}-{n}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ws = root.join("ws");
        let cache = root.join("cache");
        fs::create_dir_all(&ws).unwrap();
        Self { root, ws, cache }
    }

    fn write(&self, relative: &str, content: &str) {
        let p = self.ws.join(relative);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        // Backend flags are leaf flags: insert them after the
        // subcommand (skipping a leading global --json when present).
        let idx = if args[0] == "--json" { 2 } else { 1 };
        let mut full: Vec<String> = args[..idx].iter().map(|s| s.to_string()).collect();
        full.extend([
            "--backend".into(),
            "local".into(),
            "--cache-dir".into(),
            self.cache.to_string_lossy().into_owned(),
        ]);
        full.extend(args[idx..].iter().map(|s| s.to_string()));
        Command::new(env!("CARGO_BIN_EXE_ucache"))
            .args(&full)
            .current_dir(&self.ws)
            .env_remove("ACTIONS_CACHE_URL")
            .env_remove("ACTIONS_RUNTIME_TOKEN")
            .env_remove("ACTIONS_RESULTS_URL")
            .env_remove("UCACHE_CACHE_DIR")
            .output()
            .expect("run ucache")
    }

    fn cache_archive(&self) -> PathBuf {
        let key_dir = fs::read_dir(&self.cache)
            .unwrap()
            .filter_map(|e| e.ok())
            .find(|e| e.path().is_dir())
            .expect("one cache entry")
            .path();
        key_dir.join("archive.tar.gz")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("signal exit")
}
fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}
fn text(o: &Output) -> String {
    format!("{}{}", stdout(o), String::from_utf8_lossy(&o.stderr))
}

const SAVE_ARGS: &[&str] = &[
    "--key",
    "deps",
    "--file",
    "Cargo.lock",
    "--path",
    "target",
    "--path",
    "emptydir",
    "--exclude",
    "target/debug/incremental/**",
];

fn seeded(name: &str) -> Fixture {
    let fx = Fixture::new(name);
    fx.write("Cargo.lock", "v1\n");
    fx.write("target/debug/app.bin", "binary-bytes");
    fx.write("target/debug/incremental/x.o", "object");
    fs::create_dir_all(fx.ws.join("emptydir")).unwrap();
    fx
}

#[test]
fn save_restore_roundtrip_honors_excludes_and_empty_dirs() {
    let fx = seeded("roundtrip");
    let mut save_args = vec!["save"];
    save_args.extend(SAVE_ARGS);
    let saved = fx.run(&save_args);
    assert_eq!(code(&saved), 0, "{}", text(&saved));
    assert!(
        stdout(&saved).contains("status: saved"),
        "{}",
        stdout(&saved)
    );
    let archive_before = fs::read(fx.cache_archive()).unwrap();

    fs::remove_dir_all(fx.ws.join("target")).unwrap();
    fs::remove_dir_all(fx.ws.join("emptydir")).unwrap();

    let mut restore_args = vec!["restore"];
    restore_args.extend(SAVE_ARGS);
    let restored = fx.run(&restore_args);
    assert_eq!(code(&restored), 0, "{}", text(&restored));
    assert!(
        stdout(&restored).contains("status: hit"),
        "{}",
        stdout(&restored)
    );
    assert_eq!(
        fs::read_to_string(fx.ws.join("target/debug/app.bin")).unwrap(),
        "binary-bytes"
    );
    assert!(
        !fx.ws.join("target/debug/incremental/x.o").exists(),
        "excluded file must not be restored"
    );
    assert!(
        fx.ws.join("emptydir").is_dir(),
        "empty directory must be restored"
    );

    let again = fx.run(&save_args);
    assert_eq!(code(&again), 0, "{}", text(&again));
    assert!(
        stdout(&again).contains("status: exists"),
        "immutable key must not be overwritten: {}",
        stdout(&again)
    );
    assert_eq!(
        fs::read(fx.cache_archive()).unwrap(),
        archive_before,
        "existing entry bytes must be untouched"
    );
}

#[test]
fn changed_reference_file_is_a_miss_then_saved_as_new_entry() {
    let fx = seeded("invalidate");
    let mut save_args = vec!["save"];
    save_args.extend(SAVE_ARGS);
    assert_eq!(code(&fx.run(&save_args)), 0);
    fs::remove_dir_all(fx.ws.join("target")).unwrap();

    fx.write("Cargo.lock", "v2\n");
    let mut restore_args = vec!["restore"];
    restore_args.extend(SAVE_ARGS);
    let miss = fx.run(&restore_args);
    assert_eq!(
        code(&miss),
        0,
        "a miss is a successful outcome: {}",
        text(&miss)
    );
    assert!(stdout(&miss).contains("status: miss"), "{}", stdout(&miss));
    assert!(!fx.ws.join("target").exists(), "miss must not create paths");

    // Simulate the install step a workflow runs between miss and save.
    fx.write("target/debug/app.bin", "binary-bytes");
    let saved_new = fx.run(&save_args);
    assert!(
        stdout(&saved_new).contains("status: saved"),
        "{}",
        stdout(&saved_new)
    );
    let hit = fx.run(&restore_args);
    assert!(stdout(&hit).contains("status: hit"), "{}", stdout(&hit));
}

#[test]
fn corrupted_archive_fails_without_touching_destinations() {
    let fx = seeded("corrupt");
    let mut save_args = vec!["save"];
    save_args.extend(SAVE_ARGS);
    assert_eq!(code(&fx.run(&save_args)), 0);

    let archive = fx.cache_archive();
    let mut bytes = fs::read(&archive).unwrap();
    bytes.truncate(bytes.len() / 2);
    fs::write(&archive, &bytes).unwrap();

    let mut restore_args = vec!["restore"];
    restore_args.extend(SAVE_ARGS);
    let failed = fx.run(&restore_args);
    assert_eq!(
        code(&failed),
        1,
        "corrupt archive must fail: {}",
        text(&failed)
    );
    assert_eq!(
        fs::read_to_string(fx.ws.join("target/debug/app.bin")).unwrap(),
        "binary-bytes",
        "destination must be untouched after a failed restore"
    );
}

#[test]
fn info_and_clear_lifecycle() {
    let fx = seeded("lifecycle");
    let mut save_args = vec!["save"];
    save_args.extend(SAVE_ARGS);
    assert_eq!(code(&fx.run(&save_args)), 0);

    let mut info_args = vec!["--json", "info"];
    info_args.extend(SAVE_ARGS);
    let info = fx.run(&info_args);
    assert_eq!(code(&info), 0, "{}", text(&info));
    let value: serde_json::Value = serde_json::from_slice(&info.stdout).unwrap();
    assert_eq!(value["exists"], true);
    assert_eq!(value["backend"], "local");
    assert_eq!(value["key"], "deps");
    assert!(value["archive_bytes"].as_u64().unwrap_or(0) > 0, "{value}");

    let mut clear_args = vec!["clear"];
    clear_args.extend(SAVE_ARGS);
    let cleared = fx.run(&clear_args);
    assert_eq!(code(&cleared), 0, "{}", text(&cleared));
    assert!(
        stdout(&cleared).contains("removed: 1"),
        "{}",
        stdout(&cleared)
    );

    let mut restore_args = vec!["restore"];
    restore_args.extend(SAVE_ARGS);
    let miss = fx.run(&restore_args);
    assert!(stdout(&miss).contains("status: miss"), "{}", stdout(&miss));
}

#[test]
fn config_file_drives_save_and_restore() {
    let fx = Fixture::new("config");
    fx.write("Cargo.lock", "v1\n");
    fx.write("target/app.bin", "bytes");
    fx.write(
        "ucache.toml",
        "version = 1\n\n[cache]\nkey = \"project-dependencies\"\nfiles = [\"Cargo.lock\"]\npaths = [\"target\"]\n",
    );
    let saved = fx.run(&["save"]);
    assert_eq!(code(&saved), 0, "{}", text(&saved));
    fs::remove_dir_all(fx.ws.join("target")).unwrap();
    let restored = fx.run(&["restore"]);
    assert_eq!(code(&restored), 0, "{}", text(&restored));
    assert!(
        stdout(&restored).contains("status: hit"),
        "{}",
        stdout(&restored)
    );
    assert_eq!(
        fs::read_to_string(fx.ws.join("target/app.bin")).unwrap(),
        "bytes"
    );
}

#[test]
fn missing_cache_path_is_a_usage_error() {
    let fx = seeded("missingpath");
    let out = fx.run(&[
        "save",
        "--key",
        "deps",
        "--file",
        "Cargo.lock",
        "--path",
        "does-not-exist",
    ]);
    assert_eq!(code(&out), 2, "{}", text(&out));
    assert!(text(&out).contains("does-not-exist"), "{}", text(&out));
}

#[test]
fn single_file_path_roundtrips() {
    let fx = Fixture::new("filepath");
    fx.write("data.bin", "original");
    fx.write("refs.lock", "r1\n");
    let args = ["--key", "k", "--file", "refs.lock", "--path", "data.bin"];
    let mut save_args = vec!["save"];
    save_args.extend(args.iter().copied());
    assert_eq!(code(&fx.run(&save_args)), 0);
    fx.write("data.bin", "tampered-locally");
    let mut restore_args = vec!["restore"];
    restore_args.extend(args.iter().copied());
    let restored = fx.run(&restore_args);
    assert_eq!(code(&restored), 0, "{}", text(&restored));
    assert_eq!(
        fs::read_to_string(fx.ws.join("data.bin")).unwrap(),
        "original"
    );
}

#[test]
fn concurrent_saves_have_exactly_one_winner() {
    let fx = seeded("concurrent");
    let spawn = |fx: &Fixture| {
        let mut full: Vec<String> = vec![
            "save".into(),
            "--backend".into(),
            "local".into(),
            "--cache-dir".into(),
            fx.cache.to_string_lossy().into_owned(),
        ];
        full.extend(SAVE_ARGS.iter().map(|s| s.to_string()));
        Command::new(env!("CARGO_BIN_EXE_ucache"))
            .args(&full)
            .current_dir(&fx.ws)
            .env_remove("ACTIONS_CACHE_URL")
            .env_remove("ACTIONS_RUNTIME_TOKEN")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn ucache save")
    };
    let children = vec![spawn(&fx), spawn(&fx)];
    let mut statuses = Vec::new();
    for child in children {
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        if text.contains("status: saved") {
            statuses.push("saved");
        } else if text.contains("status: exists") {
            statuses.push("exists");
        } else {
            panic!("unexpected save output: {text}");
        }
    }
    statuses.sort();
    assert_eq!(statuses, ["exists", "saved"]);
}

#[test]
fn implicit_local_backend_is_rejected_inside_github_actions() {
    let fx = seeded("gha-guard");
    let run_raw = |extra: &[&str]| {
        let mut args: Vec<String> = vec!["restore".into()];
        args.extend(extra.iter().map(|s| s.to_string()));
        Command::new(env!("CARGO_BIN_EXE_ucache"))
            .args(&args)
            .current_dir(&fx.ws)
            .env("GITHUB_ACTIONS", "true")
            .env_remove("ACTIONS_CACHE_URL")
            .env_remove("ACTIONS_RUNTIME_TOKEN")
            .env_remove("ACTIONS_RESULTS_URL")
            .env_remove("ACTIONS_CACHE_SERVICE_V2")
            .output()
            .expect("run ucache")
    };

    let implicit = run_raw(&["--key", "deps", "--file", "Cargo.lock", "--path", "target"]);
    assert_eq!(
        code(&implicit),
        1,
        "implicit local must fail in GHA: {}",
        text(&implicit)
    );
    assert!(
        text(&implicit).contains("GitHub Actions"),
        "{}",
        text(&implicit)
    );
    assert!(
        text(&implicit).contains("--backend local"),
        "{}",
        text(&implicit)
    );

    // Explicitly requesting the local backend stays allowed.
    let cache = fx.cache.to_string_lossy().into_owned();
    let explicit = run_raw(&[
        "--key",
        "deps",
        "--file",
        "Cargo.lock",
        "--path",
        "target",
        "--backend",
        "local",
        "--cache-dir",
        &cache,
    ]);
    assert_eq!(
        code(&explicit),
        0,
        "explicit local must pass: {}",
        text(&explicit)
    );
    assert!(
        stdout(&explicit).contains("status: miss"),
        "{}",
        stdout(&explicit)
    );
}

#[test]
fn changing_declared_paths_does_not_invalidate_the_entry() {
    let fx = seeded("pathchange");
    let mut save_args = vec!["save"];
    save_args.extend(SAVE_ARGS);
    assert_eq!(code(&fx.run(&save_args)), 0);

    fs::remove_dir_all(fx.ws.join("target")).unwrap();
    fx.write("extra/keep.txt", "keep\n");

    // Same fingerprint inputs, but the declared path list grows:
    // the archive metadata (not the current list) drives the restore.
    let out = fx.run(&[
        "restore",
        "--key",
        "deps",
        "--file",
        "Cargo.lock",
        "--path",
        "target",
        "--path",
        "emptydir",
        "--path",
        "extra",
        "--exclude",
        "target/debug/incremental/**",
    ]);
    assert_eq!(code(&out), 0, "{}", text(&out));
    assert!(
        stdout(&out).contains("status: hit"),
        "path change must not miss: {}",
        stdout(&out)
    );
    assert_eq!(
        fs::read_to_string(fx.ws.join("target/debug/app.bin")).unwrap(),
        "binary-bytes"
    );
    assert_eq!(
        fs::read_to_string(fx.ws.join("extra/keep.txt")).unwrap(),
        "keep\n"
    );
}

#[test]
fn named_caches_in_one_config_file_are_independent() {
    let fx = seeded("multicache");
    fx.write("package-lock.json", "{}\n");
    fx.write("node_modules/leftpad/index.js", "module.exports = 1\n");
    fx.write(
        "ucache.toml",
        "version = 1\n\n[[cache]]\nname = \"web\"\nkey = \"web-deps\"\nfiles = [\"package-lock.json\"]\npaths = [\"node_modules\"]\n\n[[cache]]\nname = \"api\"\nkey = \"api-deps\"\nfiles = [\"Cargo.lock\"]\npaths = [\"target\"]\n",
    );

    let saved = fx.run(&["save", "--config", "ucache.toml", "--cache", "web"]);
    assert_eq!(code(&saved), 0, "{}", text(&saved));
    assert!(
        stdout(&saved).contains("status: saved"),
        "{}",
        stdout(&saved)
    );

    fs::remove_dir_all(fx.ws.join("node_modules")).unwrap();
    fs::remove_dir_all(fx.ws.join("target")).unwrap();

    let restored = fx.run(&["restore", "--config", "ucache.toml", "--cache", "web"]);
    assert_eq!(code(&restored), 0, "{}", text(&restored));
    assert!(
        stdout(&restored).contains("status: hit"),
        "{}",
        stdout(&restored)
    );
    assert_eq!(
        fs::read_to_string(fx.ws.join("node_modules/leftpad/index.js")).unwrap(),
        "module.exports = 1\n"
    );
    assert!(
        !fx.ws.join("target").exists(),
        "api paths must not leak into the web restore"
    );

    let miss = fx.run(&["restore", "--config", "ucache.toml", "--cache", "api"]);
    assert_eq!(code(&miss), 0, "{}", text(&miss));
    assert!(
        stdout(&miss).contains("status: miss"),
        "api was never saved: {}",
        stdout(&miss)
    );
}
