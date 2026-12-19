use super::{Decision, Plan, Request};
use serde_json::{Value, json};

fn plan() -> Plan {
    Plan::read(
        &b"version: 1
sources: [secret]
sinks: [public]
steps:
  - add: [[secret, docs]]
  - remove: [[secret, docs]]
"[..],
    )
    .unwrap()
}

#[test]
fn names_are_local_and_indices_are_stable_across_changes() {
    let plan = plan();
    let request = Request::new(&plan);
    let line = request.encode().unwrap();
    assert_eq!(line.last(), Some(&b'\n'));
    assert_eq!(
        serde_json::from_slice::<Value>(&line).unwrap(),
        json!({
            "protocol": "piecemeal/1",
            "sources": [2],
            "sinks": [1],
            "steps": [
                {"add": [[2, 0]], "remove": []},
                {"add": [], "remove": [[2, 0]]}
            ]
        })
    );
    let output = br#"{"protocol":"piecemeal/1","decisions":[{"approve":[0]},{"approve":[]}]}"#;
    assert_eq!(
        request.decode(output).unwrap(),
        [
            Decision::Approve {
                newly_exposed: vec!["docs"]
            },
            Decision::Approve {
                newly_exposed: vec![]
            },
        ]
    );
}

#[test]
fn malformed_responses_never_return_a_partial_result() {
    let plan = plan();
    let request = Request::new(&plan);
    for invalid in [
        json!({"approve": [3]}),
        json!({"reject": []}),
        json!({"reject": [2]}),
        json!({"reject": [0, 1]}),
        json!({"reject": [2, 0]}),
        json!({"reject": [2, 3, 1]}),
        json!({"allow": []}),
    ] {
        let output = json!({"protocol": "piecemeal/1", "decisions": [{"approve": []}, invalid]});
        assert!(
            request.decode(output.to_string().as_bytes()).is_err(),
            "{output}"
        );
    }
    for invalid in [
        r#"{"protocol":"piecemeal/0","decisions":[{"approve":[]},{"approve":[]}]}"#,
        r#"{"protocol":"piecemeal/1","decisions":[{"approve":[]}]}"#,
        r#"{"protocol":"piecemeal/1","decisions":[{"approve":[]},{"approve":[]}],"extra":0}"#,
        "invalid",
    ] {
        assert!(request.decode(invalid.as_bytes()).is_err(), "{invalid}");
    }
}
