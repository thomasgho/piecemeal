use super::{Decision, Outcome, Plan, ReplayAnswer, Request};
use crate::plan::Change;

const REQUEST: &str = include_str!("../../../tests/fixtures/request.txt");
const RESPONSE: &str = include_str!("../../../tests/fixtures/response.txt");
const ROUTE: [&str; 5] = ["customer-data", "writer", "docs", "publisher", "public"];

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

fn decisions() -> Vec<Decision> {
    vec![
        Decision::Approve(names(&["writer"])),
        Decision::Approve(names(&[])),
        Decision::Approve(names(&["docs", "publisher"])),
        Decision::Reject(names(&ROUTE)),
    ]
}

#[test]
fn a_plan_is_written_as_the_fixture_request() {
    let plan = plan();
    assert_eq!(
        Request::new(&plan, &[]).unwrap().encode(),
        REQUEST.as_bytes()
    );
}

#[test]
fn the_fixture_response_is_read_as_its_decisions_and_state() {
    let plan = plan();
    assert_eq!(
        Request::new(&plan, &[])
            .unwrap()
            .decode(RESPONSE.as_bytes())
            .unwrap(),
        ReplayAnswer::Decided(Outcome {
            decisions: decisions(),
            grants: vec![
                ["writer".into(), "docs".into()],
                ["docs".into(), "publisher".into()]
            ],
            exposed: names(&["customer-data", "writer", "docs", "publisher"]),
        })
    );
}

#[test]
fn recorded_decisions_follow_their_steps_and_are_not_answered_again() {
    let plan = plan();
    let recorded = &decisions()[..2];
    let request = Request::new(&plan, recorded).unwrap();
    let sent = String::from_utf8(request.encode().to_vec()).unwrap();
    let first = "add customer-data writer\n";
    let second = "remove customer-data writer\n";
    assert_eq!(
        sent,
        REQUEST
            .replace(first, &format!("{first}approve writer\n"))
            .replace(second, &format!("{second}approve\n"))
    );
    let state = "grants writer docs docs publisher\nexposed customer-data writer docs publisher\n";
    let rest = format!(
        "approve docs publisher\nreject {}\n{state}",
        ROUTE.join(" ")
    );
    let answer = request.decode(format!("{sent}\n{rest}").as_bytes());
    let Ok(ReplayAnswer::Decided(outcome)) = answer else {
        panic!("expected decisions");
    };
    assert_eq!(outcome.decisions, decisions()[2..]);

    let diverged = format!("{sent}\ndiverged 2 approve writer\n");
    assert_eq!(
        request.decode(diverged.as_bytes()).unwrap(),
        ReplayAnswer::Diverged {
            revision: 2,
            decision: Decision::Approve(names(&["writer"])),
        }
    );
    for answer in [
        "diverged 0 approve",
        "diverged 3 approve",
        "diverged two approve",
        "diverged +2 approve writer",
        "diverged 02 approve writer",
        "diverged 2 approve",
        "diverged 2 approve writer\ngrants\nexposed",
    ] {
        let diverged = format!("{sent}\n{answer}\n");
        assert!(request.decode(diverged.as_bytes()).is_err(), "{answer}");
    }
    assert!(Request::new(&plan, &[decisions(), decisions()].concat()).is_err());
}

#[test]
fn a_name_that_would_be_read_as_something_else_is_never_sent() {
    let long = "a".repeat(161);
    for name in ["", "a b", "a\nadd a b", "a\tb", "caf\u{e9}", long.as_str()] {
        let name = name.to_string();
        let mut plan = plan();
        plan.sources[0] = name.clone();
        assert!(Request::new(&plan, &[]).is_err(), "source {name:?}");

        let mut plan = self::plan();
        plan.steps[0] = Change::Add(vec![["customer-data".into(), name.clone()]]);
        assert!(Request::new(&plan, &[]).is_err(), "step {name:?}");

        let plan = self::plan();
        let recorded = [Decision::Approve(vec![name.clone()])];
        assert!(Request::new(&plan, &recorded).is_err(), "decision {name:?}");
    }
}

#[test]
fn a_response_that_is_not_exactly_an_answer_is_refused() {
    let plan = plan();
    let request = Request::new(&plan, &[]).unwrap();
    assert!(request.decode(RESPONSE.as_bytes()).is_ok());
    let answer = RESPONSE.strip_prefix(REQUEST).unwrap();
    let route = ROUTE.join(" ");
    for (old, new) in [
        ("approve writer\n", "approve stranger\n"),
        ("approve writer\n", "allow writer\n"),
        ("approve writer\n", ""),
        ("approve writer\n", "approve writer\napprove\n"),
        (route.as_str(), "customer-data"),
        (route.as_str(), "writer public"),
        (route.as_str(), "customer-data writer"),
        (route.as_str(), "customer-data stranger public"),
        (route.as_str(), "customer-data writer writer public"),
        ("grants writer docs", "grants writer"),
        ("grants writer docs", "grants writer stranger"),
        ("exposed customer-data", "exposed stranger"),
        ("exposed customer-data", "shown customer-data"),
        ("publisher\nexposed", "publisher\n\nexposed"),
        ("docs publisher\n", "docs publisher"),
    ] {
        assert!(answer.contains(old), "{old}");
        let altered = format!("{REQUEST}{}", answer.replacen(old, new, 1));
        assert!(request.decode(altered.as_bytes()).is_err(), "{new:?}");
    }
    for understood in [
        REQUEST.replace("customer-data writer", "writer customer-data"),
        REQUEST.replace("add publisher public\n", ""),
        REQUEST.replace("piecemeal/1", "piecemeal/0"),
        REQUEST.replace("sinks public", "sinks  public"),
    ] {
        let altered = format!("{understood}{answer}");
        assert!(request.decode(altered.as_bytes()).is_err(), "{understood}");
    }
    assert!(request.decode(b"\xff").is_err());
}

#[test]
fn a_route_through_another_sink_is_refused() {
    let plan = Plan::read(
        &b"version: 1\nsources: [s]\nsinks: [t, u]\nsteps:\n  - add: [[s, t], [t, u]]\n"[..],
    )
    .unwrap();
    let request = Request::new(&plan, &[]).unwrap();
    let reply = |route: &str| {
        let sent = String::from_utf8(request.encode().to_vec()).unwrap();
        format!("{sent}\nreject {route}\ngrants\nexposed s\n")
    };
    assert!(request.decode(reply("s t").as_bytes()).is_ok());
    assert!(request.decode(reply("s t u").as_bytes()).is_err());
}
