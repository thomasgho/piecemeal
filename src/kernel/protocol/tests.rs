use super::{Decision, Outcome, Plan, Request};
use serde_json::{Value, json};

const REQUEST: &str = include_str!("../../../tests/fixtures/request.json");
const RESPONSE: &str = include_str!("../../../tests/fixtures/response.json");

fn plan() -> Plan {
    Plan::read(
        &b"version: 1
sources: [customer-data]
sinks: [public]
nodes: [writer, docs, publisher]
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
        Outcome {
            decisions: vec![
                Decision::Approve(names(&["writer"])),
                Decision::Approve(names(&[])),
                Decision::Approve(names(&["docs", "publisher"])),
                Decision::Reject(names(&path)),
            ],
            grants: vec![
                ["writer".into(), "docs".into()],
                ["docs".into(), "publisher".into()]
            ],
            exposed: names(&["customer-data", "writer", "docs", "publisher"]),
        }
    );
}

#[test]
fn malformed_responses_never_return_a_partial_result() {
    let plan = plan();
    let request = Request::new(&plan);
    let response = |decisions: Value| {
        let mut reply = json!({"protocol": "piecemeal/1", "grants": [], "exposed": []});
        reply["decisions"] = decisions;
        reply
    };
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
        json!({"reject": ["customer-data", "writer", "writer", "public"]}),
        json!({"reject": ["customer-data", "public", "public"]}),
        json!({"allow": []}),
    ] {
        let mut decisions = valid();
        decisions[3] = invalid;
        let output = response(json!(decisions)).to_string();
        assert!(request.decode(output.as_bytes()).is_err(), "{output}");
    }
    let mut reply = response(json!(valid()));
    for (field, invalid) in [
        ("protocol", json!("piecemeal/0")),
        ("decisions", json!(valid()[1..])),
        ("grants", json!([["writer", "stranger"]])),
        ("grants", json!([["writer"]])),
        ("exposed", json!(["stranger"])),
        ("extra", json!(0)),
    ] {
        let kept = reply[field].take();
        reply[field] = invalid;
        let output = reply.to_string();
        assert!(request.decode(output.as_bytes()).is_err(), "{output}");
        reply[field] = kept;
    }
    for missing in ["grants", "exposed"] {
        let mut reply = response(json!(valid()));
        reply.as_object_mut().unwrap().remove(missing);
        assert!(request.decode(reply.to_string().as_bytes()).is_err());
    }
    assert!(request.decode(b"invalid").is_err());
}

#[test]
fn a_route_through_another_sink_is_refused() {
    let plan = Plan::read(
        &b"version: 1\nsources: [s]\nsinks: [t, u]\nsteps:\n  - add: [[s, t], [t, u]]\n"[..],
    )
    .unwrap();
    let request = Request::new(&plan);
    let reply = |route: Value| {
        let decisions = json!([{"reject": route}]);
        json!({"protocol": "piecemeal/1", "decisions": decisions, "grants": [], "exposed": ["s"]})
            .to_string()
    };
    assert!(request.decode(reply(json!(["s", "t"])).as_bytes()).is_ok());
    assert!(
        request
            .decode(reply(json!(["s", "t", "u"])).as_bytes())
            .is_err()
    );
}
