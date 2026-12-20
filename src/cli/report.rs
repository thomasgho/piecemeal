use piecemeal::ledger::History;
use piecemeal::{Change, Decision, Edge, Outcome, PROTOCOL};
use serde_json::{Value, json};
use std::path::Path;

const UNSAFE_FLOW: &str = "PM001";

fn decision_text(step: usize, decision: &Decision) -> String {
    match decision {
        Decision::Approve(newly_exposed) if newly_exposed.is_empty() => {
            format!("{step}  APPROVE")
        }
        Decision::Approve(newly_exposed) => {
            let nodes = newly_exposed.join(", ");
            format!("{step}  APPROVE  Newly exposed: {nodes}")
        }
        Decision::Reject(witness) => {
            format!("{step}  REJECT   {UNSAFE_FLOW}  {}", witness.join(" → "))
        }
    }
}

fn decision_json(decision: &Decision) -> Value {
    match decision {
        Decision::Approve(newly_exposed) => {
            json!({"decision": "approve", "newly_exposed": newly_exposed})
        }
        Decision::Reject(witness) => {
            json!({"decision": "reject", "code": UNSAFE_FLOW, "witness": witness})
        }
    }
}

fn edges(edges: &[Edge]) -> Vec<String> {
    edges
        .iter()
        .map(|[from, to]| format!("{from} → {to}"))
        .collect()
}

pub(super) fn steps_text(title: String, baseline: usize, decisions: &[Decision]) -> String {
    let steps = decisions
        .iter()
        .enumerate()
        .map(|(index, decision)| decision_text(baseline + index + 1, decision));
    std::iter::once(title)
        .chain(steps)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn steps_json(
    baseline: Option<usize>,
    head: Option<&str>,
    decisions: &[Decision],
) -> String {
    let steps: Vec<_> = decisions.iter().map(decision_json).collect();
    let mut report = json!({"version": 1, "mode": "offline", "protocol": PROTOCOL, "steps": steps});
    if let Some(baseline) = baseline {
        report["baseline"] = json!(baseline);
    }
    if let Some(head) = head {
        report["head"] = json!(head);
    }
    report.to_string()
}

pub(super) fn status_text(file: &Path, history: &History, outcome: &Outcome) -> String {
    let count = history.entries.len();
    let grants = edges(&outcome.grants);
    let mut lines = vec![
        format!("Ledger   {} · revision {count}", file.display()),
        format!("Head     {}", history.head),
        format!("Sources  {}", history.sources.join(", ")),
        format!("Sinks    {}", history.sinks.join(", ")),
        format!("Exposed  {}", outcome.exposed.join(", ")),
        format!("Grants   {}", grants.first().map_or("none", String::as_str)),
    ];
    lines.extend(
        grants
            .iter()
            .skip(1)
            .map(|grant| format!("         {grant}")),
    );
    lines.join("\n")
}

pub(super) fn status_json(history: &History, outcome: &Outcome) -> String {
    json!({
        "version": 1,
        "protocol": PROTOCOL,
        "revision": history.entries.len(),
        "head": history.head,
        "sources": history.sources,
        "sinks": history.sinks,
        "exposed": outcome.exposed,
        "grants": outcome.grants,
    })
    .to_string()
}

/// What an entry was decided from, as an adapter recorded it.
fn basis_text(basis: &Value) -> String {
    if let Some(id) = basis["deleted"].as_str() {
        return format!("the deletion of sandbox {id}");
    }
    let Some(endpoints) = basis["endpoints"].as_array() else {
        return basis.to_string();
    };
    let place = |endpoint: &Value| {
        let ports = endpoint["ports"].as_array().into_iter().flatten();
        let ports: Vec<String> = ports.map(Value::to_string).collect();
        format!(
            "{}:{}",
            endpoint["host"].as_str().unwrap_or("?"),
            ports.join(",")
        )
    };
    let places: Vec<String> = endpoints.iter().map(place).collect();
    places.join(", ")
}

/// Where each edge of a rejected revision's route came from.
fn route_text(revision: usize, route: &[(Edge, usize)]) -> Vec<String> {
    let step = |(index, ([from, to], granted)): (usize, &(Edge, usize))| {
        let label = if index == 0 { "Route   " } else { "        " };
        let origin = match *granted == revision {
            true => "asked for here".to_string(),
            false => format!("granted at revision {granted}"),
        };
        format!("{label} {from} → {to}  {origin}")
    };
    route.iter().enumerate().map(step).collect()
}

pub(super) fn entry_text(revision: usize, file: &Path, history: &History) -> String {
    let entry = &history.entries[revision - 1];
    let (verb, changed) = match &entry.change {
        Change::Add(changed) => ("add", changed),
        Change::Remove(changed) => ("remove", changed),
    };
    let mut lines = vec![
        format!("Revision {revision} of {}", file.display()),
        match changed.is_empty() {
            true => "Change   none: recorded for what it was decided from".to_string(),
            false => format!("Change   {verb} {}", edges(changed).join(", ")),
        },
    ];
    if let Some(basis) = &entry.basis {
        lines.push(format!("From     {}", basis_text(basis)));
    }
    lines.push(decision_text(revision, &entry.decision));
    if let Some(route) = history.route(revision) {
        lines.extend(route_text(revision, &route));
    }
    lines.join("\n")
}

pub(super) fn entry_json(revision: usize, history: &History) -> String {
    let entry = &history.entries[revision - 1];
    let mut report = decision_json(&entry.decision);
    if let Some(route) = history.route(revision) {
        let step = |(edge, granted): &(Edge, usize)| json!({"edge": edge, "revision": granted});
        report["route"] = route.iter().map(step).collect();
    }
    report["version"] = json!(1);
    report["revision"] = json!(revision);
    report["change"] = json!(entry.change);
    if let Some(basis) = &entry.basis {
        report["basis"] = basis.clone();
    }
    report.to_string()
}
