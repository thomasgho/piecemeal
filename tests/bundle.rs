mod common;

use common::run;
use serde_json::{Value, json};
use std::process::{Command, Output};

fn check(plan: &str) -> Output {
    run(
        Command::new("dist/bin/piecemeal").args(["check", "-", "--json"]),
        plan,
    )
}

#[test]
fn release_histories_match_every_decision_and_witness() {
    let fixtures: Value =
        serde_yaml_ng::from_str(include_str!("../examples/release/traces.yaml")).unwrap();
    for case in fixtures["cases"].as_array().unwrap() {
        let steps = case["steps"].as_array().unwrap();
        let mut changes = steps.clone();
        for step in &mut changes {
            let change = step.as_object_mut().unwrap();
            change.remove("expect");
            change.remove("witness");
        }
        let plan = json!({
            "version": fixtures["version"],
            "sources": fixtures["sources"],
            "sinks": fixtures["sinks"],
            "nodes": fixtures["nodes"],
            "steps": changes,
        });
        let result = check(&plan.to_string());
        let rejected = steps.iter().any(|step| step["expect"] == "reject");
        assert_eq!(result.status.code(), Some(i32::from(rejected)), "{case}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let outcomes = report["steps"].as_array().unwrap();
        assert_eq!(outcomes.len(), steps.len());
        for (observed, expected) in outcomes.iter().zip(steps) {
            assert_eq!(observed["decision"], expected["expect"], "{case}");
            assert_eq!(observed["witness"], expected["witness"], "{case}");
        }
    }
}

#[test]
fn a_cycle_and_reversed_edges_reach_a_fixed_point() {
    let result = check(
        "version: 1
sources: [secret]
sinks: [public]
nodes: [a, b]
steps:
  - add: [[b, a], [a, b], [secret, a], [a, b]]
  - add: [[b, public]]
  - remove: [[a, b]]
",
    );
    assert_eq!(result.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["steps"][0]["newly_exposed"], json!(["a", "b"]));
    assert_eq!(
        report["steps"][1]["witness"],
        json!(["secret", "a", "b", "public"])
    );
    assert_eq!(report["steps"][2]["decision"], "approve");
}

#[test]
fn yaml_scalars_are_names_exactly_as_written() {
    let result = check(
        "version: 1
sources: [s]
sinks: [t]
nodes: [no, 1, 1.0, null, 0x10, True, 1e0, 16]
steps:
  - add: [[s, no], [no, 1], [1, 1.0], [1.0, null], [null, 0x10], ['0x10', True], [True, t]]
  - add: [[s, '1'], [s, 1e0], [s, 16]]
",
    );
    assert_eq!(result.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["steps"][0]["witness"],
        json!(["s", "no", "1", "1.0", "null", "0x10", "True", "t"])
    );
    assert_eq!(
        report["steps"][1]["newly_exposed"],
        json!(["1", "1e0", "16"])
    );
}

#[test]
fn the_longest_name_with_every_allowed_character_is_accepted() {
    let name = format!("{}_-.:/Az09", "n".repeat(119));
    assert_eq!(name.len(), 128);
    let result = check(&format!(
        "version: 1\nsources: [s]\nsinks: [t]\nnodes: ['{name}', m]\nsteps:\n  - add: [[s, '{name}'], [m, t]]\n"
    ));
    assert_eq!(result.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["steps"][0]["newly_exposed"], json!([name]));
}

#[test]
fn worker_reads_exactly_one_line() {
    let request = include_str!("fixtures/request.json");
    let compact = serde_json::from_str::<Value>(request).unwrap().to_string();
    for input in [request.to_string(), format!("{compact}\n{compact}\n")] {
        let result = run(
            Command::new("dist/libexec/piecemeal/kernel").arg("check"),
            &input,
        );
        assert_eq!(result.status.code(), Some(2), "{input}");
        assert!(result.stdout.is_empty(), "{input}");
    }
}

#[test]
fn worker_answers_the_example_request_with_the_example_response() {
    let request: Value = serde_json::from_str(include_str!("fixtures/request.json")).unwrap();
    let response: Value = serde_json::from_str(include_str!("fixtures/response.json")).unwrap();
    let result = run(
        Command::new("dist/libexec/piecemeal/kernel").arg("check"),
        &request.to_string(),
    );
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap(),
        response
    );
}

#[test]
fn worker_rejects_invalid_requests_before_returning_decisions() {
    let valid = json!({
        "protocol": "piecemeal/1",
        "sources": ["s"],
        "sinks": ["t"],
        "steps": [{"add": [["s", "a"]]}]
    });
    for (field, value) in [
        ("protocol", json!("piecemeal/0")),
        ("sources", json!([])),
        ("sources", json!(["s", "s"])),
        ("sources", json!([0])),
        ("sinks", json!(["s"])),
        ("sinks", json!(["t", "t"])),
        ("sinks", json!([""])),
        ("sinks", json!(["caf\u{e9}"])),
        ("sinks", json!(["\u{fffd}"])),
        ("sinks", json!(["t".repeat(129)])),
        ("steps", json!([])),
        ("steps", json!([{}])),
        ("steps", json!([{"add": []}])),
        ("steps", json!([{"remove": []}])),
        ("steps", json!([{"grant": [["s", "a"]]}])),
        ("steps", json!([{"add": [["s"]]}])),
        ("steps", json!([{"add": [[0, 1]]}])),
        ("steps", json!([{"add": [["s", "a b"]]}])),
        ("steps", json!([{"remove": [["", "t"]]}])),
        (
            "steps",
            json!([{"add": [["s", "a"]], "remove": [["a", "t"]]}]),
        ),
        ("steps", json!([{"add": [["s", "a"]], "extra": 1}])),
        ("extra", json!(true)),
    ] {
        let mut request = valid.clone();
        request[field] = value;
        let result = run(
            Command::new("dist/libexec/piecemeal/kernel").arg("check"),
            &request.to_string(),
        );
        assert_eq!(result.status.code(), Some(2), "{request}");
        assert!(result.stdout.is_empty(), "{request}");
        assert!(!result.stderr.is_empty(), "{request}");
    }
}
