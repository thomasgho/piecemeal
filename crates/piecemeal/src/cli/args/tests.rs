use super::{Cli, Command};
use clap::{CommandFactory, Parser};
use piecemeal::decider::ExpectedNode;
use std::path::PathBuf;

fn parse(line: &str) -> Result<Command, String> {
    let words = std::iter::once("piecemeal").chain(line.split(' '));
    let parsed = Cli::try_parse_from(words);
    parsed
        .map(|cli| cli.command)
        .map_err(|error| error.to_string())
}

#[test]
fn valid_definition() {
    Cli::command().debug_assert();
}

#[test]
fn names_the_sandbox() {
    let named = |line: &str| match parse(line).unwrap() {
        Command::Check { sandbox, .. } => sandbox.named(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        named("check p --sandbox a"),
        ("a".into(), ExpectedNode::Existing)
    );
    assert_eq!(
        named("check p --new-sandbox a"),
        ("a".into(), ExpectedNode::New)
    );
}

#[test]
fn defaults_to_the_service_files() {
    let served = |line: &str| match parse(line).unwrap() {
        Command::Check { served, .. } => served.resolve().unwrap(),
        other => panic!("{other:?}"),
    };
    let given = served("check p --sandbox a --state d --catalog c");
    assert_eq!((given.state, given.catalog), ("d".into(), "c".into()));
    let default = served("check p --sandbox a");
    assert!(default.state.ends_with("piecemeal"));
    assert!(default.catalog.ends_with("piecemeal/catalog.yaml"));
    let state = |line: &str| match parse(line).unwrap() {
        Command::Status { state, .. } | Command::Explain { state, .. } => state.resolve().unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(state("status --state d"), PathBuf::from("d"));
    assert_eq!(state("explain 2 --state d"), PathBuf::from("d"));
}

#[test]
fn rejects_conflicting_options() {
    for (line, reason) in [
        ("frobnicate", "unrecognized subcommand"),
        ("record p", "unrecognized subcommand"),
        ("check --sandbox a", "<POLICY>"),
        ("check p", "--sandbox <NAME>|--new-sandbox <NAME>"),
        ("check p --sandbox a --new-sandbox b", "cannot be used with"),
        (
            "check p --sandbox a --ledger l",
            "unexpected argument '--ledger'",
        ),
        (
            "status --expected-head h",
            "unexpected argument '--expected-head'",
        ),
        ("explain 0", "0 is not in 1.."),
        ("serve --advisory", "--create"),
        (
            "serve --state d --create --expected-head h",
            "cannot be used with",
        ),
        ("release f --to s --state d", "--reason <REASON>"),
    ] {
        let error = parse(line).unwrap_err();
        assert!(error.contains(reason), "{line}: {error}");
    }
}
