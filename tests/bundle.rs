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
fn worker_rejects_invalid_requests_before_returning_decisions() {
    let valid = json!({
        "protocol": "piecemeal/1",
        "sources": [0],
        "sinks": [2],
        "steps": [{"add": [[0, 1]], "remove": []}]
    });
    for (field, value) in [
        ("protocol", json!("piecemeal/0")),
        ("sources", json!([])),
        ("sources", json!([0, 0])),
        ("sinks", json!([0])),
        ("steps", json!([])),
        ("steps", json!([{"add": [], "remove": []}])),
        ("steps", json!([{"add": [[0, 1]], "remove": [[1, 2]]}])),
        (
            "steps",
            json!([{"add": [[0, 1]], "remove": [], "extra": 1}]),
        ),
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
