//! The command itself, and plans written by hand.

use crate::support::command::run;
use std::process::Command;

const ALIKE: &str = "differ only in case or punctuation";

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
            "n".repeat(161)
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

#[test]
fn aliases_cannot_expand_a_small_plan_without_bound() {
    let edges = vec!["[x, n]"; 100].join(", ");
    let repeats = "  - add: *edges\n".repeat(1001);
    let plan = format!(
        "version: 1\nsources: [x]\nsinks: [y]\nnodes: [n]\nsteps:\n  - add: &edges [{edges}]\n{repeats}"
    );
    assert!(plan.len() < 20_000);
    let result = run(
        Command::new(env!("CARGO_BIN_EXE_piecemeal")).args(["check", "-"]),
        &plan,
    );
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(message.contains("more than 100000 entries"), "{message}");
}

#[test]
fn a_name_that_was_not_declared_is_refused() {
    let plan = |nodes: &str, edge: &str| {
        format!(
            "version: 1\nsources: [data]\nsinks: [public]\nnodes: {nodes}\nsteps: [{{add: [{edge}]}}]"
        )
    };
    for (nodes, edge, reason) in [
        (
            "[worker]",
            "[data, wroker]",
            "wroker is not a source, a sink or a declared node",
        ),
        ("[]", "[data_, public]", "data_ is not a source"),
        (
            "[worker]",
            "[data, worker]",
            "public is a source or sink that no step uses",
        ),
        (
            "[worker]",
            "[worker, public]",
            "data is a source or sink that no step uses",
        ),
        ("[worker, Worker]", "[data, worker]", ALIKE),
        ("[worker, Public]", "[data, worker]", ALIKE),
        ("[worker, worker/]", "[data, worker]", ALIKE),
        ("[worker, ././worker]", "[data, worker]", ALIKE),
        ("[worker, 'worker:']", "[data, worker]", ALIKE),
        ("[worker, data.]", "[data, worker]", ALIKE),
        ("[worker, my-docs, my_docs]", "[data, worker]", ALIKE),
        ("[worker, a/b, a//b]", "[data, worker]", ALIKE),
        ("[worker, /worker]", "[data, worker]", ALIKE),
        ("[worker, -, _]", "[data, worker]", ALIKE),
        (
            "[worker, worker]",
            "[data, worker]",
            "worker is declared twice",
        ),
        ("[worker, data]", "[data, worker]", "data is declared twice"),
    ] {
        let result = run(
            Command::new(env!("CARGO_BIN_EXE_piecemeal")).args(["check", "-"]),
            &plan(nodes, edge),
        );
        let message = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(2), "{message}");
        assert!(result.stdout.is_empty());
        assert!(message.contains(reason), "{message}");
    }
}
