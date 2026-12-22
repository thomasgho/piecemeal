use crate::support::plans::check;
use crate::support::strings;
use piecemeal::Decision;
use serde_json::{Value, json};

fn decide(plan: &str) -> Vec<Decision> {
    check(None, plan).unwrap().decisions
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
        let decisions = decide(&plan.to_string());
        assert_eq!(decisions.len(), steps.len());
        for (observed, expected) in decisions.iter().zip(steps) {
            let (decision, route) = match observed {
                Decision::Approve(_) => ("approve", Value::Null),
                Decision::Reject(route) => ("reject", json!(route)),
            };
            assert_eq!(decision, expected["expect"], "{case}");
            assert_eq!(route, expected["route"], "{case}");
        }
    }
}

#[test]
fn handles_cycles() {
    let decisions = decide(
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
    assert_eq!(
        decisions,
        [
            Decision::Approve(strings(&["a", "b"])),
            Decision::Reject(strings(&["secret", "a", "b", "public"])),
            Decision::Approve(Vec::new()),
        ]
    );
}

#[test]
fn quoted_scalars_are_names() {
    let decisions = decide(
        "version: 1
sources: [s]
sinks: [t]
nodes: ['no', '1', '1.0', 'null', '0x10', 'True', '1e0', '16']
steps:
  - add: [[s, 'no'], ['no', '1'], ['1', '1.0'], ['1.0', 'null'], ['null', '0x10'], ['0x10', 'True'], ['True', t]]
  - add: [[s, '1'], [s, '1e0'], [s, '16']]
",
    );
    let route = ["s", "no", "1", "1.0", "null", "0x10", "True", "t"];
    assert_eq!(
        decisions,
        [
            Decision::Reject(strings(&route)),
            Decision::Approve(strings(&["1", "1e0", "16"])),
        ]
    );
}

#[test]
fn accepts_longest_name() {
    let name = format!("{}_-.:/Az09", "n".repeat(151));
    assert_eq!(name.len(), 160);
    let decisions = decide(&format!(
        "version: 1\nsources: [s]\nsinks: [t]\nnodes: ['{name}', m]\nsteps:\n  - add: [[s, '{name}'], [m, t]]\n"
    ));
    assert_eq!(decisions, [Decision::Approve(vec![name])]);
}
