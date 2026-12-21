use crate::support::command::run;
use serde_json::{Value, json};
use std::process::{Command, Output};

fn check(plan: &str) -> Output {
    run(
        Command::new(env!("CARGO_BIN_EXE_piecemeal")).args(["check", "-", "--json"]),
        plan,
    )
}

#[test]
fn matches_release_traces() {
    let fixtures: Value = serde_saphyr::from_str(include_str!("../fixtures/traces.yaml")).unwrap();
    for case in fixtures["cases"].as_array().unwrap() {
        let steps = case["steps"].as_array().unwrap();
        let mut changes = steps.clone();
        for step in &mut changes {
            let change = step.as_object_mut().unwrap();
            change.remove("expect");
            change.remove("route");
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
            assert_eq!(observed["route"], expected["route"], "{case}");
        }
    }
}

#[test]
fn handles_cycles() {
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
        report["steps"][1]["route"],
        json!(["secret", "a", "b", "public"])
    );
    assert_eq!(report["steps"][2]["decision"], "approve");
}

#[test]
fn quoted_scalars_are_names() {
    let result = check(
        "version: 1
sources: [s]
sinks: [t]
nodes: ['no', '1', '1.0', 'null', '0x10', 'True', '1e0', '16']
steps:
  - add: [[s, 'no'], ['no', '1'], ['1', '1.0'], ['1.0', 'null'], ['null', '0x10'], ['0x10', 'True'], ['True', t]]
  - add: [[s, '1'], [s, '1e0'], [s, '16']]
",
    );
    assert_eq!(result.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["steps"][0]["route"],
        json!(["s", "no", "1", "1.0", "null", "0x10", "True", "t"])
    );
    assert_eq!(
        report["steps"][1]["newly_exposed"],
        json!(["1", "1e0", "16"])
    );
}

#[test]
fn accepts_longest_name() {
    let name = format!("{}_-.:/Az09", "n".repeat(151));
    assert_eq!(name.len(), 160);
    let result = check(&format!(
        "version: 1\nsources: [s]\nsinks: [t]\nnodes: ['{name}', m]\nsteps:\n  - add: [[s, '{name}'], [m, t]]\n"
    ));
    assert_eq!(result.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["steps"][0]["newly_exposed"], json!([name]));
}
