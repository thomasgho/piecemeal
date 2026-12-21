//! Deciding a history again under another catalog.
//!
//! A catalog says what every recorded edge meant, so it cannot be swapped under a ledger.
//! It can be put to the whole history: every grant that was approved is worked out again
//! from the endpoints it was decided from, in order, and must be approved again.

use super::adapter::{beyond_release_ever, note, retire};
use super::record::{Event, Record};
use super::{Failure, edges};
use crate::admission::{Gate, Grant, Ruling};
use crate::catalog::Catalog;
use crate::error::{self, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{Entry, History};
use crate::plan::Presence;
use std::fs;
use std::path::Path;

/// Decides one approved entry again, at the gate of the new ledger.
fn again(gate: &Gate, revision: usize, entry: &Entry) -> Result<()> {
    let Some(record) = entry.basis.as_ref().and_then(Record::read) else {
        return error::invalid(format!(
            "revision {revision} was not decided from a policy, so it cannot be decided again"
        ));
    };
    let unresolved = |reason: String| {
        error::invalid(format!(
            "under this catalog revision {revision} cannot be classified: {reason}"
        ))
    };
    let (policy, creating) = match (&record.event, record.policy()) {
        (Event::Granted { creating, .. }, Some(policy)) => (policy, *creating),
        // A release stands while the catalog still serves releases for its sink.
        (Event::Released { .. }, _) => {
            let noted = gate.note(&record.node, record.basis());
            return noted
                .map(drop)
                .or_else(|error| unresolved(error.to_string()));
        }
        // What the gateway reported is true under any catalog.
        (Event::Deleted { .. }, _) => return retire(gate, &record).map(drop),
        _ => return note(gate, &record).map(drop),
    };
    let edges = match edges(gate.catalog(), &record.node, &policy) {
        Ok(edges) => edges,
        Err(Failure::Unresolved(reason) | Failure::Invalid(reason)) => return unresolved(reason),
    };
    if let Some(reason) = beyond_release_ever(gate, &record.node, &edges)? {
        return unresolved(reason);
    }
    let grant = Grant {
        subject: record.node.clone(),
        presence: Presence::Any,
        typed: false,
        edges: edges.into_iter().collect(),
        basis: Some(record.basis()),
        // The ledger that results holds every creation the old one held.
        always: creating,
    };
    match gate.decide(&grant)? {
        Ruling::Approved { .. } | Ruling::Unaffected => Ok(()),
        Ruling::Unresolved(reason) => unresolved(reason),
        Ruling::Rejected { route, .. } => error::invalid(format!(
            "under this catalog revision {revision} would have been refused: {}",
            route.join(" → ")
        )),
    }
}

/// Decides a history again under a catalog and writes the result as a new ledger. An entry
/// that was rejected never took effect and is left out. The number of entries decided
/// again.
///
/// It stops at the first entry that the catalog would not have approved, and leaves no
/// ledger: something that is in force would have been refused.
pub fn rebase(kernel: Kernel, history: &History, catalog: Catalog, out: &Path) -> Result<usize> {
    if out.exists() {
        return error::invalid("there is a file here already");
    }
    let gate = Gate::new(kernel, catalog, out.to_path_buf());
    let approved = history
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| matches!(entry.decision, Decision::Approve(_)));
    let mut decided = 0;
    for (index, entry) in approved {
        if let Err(error) = again(&gate, index + 1, entry) {
            drop(gate);
            let _ = fs::remove_file(out);
            return Err(error);
        }
        decided += 1;
    }
    Ok(decided)
}
