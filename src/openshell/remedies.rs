use super::events::Basis;
use crate::catalog::{Catalog, PUBLIC};
use crate::decider::{Decider, ExpectedNode, Grant, Ruling};
use crate::error::Result;
use crate::graph::Change;
use crate::kernel::{Decision, Kernel};
use crate::ledger::History;
use serde::Serialize;
use serde_json::json;
use std::path::Path;

/// What would let a refused change through now. Each was put to the kernel on its own.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Remedies {
    pub nothing_needed: bool,
    pub without: Vec<String>,
    pub once_deleted: Vec<String>,
}

/// None if the revision is not a refusal of what a policy asked for.
pub fn remedies(
    kernel: &Kernel,
    path: &Path,
    history: &History,
    revision: usize,
) -> Result<Option<Remedies>> {
    let index = revision.checked_sub(1);
    let Some(entry) = index.and_then(|index| history.entries.get(index)) else {
        return Ok(None);
    };
    let (Decision::Reject(route), Change::Add(requested), Some(basis), Some(catalog)) = (
        &entry.decision,
        &entry.change,
        entry.basis.as_ref().and_then(Basis::read),
        history.catalog(),
    ) else {
        return Ok(None);
    };
    let catalog = Catalog::from_recorded(catalog)?;
    let subject = &basis.node;
    let is_allowed = |without: Option<&String>, deleted: Option<&String>| {
        let edges = requested.iter();
        let edges = edges.filter(|edge| without.is_none_or(|place| !edge.contains(place)));
        let grant = Grant {
            subject: subject.clone(),
            expected_node: ExpectedNode::Either,
            typed_by_person: false,
            edges: edges.cloned().collect(),
            basis: None,
            always_record: false,
        };
        Decider::preview(kernel, &catalog, Some(path), |transaction| {
            if let Some(sandbox) = deleted {
                transaction.end_grants(sandbox, json!(null))?;
            }
            transaction.decide(&grant)
        })
        .map(|ruling| matches!(ruling, Ruling::Approved { .. } | Ruling::Unaffected))
    };
    let mut found = Remedies {
        nothing_needed: is_allowed(None, None)?,
        ..Remedies::default()
    };
    if found.nothing_needed {
        return Ok(Some(found));
    }
    let listed = [catalog.sources(), catalog.sinks(), catalog.nodes()].concat();
    for node in route.iter().filter(|node| *node != subject) {
        if listed.contains(node) || node == PUBLIC {
            let is_requested = requested.iter().any(|edge| edge.contains(node));
            if is_requested && is_allowed(Some(node), None)? {
                found.without.push(node.clone());
            }
        } else if is_allowed(None, Some(node))? {
            found.once_deleted.push(node.clone());
        }
    }
    Ok(Some(found))
}
