use piecemeal::ledger::{Entry, History};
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

pub(super) fn entry_text(revision: usize, file: &Path, entry: &Entry) -> String {
    let (verb, changed) = match &entry.change {
        Change::Add(changed) => ("add", changed),
        Change::Remove(changed) => ("remove", changed),
    };
    [
        format!("Revision {revision} of {}", file.display()),
        format!("Change   {verb} {}", edges(changed).join(", ")),
        decision_text(revision, &entry.decision),
    ]
    .join("\n")
}

pub(super) fn entry_json(revision: usize, entry: &Entry) -> String {
    let mut report = decision_json(&entry.decision);
    report["version"] = json!(1);
    report["revision"] = json!(revision);
    report["change"] = json!(entry.change);
    report.to_string()
}
