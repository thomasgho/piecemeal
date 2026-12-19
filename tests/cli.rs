mod common;

use common::run;
use std::process::Command;

#[test]
fn version_matches_package() {
    let output = Command::new(env!("CARGO_BIN_EXE_piecemeal"))
        .arg("--version")
        .output()
        .unwrap();

    assert!(output.status.success());
    let expected = format!("piecemeal {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(output.stdout, expected.as_bytes());
}

#[test]
fn unknown_commands_fail_without_printing_a_result() {
    let output = Command::new(env!("CARGO_BIN_EXE_piecemeal"))
        .arg("unknown")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}

#[test]
fn invalid_inputs_never_produce_a_verdict() {
    for plan in [
        "",
        "version: 2\nsources: [x]\nsinks: [y]\nsteps: [{add: [[x, y]]}]",
        "version: 1\nsources: [x]\nsinks: [x]\nsteps: [{add: [[x, y]]}]",
        "version: 1\nsources: [x]\nsinks: [y]\nsteps: [{add: [[x]]}]",
        "version: 1\nsources: [x]\nsinks: [y]\nsteps: [{add: [[x, y]], remove: [[x, y]]}]",
        "version: 1\nsources: [x]\nsinks: [y]\nsteps: [{add: [[x, y]], typo: 1}]",
        "version: 1\nsources: [x]\nsinks: [y]\nsteps: [{add: [[x, caf\u{e9}]]}]",
        &format!(
            "version: 1\nsources: [x]\nsinks: [y]\nsteps: [{{add: [[x, {}]]}}]",
            "n".repeat(129)
        ),
    ] {
        let result = run(
            Command::new(env!("CARGO_BIN_EXE_piecemeal")).args(["check", "--json", "-"]),
            plan,
        );
        assert_eq!(result.status.code(), Some(2), "{plan}");
        assert!(result.stdout.is_empty());
        assert!(result.stderr.starts_with(b"piecemeal: -: "), "{plan}");
    }
}
