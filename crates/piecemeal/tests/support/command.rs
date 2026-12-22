use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

pub fn run(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("cannot run {command:?}: {error}"));
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

/// Written by another process: Linux does not run a program that is open for writing, and a
/// thread that starts one meanwhile shares what this process has open.
pub fn write_script(path: &Path, body: &str) {
    let mut write = Command::new("sh");
    let command = "{ echo '#!/bin/sh'; cat; } > \"$1\" && chmod 755 \"$1\"";
    let written = run(write.args(["-c", command, "sh"]).arg(path), body);
    assert!(written.status.success(), "{written:?}");
}

pub fn installed() -> PathBuf {
    env!("CARGO_BIN_EXE_piecemeal").into()
}

/// Runs a command on the state directory that holds the ledger.
pub fn on_ledger(args: &[&str], ledger: &Path) -> Output {
    assert!(ledger.ends_with("ledger.sqlite"), "{}", ledger.display());
    let state = ledger.parent().unwrap();
    run(
        Command::new(installed())
            .args(args)
            .arg("--state")
            .arg(state),
        "",
    )
}

pub fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
}

pub fn status(ledger: &Path) -> Value {
    let output = on_ledger(&["status", "--json"], ledger);
    assert_eq!(output.status.code(), Some(0));
    report(&output)
}

pub fn refused(output: &Output, reason: &str) {
    let message = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{message}");
    assert!(output.stdout.is_empty());
    assert!(message.contains(reason), "{message}");
}
