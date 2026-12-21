//! Deciding a history again under another catalog.
//!
//! A catalog says what every recorded edge meant, so it cannot be swapped under a ledger.
//! It can be put to the whole history: every grant that was approved is worked out again
//! from the endpoints it was decided from, in order, and must be approved again.

use super::adapter::{Mode, record_for_fleet, retire};
use super::record::{Event, Record};
use super::{Failure, edges};
use crate::admission::{Gate, Grant, Ruling, Turn};
use crate::catalog::{Catalog, Class, Place};
use crate::error::{self, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{Entry, History, Replay};
use crate::plan::{Change, Presence};
use std::collections::BTreeSet;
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

/// What may hold a secret by a history that another catalog could forget.
struct Exposed {
    /// The places of the catalog it was decided with, with the node each belonged to.
    places: Vec<(Place, String)>,
    /// The sandboxes that are not known to be gone.
    sandboxes: Vec<String>,
}

impl Exposed {
    /// A place is what holds data, and the names of places are the catalog's. So exposure is
    /// carried from one catalog to the next by place: neither a store that is split in two
    /// nor one that was listed as a secret for a while comes out clean. A secret that no
    /// policy ever reached has passed nothing on, and may be dropped.
    fn read(kernel: &Kernel, history: &History) -> Result<Self> {
        let Some(text) = history.catalog() else {
            return error::invalid(
                "this ledger was not started with a catalog, so there is none to replace",
            );
        };
        let catalog = Catalog::from_recorded(text)?;
        let outcome = match history.replay(kernel)? {
            Replay::Consistent(outcome) => outcome,
            Replay::Diverged(reason) => {
                return error::ledger(format!("the ledger does not replay: {reason}"));
            }
        };
        let approved =
            (history.entries.iter()).filter(|entry| matches!(entry.decision, Decision::Approve(_)));
        let edges = approved.flat_map(|entry| {
            let (Change::Add(edges) | Change::Remove(edges)) = &entry.change;
            edges
        });
        let reached: BTreeSet<&String> = edges.flatten().collect();
        let exposed: BTreeSet<&String> = (outcome.exposed.iter())
            .filter(|node| reached.contains(node))
            .collect();
        let places: Vec<(Place, String)> = catalog
            .places()
            .filter_map(|(place, class)| Some((place.clone(), class.node()?.to_string())))
            .filter(|(_, node)| exposed.contains(node))
            .collect();
        let listed: BTreeSet<&str> = catalog
            .places()
            .filter_map(|(_, class)| class.node())
            .collect();
        let sandboxes = exposed
            .into_iter()
            .filter(|node| !listed.contains(node.as_str()) && !history.grants(node).is_empty());
        Ok(Self {
            sandboxes: sandboxes.cloned().collect(),
            places,
        })
    }

    /// Fails if any of it would be taken for clean under a catalog that exposes these nodes.
    fn check(&self, catalog: &Catalog, exposed: &[String]) -> Result<()> {
        let lost = |((host, port), _): &&(Place, String)| {
            let node = catalog.find(host, *port).and_then(Class::node);
            !node.is_some_and(|node| exposed.iter().any(|name| name == node))
        };
        if let Some(((host, port), node)) = self.places.iter().find(lost) {
            return error::invalid(format!(
                "by this history {node} may hold a secret at {host}:{port}, and under this catalog \
                 that place would not. Keep it listed as part of {node}, under `also` if {node} \
                 has moved, or list it as a secret"
            ));
        }
        match self.sandboxes.iter().find(|node| !exposed.contains(node)) {
            Some(node) => error::invalid(format!(
                "by this history {node} may hold a secret, and under this catalog it would not"
            )),
            None => Ok(()),
        }
    }
}

/// Decides one approved entry again.
fn again(turn: &mut Turn, revision: usize, entry: &Entry) -> Result<()> {
    let Some(record) = entry.basis.as_ref().and_then(Record::read) else {
        return error::invalid(format!(
            "revision {revision} was not decided from a policy, so it cannot be decided again"
        ));
    };
    let unclassified = |reason: String| {
        error::unresolved(format!(
            "under this catalog revision {revision} cannot be classified: {reason}"
        ))
    };
    match &record.event {
        Event::Granted { .. } => {}
        Event::Released { to, served, .. } => {
            return match unserved(turn.catalog(), &record.node, to, served) {
                Some(reason) => unclassified(reason),
                None => turn.note(&record.node, &record.basis()).map(drop),
            };
        }
        // What the gateway reported is true under any catalog.
        Event::Deleted { .. } => return retire(turn, &record).map(drop),
        _ => return turn.note(&record.node, &record.basis()).map(drop),
    }
    let edges = match edges(turn.catalog(), &record.node, &record.policy()) {
        Ok(edges) => edges,
        Err(Failure::Unresolved(reason) | Failure::Invalid(reason)) => return unclassified(reason),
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
    match turn.decide(&grant)? {
        Ruling::Approved { .. } | Ruling::Unaffected => Ok(()),
        Ruling::Unresolved(reason) => unclassified(reason),
        Ruling::Rejected { route, .. } => error::invalid(format!(
            "under this catalog revision {revision} would have been refused: {}",
            route.join(" → ")
        )),
    }
}

/// Decides a history again under a catalog and writes the result as a new ledger, whole or
/// not at all. An entry that was rejected never took effect and is left out. The number of
/// entries decided again.
///
/// It stops at the first entry that the catalog would not have approved: something that is
/// in force would have been refused. It does so too if something that may hold a secret no
/// longer would. A catalog says what each place is now and is put to a time when places were
/// others, and what was learned then is still known.
pub fn rebase(
    kernel: Kernel,
    history: &History,
    catalog: Catalog,
    by: &str,
    out: &Path,
) -> Result<usize> {
    // What such a ledger refused went ahead, so leaving it out would be wrong, and it could
    // not be approved again either.
    let bases = history
        .entries
        .iter()
        .filter_map(|entry| entry.basis.as_ref());
    let advisory = Event::Started {
        mode: Mode::Advisory,
    };
    if bases
        .filter_map(Record::read)
        .any(|record| record.event == advisory)
    {
        return error::invalid(
            "this ledger was started without enforcing, when operations that were refused \
             went ahead. Serve the new catalog from an empty state directory, on a fleet whose \
             sandboxes are new",
        );
    }
    let before = Exposed::read(&kernel, history)?;
    let replay = |turn: &mut Turn| {
        let mut decided = 0;
        for (index, entry) in history.entries.iter().enumerate() {
            if matches!(entry.decision, Decision::Reject(_)) {
                continue;
            }
            again(turn, index + 1, entry)?;
            decided += 1;
        }
        let by = by.to_string();
        let from = history.head.clone();
        record_for_fleet(turn, Event::Rebased { from, by })?;
        let exposed = turn.exposed()?;
        before.check(turn.catalog(), &exposed)?;
        Ok(decided)
    };
    Gate::create(kernel, catalog, out.to_path_buf(), replay).map(|(_, decided)| decided)
}
