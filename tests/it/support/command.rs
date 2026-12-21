//! The installed command, run as a person or a script runs it.

use serde_json::Value;
use std::fs;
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
    // A command that reads no input may exit before all of it is written.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

pub fn installed() -> PathBuf {
    fs::canonicalize("dist/bin/piecemeal").unwrap()
}

/// Runs the command on a ledger. Verifying an exported history needs none.
pub fn on_ledger(args: &[&str], ledger: &Path, input: &str) -> Output {
    with_command(&installed(), args, ledger, input)
}

pub fn with_command(binary: &Path, args: &[&str], ledger: &Path, input: &str) -> Output {
    let mut command = Command::new(binary);
    command.args(args);
    if !args.starts_with(&["audit", "verify"]) {
        command.arg("--ledger").arg(ledger);
    }
    run(&mut command, input)
}

pub fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
}

pub fn status(ledger: &Path) -> Value {
    let output = on_ledger(&["status", "--json"], ledger, "");
    assert_eq!(output.status.code(), Some(0));
    report(&output)
}

pub fn refused(output: &Output, reason: &str) {
    let message = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{message}");
    assert!(output.stdout.is_empty());
    assert!(message.contains(reason), "{message}");
}
