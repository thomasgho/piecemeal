use piecemeal::decider::UNSAFE_FLOW;
use piecemeal::ledger::{Entry, History, Verified};
use piecemeal::openshell::{Basis, Remedies};
use piecemeal::{Change, Decision, Edge, PROTOCOL};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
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

pub(super) fn steps_text(title: String, first: usize, decisions: &[Decision]) -> String {
    let steps = decisions
        .iter()
        .enumerate()
        .map(|(index, decision)| decision_text(first + index, decision));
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

pub(super) fn status_text(file: &Path, ledger: &Verified) -> String {
    let history = &ledger.history;
    let count = history.entries.len();
    let grants = edges(&ledger.grants);
    let mut lines = vec![
        format!("Ledger   {} · revision {count}", file.display()),
        format!("Head     {}", history.head),
        format!("Sources  {}", history.sources.join(", ")),
        format!("Sinks    {}", history.sinks.join(", ")),
        format!("Exposed  {}", ledger.exposed.join(", ")),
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

pub(super) fn status_json(ledger: &Verified) -> String {
    let history = &ledger.history;
    json!({
        "version": 1,
        "protocol": PROTOCOL,
        "revision": history.entries.len(),
        "head": history.head,
        "sources": history.sources,
        "sinks": history.sinks,
        "exposed": ledger.exposed,
        "grants": ledger.grants,
    })
    .to_string()
}

fn basis_text(basis: &Value) -> String {
    match Basis::read(basis) {
        Some(basis) => basis.to_string(),
        None => basis.to_string(),
    }
}

/// The label on the first line only.
fn labelled(label: &str, lines: impl IntoIterator<Item = String>) -> Vec<String> {
    let blank = " ".repeat(label.len());
    let line = |(index, line)| format!("{} {line}", if index == 0 { label } else { &blank });
    lines.into_iter().enumerate().map(line).collect()
}

fn route_text(revision: usize, route: &[(Edge, usize)]) -> Vec<String> {
    let step = |([from, to], granted): &(Edge, usize)| {
        let origin = if *granted == revision {
            "requested here".to_string()
        } else {
            format!("granted at revision {granted}")
        };
        format!("{from} → {to}  {origin}")
    };
    labelled("Route   ", route.iter().map(step))
}

fn remedies_text(remedies: &Remedies) -> Vec<String> {
    let mut lines = Vec::new();
    if remedies.nothing_needed {
        lines.push("if it were asked for again".to_string());
    }
    for left_out in &remedies.without {
        lines.push(format!("without {}", left_out.join(" and ")));
    }
    for sandbox in &remedies.once_deleted {
        lines.push(format!("once {sandbox} is deleted"));
    }
    if lines.is_empty() {
        lines.push("by no single step".to_string());
    }
    labelled("Allowed ", lines)
}

fn sessions_text(sessions: &BTreeMap<String, String>) -> Vec<String> {
    if sessions.is_empty() {
        return labelled("OpenClaw", ["lists none of these sandboxes".to_string()]);
    }
    let session = |(sandbox, session)| format!("{sandbox}  session {session}");
    labelled("OpenClaw", sessions.iter().map(session))
}

/// One revision, with what explains it.
pub(super) struct Explanation<'a> {
    pub(super) revision: usize,
    pub(super) entry: &'a Entry,
    pub(super) history: &'a History,
    pub(super) remedies: Option<&'a Remedies>,
    pub(super) sessions: Option<&'a BTreeMap<String, String>>,
}

impl Explanation<'_> {
    pub(super) fn text(&self, file: &Path) -> String {
        let Self {
            revision,
            entry,
            history,
            remedies,
            sessions,
        } = *self;
        let (verb, changed) = match &entry.change {
            Change::Add(changed) => ("add", changed),
            Change::Remove(changed) => ("remove", changed),
        };
        let mut lines = vec![
            format!("Revision {revision} of {}", file.display()),
            if changed.is_empty() {
                "Change   none: recorded for what it was decided from".to_string()
            } else {
                format!("Change   {verb} {}", edges(changed).join(", "))
            },
        ];
        if let Some(basis) = &entry.basis {
            lines.push(format!("From     {}", basis_text(basis)));
        }
        lines.push(decision_text(revision, &entry.decision));
        if let Some(route) = history.route_with_revisions(revision) {
            lines.extend(route_text(revision, &route));
        }
        lines.extend(remedies.map(remedies_text).unwrap_or_default());
        lines.extend(sessions.map(sessions_text).unwrap_or_default());
        lines.join("\n")
    }

    pub(super) fn json(&self) -> String {
        let Self {
            revision,
            entry,
            history,
            remedies,
            sessions,
        } = *self;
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
            #[serde(skip_serializing_if = "Option::is_none")]
            allowed: Option<&'a Remedies>,
            #[serde(skip_serializing_if = "Option::is_none")]
            openclaw_sessions: Option<&'a BTreeMap<String, String>>,
        }
        let route = history.route_with_revisions(revision);
        json!(Report {
            version: 1,
            revision,
            change: &entry.change,
            decision: DecisionJson::from(&entry.decision),
            route_edges: route.map(|route| route
                .into_iter()
                .map(|(edge, granted_at)| RouteEdge { edge, granted_at })
                .collect()),
            basis: entry.basis.as_ref(),
            allowed: remedies,
            openclaw_sessions: sessions,
        })
        .to_string()
    }
}
