//! Deciding a history again under another catalog.
//!
//! A catalog says what every recorded edge meant, so it cannot be swapped under a ledger.
//! It can be put to the whole history: every grant that was approved is worked out again
//! from the endpoints it was decided from, in order, and must be approved again.

use super::adapter::retire;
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

/// Why a release does not stand under a catalog, if it does not. It was made for the place
/// its sink was. Its bytes may still be served where they were, and whoever reads them there
/// must be held to the sink.
fn unserved(catalog: &Catalog, node: &str, to: &str, served: &str) -> Option<String> {
    let sink = catalog.released().into_iter().find(|one| one.node == node);
    let now = |node: &str| catalog.place(node).unwrap_or_else(|| "gone".to_string());
    let sink = sink.map_or_else(|| "gone".to_string(), |released| now(&released.sink));
    let origin = now(node);
    (sink != to || origin != served).then(|| {
        format!(
            "it released an export for {to}, served from {served}, and the catalog now has them \
             at {sink} and {origin}. Keep both as they were, and name a new place as another sink"
        )
    })
}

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
    match &record.event {
        Event::Granted { .. } => {}
        Event::Released { to, served, .. } => {
            return match unserved(gate.catalog(), &record.node, to, served) {
                Some(reason) => unresolved(reason),
                None => gate.note(&record.node, &record.basis()).map(drop),
            };
        }
        // What the gateway reported is true under any catalog.
        Event::Deleted { .. } => return gate.turn(|turn| retire(turn, &record)).map(drop),
        _ => return gate.note(&record.node, &record.basis()).map(drop),
    }
    let policy = record.policy();
    let edges = match edges(gate.catalog(), &record.node, &policy) {
        Ok(edges) => edges,
        Err(Failure::Unresolved(reason) | Failure::Invalid(reason)) => return unresolved(reason),
    };
    let grant = Grant {
        subject: record.node.clone(),
        presence: Presence::Any,
        typed: false,
        edges: edges.into_iter().collect(),
        basis: Some(record.basis()),
        // Every entry told something when it was recorded, and may again under the next
        // catalog, so the ledger that results holds them all.
        news: true,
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
    // What such a ledger refused went ahead, so leaving it out would be wrong, and it could
    // not be approved again either.
    let records = history
        .entries
        .iter()
        .filter_map(|entry| entry.basis.as_ref());
    if records
        .filter_map(Record::read)
        .any(|record| record.event == Event::Unenforced)
    {
        return error::invalid(
            "this ledger was started without enforcing, when operations that were refused \
             went ahead. Serve the new catalog from an empty state directory, on a fleet whose \
             sandboxes are new",
        );
    }
    let gate = Gate::new(kernel, catalog, out.to_path_buf());
    let approved = history
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| matches!(entry.decision, Decision::Approve(_)));
    let decide = || {
        let mut decided = 0;
        for (index, entry) in approved {
            again(&gate, index + 1, entry)?;
            decided += 1;
        }
        Ok(decided)
    };
    decide().inspect_err(|_| _ = fs::remove_file(out))
}
