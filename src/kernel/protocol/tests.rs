use super::{Decision, Plan, Request};
use serde_json::{Value, json};

const REQUEST: &str = include_str!("../../../tests/fixtures/request.json");
const RESPONSE: &str = include_str!("../../../tests/fixtures/response.json");

fn plan() -> Plan {
    Plan::read(
        &b"version: 1
sources: [customer-data]
sinks: [public]
steps:
  - add: [[customer-data, writer]]
  - remove: [[customer-data, writer]]
  - add: [[writer, docs], [docs, publisher]]
  - add: [[publisher, public]]
"[..],
    )
    .unwrap()
}

fn names(nodes: &[&str]) -> Vec<String> {
    nodes.iter().map(|node| node.to_string()).collect()
}

#[test]
fn a_plan_encodes_as_the_example_request() {
    let plan = plan();
    let line = Request::new(&plan).encode().unwrap();
    assert_eq!(line.iter().filter(|&&byte| byte == b'\n').count(), 1);
    assert_eq!(line.last(), Some(&b'\n'));
    assert_eq!(
        serde_json::from_slice::<Value>(&line).unwrap(),
        serde_json::from_str::<Value>(REQUEST).unwrap()
    );
}

#[test]
fn the_example_response_decodes_without_renaming() {
    let plan = plan();
    let path = ["customer-data", "writer", "docs", "publisher", "public"];
    assert_eq!(
        Request::new(&plan).decode(RESPONSE.as_bytes()).unwrap(),
        [
            Decision::Approve(names(&["writer"])),
            Decision::Approve(names(&[])),
            Decision::Approve(names(&["docs", "publisher"])),
            Decision::Reject(names(&path)),
        ]
    );
}

#[test]
fn malformed_responses_never_return_a_partial_result() {
    let plan = plan();
    let request = Request::new(&plan);
    let response = |decisions: Value| json!({"protocol": "piecemeal/1", "decisions": decisions});
    let valid = || vec![json!({"approve": []}); 4];
    assert!(
        request
            .decode(response(json!(valid())).to_string().as_bytes())
            .is_ok()
    );
    for invalid in [
        json!({"approve": ["stranger"]}),
        json!({"approve": [0]}),
        json!({"reject": []}),
        json!({"reject": ["customer-data"]}),
        json!({"reject": ["writer", "public"]}),
        json!({"reject": ["customer-data", "writer"]}),
        json!({"reject": ["customer-data", "stranger", "public"]}),
        json!({"allow": []}),
    ] {
        let mut decisions = valid();
        decisions[3] = invalid;
        let output = response(json!(decisions)).to_string();
        assert!(request.decode(output.as_bytes()).is_err(), "{output}");
    }
    for invalid in [
        json!({"protocol": "piecemeal/0", "decisions": valid()}),
        json!({"protocol": "piecemeal/1", "decisions": valid()[1..]}),
        json!({"protocol": "piecemeal/1", "decisions": valid(), "extra": 0}),
        json!("invalid"),
    ] {
        let output = invalid.to_string();
        assert!(request.decode(output.as_bytes()).is_err(), "{output}");
    }
}
