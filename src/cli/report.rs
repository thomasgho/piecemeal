use piecemeal::decider::UNSAFE_FLOW;
use piecemeal::ledger::{Entry, History};
use piecemeal::openshell::Basis;
use piecemeal::{Change, Decision, Edge, Outcome, PROTOCOL};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

fn decision_text(step: usize, decision: &Decision) -> String {
    match decision {
        Decision::Approve(newly_exposed) if newly_exposed.is_empty() => {
            format!("{step}  APPROVE")
        }
        Decision::Approve(newly_exposed) => {
            let nodes = newly_exposed.join(", ");
            format!("{step}  APPROVE  Newly exposed: {nodes}")
        }
        Decision::Reject(route) => {
            format!("{step}  REJECT   {UNSAFE_FLOW}  {}", route.join(" → "))
        }
    }
}

/// A decision, as `--json` prints it.
#[derive(Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
enum DecisionJson<'a> {
    Approve {
        newly_exposed: &'a [String],
    },
    Reject {
        code: &'static str,
        route: &'a [String],
    },
}

impl<'a> From<&'a Decision> for DecisionJson<'a> {
    fn from(decision: &'a Decision) -> Self {
        match decision {
            Decision::Approve(newly_exposed) => Self::Approve { newly_exposed },
            Decision::Reject(route) => Self::Reject {
                code: UNSAFE_FLOW,
                route,
            },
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
    #[derive(Serialize)]
    struct Report<'a> {
        version: u32,
        protocol: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        baseline: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        head: Option<&'a str>,
        steps: Vec<DecisionJson<'a>>,
    }
    json!(Report {
        version: 1,
        protocol: PROTOCOL,
        baseline,
        head,
        steps: decisions.iter().map(DecisionJson::from).collect(),
    })
    .to_string()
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

/// What an entry was decided from, in the words of the adapter that recorded it.
fn basis_text(basis: &Value) -> String {
    match Basis::read(basis) {
        Some(basis) => basis.to_string(),
        None => basis.to_string(),
    }
}

/// Where each edge of a rejected revision's route came from.
fn route_text(revision: usize, route: &[(Edge, usize)]) -> Vec<String> {
    let step = |(index, ([from, to], granted)): (usize, &(Edge, usize))| {
        let label = if index == 0 { "Route   " } else { "        " };
        let origin = match *granted == revision {
            true => "requested here".to_string(),
            false => format!("granted at revision {granted}"),
        };
        format!("{label} {from} → {to}  {origin}")
    };
    route.iter().enumerate().map(step).collect()
}

pub(super) fn entry_text(revision: usize, entry: &Entry, file: &Path, history: &History) -> String {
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
    if let Some(route) = history.route_with_revisions(revision) {
        lines.extend(route_text(revision, &route));
    }
    lines.join("\n")
}

pub(super) fn entry_json(revision: usize, entry: &Entry, history: &History) -> String {
    #[derive(Serialize)]
    struct RouteEdge {
        edge: Edge,
        granted_at: usize,
    }

    #[derive(Serialize)]
    struct Report<'a> {
        version: u32,
        revision: usize,
        change: &'a Change,
        #[serde(flatten)]
        decision: DecisionJson<'a>,
        #[serde(skip_serializing_if = "Option::is_none")]
        route_edges: Option<Vec<RouteEdge>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        basis: Option<&'a Value>,
    }
    let edge = |(edge, granted_at)| RouteEdge { edge, granted_at };
    let route = history.route_with_revisions(revision);
    json!(Report {
        version: 1,
        revision,
        change: &entry.change,
        decision: DecisionJson::from(&entry.decision),
        route_edges: route.map(|route| route.into_iter().map(edge).collect()),
        basis: entry.basis.as_ref(),
    })
    .to_string()
}
