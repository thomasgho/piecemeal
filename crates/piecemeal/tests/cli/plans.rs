use crate::support::command::run;
use std::process::Command;

const ALIKE: &str = "differ only in case or punctuation";

#[test]
fn prints_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_piecemeal"))
        .arg("--version")
        .output()
        .unwrap();

    assert!(output.status.success());
    let expected = format!("piecemeal {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(output.stdout, expected.as_bytes());
}

#[test]
fn rejects_unknown_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_piecemeal"))
        .arg("unknown")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}

#[test]
fn rejects_invalid_plans() {
    for plan in [
        "",
        "version: 2\nsources: [x]\nsinks: [z]\nsteps: [{add: [[x, z]]}]",
        "version: 1\nsources: [x]\nsinks: [x]\nsteps: [{add: [[x, z]]}]",
        "version: 1\nsources: [x]\nsinks: [z]\nsteps: [{add: [[x]]}]",
        "version: 1\nsources: [x]\nsinks: [z]\nsteps: [{add: [[x, z]], remove: [[x, z]]}]",
        "version: 1\nsources: [x]\nsinks: [z]\nsteps: [{add: [[x, z]], typo: 1}]",
        "version: 1\nsources: [x]\nsinks: [z]\nsteps: [{add: [[x, caf\u{e9}]]}]",
        &format!(
            "version: 1\nsources: [x]\nsinks: [z]\nsteps: [{{add: [[x, {}]]}}]",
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
fn needs_sources_sinks_and_steps() {
    for plan in [
        "version: 1\nsources: []\nsinks: [z]\nnodes: [x]\nsteps: [{add: [[x, z]]}]",
        "version: 1\nsources: [x]\nsinks: []\nnodes: [z]\nsteps: [{add: [[x, z]]}]",
        "version: 1\nsources: [x]\nsinks: [z]\nsteps: []",
    ] {
        let result = run(
            Command::new(env!("CARGO_BIN_EXE_piecemeal")).args(["check", "-"]),
            plan,
        );
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(
            message.contains("must all be nonempty"),
            "{plan}: {message}"
        );
    }
}

#[test]
fn limits_yaml_aliases() {
    let edges = vec!["[data, node]"; 100].join(", ");
    let repeats = "  - add: *edges\n".repeat(5000);
    let plan = format!(
        "version: 1\nsources: [data]\nsinks: [out]\nnodes: [node]\nsteps:\n  - add: &edges [{edges}]\n{repeats}"
    );
    assert!(plan.len() < 100_000);
    let result = run(
        Command::new(env!("CARGO_BIN_EXE_piecemeal")).args(["check", "-"]),
        &plan,
    );
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(message.contains("limit"), "{message}");
}

#[test]
fn rejects_undeclared_names() {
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
        ("[worker, '-', _]", "[data, worker]", ALIKE),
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
