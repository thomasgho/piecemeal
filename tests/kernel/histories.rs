use super::kernel;
use crate::support::command::{on_ledger, report, run};
use crate::support::random::Random;
use crate::support::{Scratch, strings};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::process::Command;

type Edge = (usize, usize);
type State = BTreeSet<usize>;

const SOURCES: [usize; 2] = [0, 1];
const SINKS: [usize; 2] = [4, 5];
const LABELS: [&str; 6] = ["a", "Z", "docs:v1", "git:/repo", "node-10", "node-2"];

struct Step {
    adds: bool,
    edges: Vec<Edge>,
}

impl Step {
    fn kind(&self) -> &'static str {
        if self.adds { "add" } else { "remove" }
    }
}

struct Decision {
    approved: bool,
    nodes: Vec<usize>,
}

/// Every set of nodes that could hold a secret, over all orders of transfers.
fn possible_states(initial: &BTreeSet<State>, edges: &BTreeSet<Edge>) -> BTreeSet<State> {
    let mut states = initial.clone();
    let mut pending: Vec<State> = initial.iter().cloned().collect();
    while let Some(state) = pending.pop() {
        for (from, to) in edges {
            if state.contains(from) && !state.contains(to) {
                let mut next = state.clone();
                next.insert(*to);
                if states.insert(next.clone()) {
                    pending.push(next);
                }
            }
        }
    }
    states
}

fn union(states: &BTreeSet<State>) -> State {
    states.iter().flatten().copied().collect()
}

fn check_route(route: &[usize], revisions: &[BTreeSet<Edge>]) {
    assert!(SOURCES.contains(&route[0]) && SINKS.contains(route.last().unwrap()));
    assert_eq!(route.iter().collect::<BTreeSet<_>>().len(), route.len());
    assert!(
        !route[..route.len() - 1]
            .iter()
            .any(|node| SINKS.contains(node))
    );
    let mut revision = 0;
    for pair in route.windows(2) {
        while !revisions[revision].contains(&(pair[0], pair[1])) {
            revision += 1;
            assert!(revision < revisions.len(), "{route:?}");
        }
    }
}

fn random_steps(random: &mut Random) -> Vec<Step> {
    (0..30)
        .map(|_| {
            let adds = random.below(2) == 0;
            let mut edges = BTreeSet::new();
            for _ in 0..=random.below(5) {
                edges.insert((random.below(6), random.below(6)));
            }
            let edges = edges.into_iter().collect();
            Step { adds, edges }
        })
        .collect()
}

fn shuffled_labels(random: &mut Random) -> Vec<&'static str> {
    let mut labels = LABELS.to_vec();
    for last in (1..labels.len()).rev() {
        labels.swap(last, random.below(last + 1));
    }
    labels
}

fn plan(steps: &[Step], labels: &[&str]) -> Value {
    let names = |nodes: &[usize]| nodes.iter().map(|node| labels[*node]).collect::<Vec<_>>();
    let steps: Vec<Value> = steps
        .iter()
        .map(|step| {
            let edges: Vec<_> = step
                .edges
                .iter()
                .map(|(from, to)| names(&[*from, *to]))
                .collect();
            json!({step.kind(): edges})
        })
        .collect();
    json!({
        "version": 1,
        "sources": names(&SOURCES),
        "sinks": names(&SINKS),
        "nodes": names(&[2, 3]),
        "steps": steps,
    })
}

fn ask_kernel(steps: &[Step], labels: &[&str]) -> Vec<Decision> {
    let names = |nodes: &[usize]| {
        let names: Vec<_> = nodes.iter().map(|node| labels[*node]).collect();
        names.join(" ")
    };
    let mut lines = vec![
        "piecemeal/1".to_string(),
        format!("sources {}", names(&SOURCES)),
        format!("sinks {}", names(&SINKS)),
    ];
    lines.extend(steps.iter().map(|step| {
        let nodes: Vec<usize> = step
            .edges
            .iter()
            .flat_map(|(from, to)| [*from, *to])
            .collect();
        format!("{} {}", step.kind(), names(&nodes))
    }));
    let request = lines.join("\n") + "\n";
    let checked = run(kernel().arg("check"), &request);
    assert!(checked.status.success());
    let checked = String::from_utf8(checked.stdout).unwrap();
    let answer: Vec<&str> = checked
        .strip_prefix(&format!("{request}\n"))
        .unwrap()
        .lines()
        .collect();

    let followed = run(kernel().arg("follow"), &(request + "state\n"));
    assert!(followed.status.success());
    let followed = String::from_utf8(followed.stdout).unwrap();
    let mut expected: Vec<&str> = lines[..3].iter().map(String::as_str).collect();
    for (line, decision) in lines[3..].iter().zip(&answer) {
        expected.extend([line.as_str(), decision]);
    }
    expected.extend(&answer[steps.len()..]);
    assert_eq!(followed.lines().collect::<Vec<_>>(), expected);

    answer[..steps.len()]
        .iter()
        .map(|line| {
            let mut words = line.split(' ');
            let approved = words.next() == Some("approve");
            let index = |name| labels.iter().position(|label| *label == name).unwrap();
            let nodes = words.map(index).collect();
            Decision { approved, nodes }
        })
        .collect()
}

fn expected_reports(decisions: &[Decision], labels: &[&str]) -> Vec<Value> {
    decisions
        .iter()
        .map(|decision| {
            let nodes: Vec<_> = decision.nodes.iter().map(|node| labels[*node]).collect();
            if decision.approved {
                json!({"decision": "approve", "newly_exposed": nodes})
            } else {
                json!({"decision": "reject", "code": "PM001", "route": nodes})
            }
        })
        .collect()
}

fn check_command(steps: &[Step], decisions: &[Decision], labels: &[&str]) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_piecemeal"));
    command.args(["check", "-", "--json"]);
    let output = run(&mut command, &plan(steps, labels).to_string());
    let rejected = decisions.iter().any(|decision| !decision.approved);
    assert_eq!(output.status.code(), Some(i32::from(rejected)));
    assert_eq!(
        report(&output)["steps"],
        json!(expected_reports(decisions, labels))
    );
}

fn check_ledger(
    random: &mut Random,
    steps: &[Step],
    decisions: &[Decision],
    labels: &[&str],
    exposed: &State,
    grants: &BTreeSet<Edge>,
) {
    let scratch = Scratch::new("pieces");
    let ledger = scratch.ledger();
    let mut recorded = Vec::new();
    let mut guard = strings(&["--create"]);
    while recorded.len() < steps.len() {
        let end = steps.len().min(recorded.len() + 1 + random.below(8));
        let piece = plan(&steps[recorded.len()..end], labels).to_string();
        let mut args = vec!["record", "-", "--json"];
        args.extend(guard.iter().map(String::as_str));
        let report = report(&on_ledger(&args, &ledger, &piece));
        assert_eq!(report["baseline"], recorded.len());
        guard = strings(&["--expected-head", report["head"].as_str().unwrap()]);
        recorded.extend(report["steps"].as_array().unwrap().clone());
    }
    assert_eq!(recorded, expected_reports(decisions, labels));

    let status = report(&on_ledger(&["status", "--json"], &ledger, ""));
    assert_eq!(status["revision"], steps.len());
    let names =
        |value: &Value| -> BTreeSet<String> { serde_json::from_value(value.clone()).unwrap() };
    let exposed = exposed.iter().map(|node| labels[*node].to_string());
    assert_eq!(names(&status["exposed"]), exposed.collect());
    let found: BTreeSet<[String; 2]> = serde_json::from_value(status["grants"].clone()).unwrap();
    let grants = grants
        .iter()
        .map(|(from, to)| [labels[*from], labels[*to]].map(String::from));
    assert_eq!(found, grants.collect());

    let saved = scratch.file("saved.json");
    let saved = saved.to_str().unwrap();
    assert!(
        on_ledger(&["audit", "save", "--out", saved], &ledger, "")
            .status
            .success()
    );
    let head = status["head"].as_str().unwrap();
    let verify = ["audit", "verify", saved, "--expected-head", head];
    assert!(on_ledger(&verify, &ledger, "").status.success());
}

fn check_history(seed: u64) {
    let mut random = Random::new(seed);
    let steps = random_steps(&mut random);
    let labels = shuffled_labels(&mut random);
    let decisions = ask_kernel(&steps, &labels);
    check_command(&steps, &decisions, &labels);

    let mut states = BTreeSet::from([State::from(SOURCES)]);
    let mut revisions = vec![BTreeSet::new()];
    for (step, decision) in steps.iter().zip(&decisions) {
        let mut edges = revisions.last().unwrap().clone();
        for edge in &step.edges {
            if step.adds {
                edges.insert(*edge);
            } else {
                edges.remove(edge);
            }
        }
        let candidates = possible_states(&states, &edges);
        let leaks = SINKS.iter().any(|sink| union(&candidates).contains(sink));
        assert_eq!(decision.approved, !leaks, "seed {seed}");
        if leaks {
            revisions.push(edges);
            check_route(&decision.nodes, &revisions);
            revisions.pop();
        } else {
            let new: State = &union(&candidates) - &union(&states);
            assert_eq!(decision.nodes.len(), new.len(), "seed {seed}");
            assert_eq!(decision.nodes.iter().copied().collect::<State>(), new);
            states = candidates;
            revisions.push(edges);
        }
    }
    if seed.is_multiple_of(4) {
        let grants = revisions.last().unwrap();
        check_ledger(
            &mut random,
            &steps,
            &decisions,
            &labels,
            &union(&states),
            grants,
        );
    }
}

#[test]
fn decisions_match_all_possible_transfers() {
    std::thread::scope(|scope| {
        for thread in 0..4 {
            scope.spawn(move || (thread..128).step_by(4).for_each(check_history));
        }
    });
}
