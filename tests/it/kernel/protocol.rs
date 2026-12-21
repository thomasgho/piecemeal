use crate::support::command::run;
use serde_json::{Value, json};
use std::process::{Command, Output};

fn check(plan: &str) -> Output {
    run(
        Command::new("dist/bin/piecemeal").args(["check", "-", "--json"]),
        plan,
    )
}

#[test]
fn release_histories_match_every_decision_and_route() {
    let fixtures: Value =
        serde_saphyr::from_str(include_str!("../../../examples/release/traces.yaml")).unwrap();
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
        report["steps"][1]["route"],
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
fn the_longest_name_with_every_allowed_character_is_accepted() {
    let name = format!("{}_-.:/Az09", "n".repeat(151));
    assert_eq!(name.len(), 160);
    let result = check(&format!(
        "version: 1\nsources: [s]\nsinks: [t]\nnodes: ['{name}', m]\nsteps:\n  - add: [[s, '{name}'], [m, t]]\n"
    ));
    assert_eq!(result.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["steps"][0]["newly_exposed"], json!([name]));
}

fn kernel(request: &str) -> Output {
    run(
        Command::new("dist/libexec/piecemeal/kernel").arg("check"),
        request,
    )
}

#[test]
fn the_kernel_answers_the_fixture_request_with_the_fixture_response() {
    let result = kernel(include_str!("../../fixtures/request.txt"));
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        include_str!("../../fixtures/response.txt")
    );
}

#[test]
fn the_kernel_refuses_a_request_it_cannot_read_in_full() {
    let valid = "piecemeal/1\nsources s\nsinks t\nadd s a\n";
    assert!(kernel(valid).status.success());
    // A change may add nothing. It is recorded for what it was decided from.
    let nothing = kernel("piecemeal/1\nsources s\nsinks t\nadd\nadd s a\n");
    let answered = String::from_utf8(nothing.stdout).unwrap();
    assert!(
        answered.ends_with("\n\napprove\napprove a\ngrants s a\nexposed s a\n"),
        "{answered}"
    );
    let long = format!("sinks {}", "t".repeat(161));
    for (old, new) in [
        ("piecemeal/1", "piecemeal/0"),
        ("piecemeal/1\n", ""),
        ("sources s", "sources"),
        ("sources s", "sources s s"),
        ("sources s", "source s"),
        ("sources s\n", ""),
        ("sinks t", "sinks s"),
        ("sinks t", "sinks t t"),
        ("sinks t", "sinks"),
        ("sinks t", "sinks caf\u{e9}"),
        ("sinks t", "sinks \u{fffd}"),
        ("sinks t", long.as_str()),
        ("add s a\n", ""),
        ("add s a", "add "),
        ("add s a", "remove"),
        ("add s a", "add s"),
        ("add s a", "add s a b"),
        ("add s a", "add s  a"),
        ("add s a", "add s a "),
        ("add s a", " add s a"),
        ("add s a", "grant s a"),
        ("add s a", "add s a\nadd "),
        ("add s a", "approve\nadd s a"),
        ("add s a", "add s a\napprove\napprove"),
        ("add s a", "add s\ta"),
        ("add s a\n", "add s a"),
        ("add s a\n", "add s a\n\n"),
        ("add s a\n", "add s a\r\n"),
    ] {
        assert!(valid.contains(old), "{old:?}");
        let request = valid.replacen(old, new, 1);
        let result = kernel(&request);
        assert_eq!(result.status.code(), Some(2), "{request:?}");
        assert!(result.stdout.is_empty(), "{request:?}");
        assert!(!result.stderr.is_empty(), "{request:?}");
    }
}

/// A recorded decision that is not the kernel's own is found, also where the route is a
/// real one, or only the list of newly exposed nodes is cut short.
#[test]
fn a_recorded_decision_the_kernel_would_not_make_is_found() {
    let recorded = |first: &str, second: &str| {
        let steps = format!("add s a\n{first}\nadd s t a t\n{second}\n");
        let answer = kernel(&format!("piecemeal/1\nsources s\nsinks t\n{steps}"));
        assert!(answer.status.success());
        let answer = String::from_utf8(answer.stdout).unwrap();
        answer.split_once("\n\n").unwrap().1.to_string()
    };
    assert!(!recorded("approve a", "reject s t").contains("diverged"));
    assert_eq!(
        recorded("approve a", "reject s a t"),
        "diverged 2 reject s t\n"
    );
    assert_eq!(recorded("approve", "reject s t"), "diverged 1 approve a\n");
}
