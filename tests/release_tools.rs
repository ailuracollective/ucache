//! Integration tests for the release-utility subcommands
//! (`asset-name`, `stage-binary`, `checksums`) through the public CLI.

use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ucache-release-it-{}-{name}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ucache"))
        .args(args)
        .output()
        .expect("run ucache")
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("signal exit")
}
fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn asset_name_maps_every_release_triple() {
    let cases = [
        ("x86_64-unknown-linux-gnu", "ucache-linux-amd64"),
        ("aarch64-unknown-linux-gnu", "ucache-linux-arm64"),
        ("x86_64-apple-darwin", "ucache-darwin-amd64"),
        ("aarch64-apple-darwin", "ucache-darwin-arm64"),
        ("x86_64-pc-windows-msvc", "ucache-windows-amd64.exe"),
        ("aarch64-pc-windows-msvc", "ucache-windows-arm64.exe"),
    ];
    for (target, expected) in cases {
        let out = run(&["asset-name", "--target", target]);
        assert_eq!(
            code(&out),
            0,
            "{target}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(stdout(&out), expected, "{target}");
    }

    let host = run(&["asset-name"]);
    assert_eq!(code(&host), 0);
    assert!(
        stdout(&host).starts_with("ucache-"),
        "host asset: {}",
        stdout(&host)
    );

    let bad = run(&["asset-name", "--target", "riscv64gc-unknown-linux-gnu"]);
    assert_eq!(code(&bad), 2, "unsupported arch must be a usage error");
}

#[test]
fn stage_binary_from_source_dir_uses_asset_name_for_target() {
    let dir = TestDir::new("stage");
    let src_dir = dir.path().join("target/release");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("ucache.exe"), b"fake-cross-binary").unwrap();

    let out_dir = dir.path().join("dist");
    let out = run(&[
        "stage-binary",
        "--source-dir",
        src_dir.to_string_lossy().as_ref(),
        "--out",
        out_dir.to_string_lossy().as_ref(),
        "--target",
        "aarch64-pc-windows-msvc",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    let dest = out_dir.join("ucache-windows-arm64.exe");
    assert_eq!(fs::read(&dest).unwrap(), b"fake-cross-binary");
    assert!(
        stdout(&out).ends_with("ucache-windows-arm64.exe"),
        "{}",
        stdout(&out)
    );

    // Conflicting source selectors are a usage error.
    let conflict = run(&[
        "stage-binary",
        "--out",
        out_dir.to_string_lossy().as_ref(),
        "--source",
        src_dir.join("ucache.exe").to_string_lossy().as_ref(),
        "--source-dir",
        src_dir.to_string_lossy().as_ref(),
    ]);
    assert_eq!(code(&conflict), 2);
}

#[test]
fn stage_binary_defaults_to_the_running_binary() {
    let dir = TestDir::new("stage-self");
    let out_dir = dir.path().join(".ucache-bin");
    let out = run(&["stage-binary", "--out", out_dir.to_string_lossy().as_ref()]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    let staged = out_dir.join(if cfg!(windows) {
        "ucache.exe"
    } else {
        "ucache"
    });
    assert!(staged.is_file(), "staged binary at {}", staged.display());
    assert_eq!(
        fs::read(&staged).unwrap(),
        fs::read(env!("CARGO_BIN_EXE_ucache")).unwrap()
    );
}

#[test]
fn checksums_are_sorted_sha256sum_format_and_exclude_themselves() {
    let dir = TestDir::new("checksums");
    fs::write(dir.path().join("b.bin"), b"second").unwrap();
    fs::write(dir.path().join("a.txt"), b"first").unwrap();
    fs::write(dir.path().join("checksums.txt"), "stale").unwrap();

    let out = run(&["checksums", dir.path().to_string_lossy().as_ref()]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    let text = stdout(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "checksums.txt itself must be excluded: {text}"
    );

    let digest = |data: &[u8]| {
        let mut hasher = Sha256::new();
        hasher.update(data);
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    assert_eq!(lines[0], format!("{}  a.txt", digest(b"first")));
    assert_eq!(lines[1], format!("{}  b.bin", digest(b"second")));
}
