//! Deciding a history again under another catalog.
//!
//! A catalog says what every recorded edge meant, so it cannot be swapped under a ledger.
//! It can be put to the whole history: every grant that was approved is worked out again
//! from the endpoints it was decided from, in order, and must be approved again.

use super::adapter::{Mode, retire};
use super::record::{Event, Record};
use super::{Failure, edges};
use crate::admission::{Gate, Grant, Ruling};
use crate::catalog::Catalog;
use crate::error::{self, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{self, Entry, History, Ledger, Replay};
use crate::plan::Presence;
use std::collections::BTreeSet;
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

/// The nodes that may hold a secret by a history, and still could pass it on: not a sandbox
/// that is gone, and not a source, which another catalog may give another name.
fn exposed(kernel: &Kernel, history: &History) -> Result<Vec<String>> {
    let outcome = match history.replay(kernel)? {
        Replay::Consistent(outcome) => outcome,
        Replay::Diverged(reason) => {
            return error::ledger(format!("the ledger does not replay: {reason}"));
        }
    };
    let records =
        (history.entries.iter()).filter_map(|entry| entry.basis.as_ref().and_then(Record::read));
    let sandboxes: BTreeSet<String> = records
        .filter(|record| !record.sandbox.is_empty())
        .map(|record| record.node)
        .collect();
    let gone = |node: &String| sandboxes.contains(node) && history.grants(node).is_empty();
    let mut exposed = outcome.exposed;
    exposed.retain(|node| !gone(node) && !history.sources.contains(node));
    Ok(exposed)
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
/// ledger: something that is in force would have been refused. It does so too if a node
/// that may hold a secret no longer would. A catalog says what each place is now and is put
/// to a time when places were others, and what a node learned then it still knows.
pub fn rebase(
    kernel: Kernel,
    history: &History,
    catalog: Catalog,
    by: &str,
    out: &Path,
) -> Result<usize> {
    if out.exists() {
        return error::invalid("there is a file here already");
    }
    // What such a ledger refused went ahead, so leaving it out would be wrong, and it could
    // not be approved again either.
    let records = history
        .entries
        .iter()
        .filter_map(|entry| entry.basis.as_ref());
    if records.filter_map(Record::read).any(|record| {
        record.event
            == Event::Started {
                mode: Mode::Advisory,
            }
    }) {
        return error::invalid(
            "this ledger was started without enforcing, when operations that were refused \
             went ahead. Serve the new catalog from an empty state directory, on a fleet whose \
             sandboxes are new",
        );
    }
    let gate = Gate::new(kernel.clone(), catalog, out.to_path_buf());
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
        let rebased = Record {
            node: gate.catalog().fleet().to_string(),
            sandbox: String::new(),
            event: Event::Rebased {
                from: history.head.clone(),
                by: by.to_string(),
            },
        };
        gate.note(&rebased.node, &rebased.basis())?;
        let after = Ledger {
            path: out.to_path_buf(),
            head: None,
        };
        let after = ledger::verified(&kernel, &after)?.1.exposed;
        match exposed(&kernel, history)?
            .iter()
            .find(|node| !after.contains(node))
        {
            None => Ok(decided),
            Some(node) => error::invalid(format!(
                "by this history {node} may hold a secret, and under this catalog it would not. \
                 A secret or a store that moved keeps its name, with the place it was at under \
                 `also`"
            )),
        }
    };
    decide().inspect_err(|_| _ = fs::remove_file(out))
}
