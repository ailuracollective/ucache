//! Output-failure handling inherited from coconsole f1f6339 (#56):
//! framework write/flush failures are classified per stream. A
//! broken stdout pipe exits 141 with a stdout diagnostic; other
//! stdout failures (ENOSPC here) exit 1, folded into the machine
//! error document under `--json` instead of a plain stderr line.
//! The previous coconsole rev mapped both to exit 1 with the
//! unqualified "could not write command result" message.

#![cfg(unix)]

use std::fs::OpenOptions;
use std::process::{Command, Stdio};

fn dev_full_stdout() -> Option<Stdio> {
    OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .ok()
        .map(Stdio::from)
}

#[test]
fn stdout_write_failure_is_exit_1_with_stream_diagnostic() {
    let Some(stdout) = dev_full_stdout() else {
        return; // platform without /dev/full: nothing to pin
    };
    let out = Command::new(env!("CARGO_BIN_EXE_ucache"))
        .args(["--help"])
        .stdout(stdout)
        .stderr(Stdio::piped())
        .output()
        .expect("run ucache");
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("could not write command result to stdout"),
        "{stderr}"
    );
}

#[test]
fn stdout_write_failure_in_machine_mode_folds_into_error_document() {
    let Some(stdout) = dev_full_stdout() else {
        return; // platform without /dev/full: nothing to pin
    };
    let out = Command::new(env!("CARGO_BIN_EXE_ucache"))
        .args(["--json", "asset-name"])
        .stdout(stdout)
        .stderr(Stdio::piped())
        .output()
        .expect("run ucache");
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("\"diagnostics\""), "{stderr}");
    assert!(
        stderr.contains("could not write command result to stdout"),
        "{stderr}"
    );
}

#[test]
fn broken_stdout_pipe_exits_141() {
    // Close the read end before the child writes: dropping the
    // pipe right after spawn races the child's startup, so retry
    // a bounded number of times until the write lands on a closed
    // pipe (in practice the first attempt already does).
    for _ in 0..20 {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ucache"))
            .args(["--help"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn ucache");
        drop(child.stdout.take());
        let out = child.wait_with_output().expect("wait ucache");
        if out.status.code() == Some(141) {
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("could not write command result to stdout"),
                "{stderr}"
            );
            return;
        }
        assert_eq!(out.status.code(), Some(0), "unexpected exit: {out:?}");
    }
    panic!("broken pipe never surfaced in 20 attempts");
}
