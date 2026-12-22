use piecemeal::decider::{Ruling, UNSAFE_FLOW};
use piecemeal::ledger::{Entry, History, Verified};
use piecemeal::openshell::Basis;
use piecemeal::{Change, Decision, Edge, PROTOCOL};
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

fn ruled(ruling: &Ruling) -> Decision {
    match ruling {
        Ruling::Rejected { route, .. } => Decision::Reject(route.clone()),
        Ruling::Approved { newly_exposed, .. } => Decision::Approve(newly_exposed.clone()),
        Ruling::Unaffected | Ruling::Unresolved(_) => Decision::Approve(Vec::new()),
    }
}

pub(super) fn check_text(title: String, step: usize, ruling: &Ruling) -> String {
    format!("{title}\n{}", decision_text(step, &ruled(ruling)))
}

pub(super) fn check_json(baseline: Option<usize>, ruling: &Ruling) -> String {
    #[derive(Serialize)]
    struct Report<'a> {
        version: u32,
        protocol: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        baseline: Option<usize>,
        #[serde(flatten)]
        decision: DecisionJson<'a>,
    }
    let decision = ruled(ruling);
    json!(Report {
        version: 1,
        protocol: PROTOCOL,
        baseline,
        decision: DecisionJson::from(&decision),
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

/// One revision, with what explains it.
pub(super) struct Explanation<'a> {
    pub(super) revision: usize,
    pub(super) entry: &'a Entry,
    pub(super) history: &'a History,
}

impl Explanation<'_> {
    pub(super) fn text(&self, file: &Path) -> String {
        let Self {
            revision,
            entry,
            history,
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
        lines.join("\n")
    }

    pub(super) fn json(&self) -> String {
        let Self {
            revision,
            entry,
            history,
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
        })
        .to_string()
    }
}
