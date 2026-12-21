//! Decides a recorded history again under another catalog.
//!
//! A catalog says what each recorded place is, so a ledger cannot simply go on with another
//! one. Instead every approved request is decided again, from the endpoints it was made
//! for, and all of them must be approved again. The result is a new ledger.

use super::adapter::{Mode, end_node, record_for_fleet};
use super::edges;
use super::events::{self, Basis, Event, RecordedEndpoint};
use crate::catalog::{Catalog, Place, Role};
use crate::decider::{Decider, Grant, Ruling, Transaction};
use crate::error::{self, Error, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{Entry, History, Replay};
use crate::plan::{Change, ExpectedNode};
use std::collections::BTreeSet;
use std::path::Path;

/// Decides a history again under `catalog` and writes the result as a new ledger, whole or
/// not at all. How many entries it holds from before: a rejected one changed nothing and is
/// left out.
///
/// Fails if the catalog would have refused something that was approved, or would take a
/// place for clean that may hold a secret.
pub fn rebase(
    kernel: Kernel,
    history: &History,
    catalog: Catalog,
    by: &str,
    out: &Path,
) -> Result<usize> {
    // What an advisory ledger rejected took effect. Leaving it out would be wrong, and
    // deciding it again would reject it again.
    let bases = history
        .entries
        .iter()
        .filter_map(|entry| entry.basis.as_ref());
    let events: Vec<Event> = (bases.filter_map(Basis::read))
        .map(|basis| basis.event)
        .collect();
    let is_advisory = |event: &Event| matches!(event, Event::LedgerStarted { mode, .. } if *mode == Mode::Advisory);
    if events.iter().any(is_advisory) {
        return error::invalid(
            "this ledger was started in advisory mode, when operations that were refused went \
             ahead. Serve the new catalog from an empty state directory, on a fleet whose \
             sandboxes are new. List a store that may hold a secret by now as a secret",
        );
    }
    let exposed_places = exposed_places(&kernel, history, &events)?;
    let replay = |transaction: &mut Transaction| {
        let mut count = 0;
        for (index, entry) in history.entries.iter().enumerate() {
            if matches!(entry.decision, Decision::Approve(_)) {
                decide_again(transaction, index + 1, entry)?;
                count += 1;
            }
        }
        let rebased = Event::LedgerRebased {
            previous_head: history.head.clone(),
            by: by.to_string(),
            exposed: (exposed_places.iter())
                .map(|((host, port), _)| RecordedEndpoint {
                    host: host.clone(),
                    ports: vec![*port],
                })
                .collect(),
        };
        record_for_fleet(transaction, rebased)?;
        check_still_exposed(transaction, &exposed_places)?;
        Ok(count)
    };
    let (_, count) = Decider::create(kernel, catalog, out.to_path_buf(), replay)?;
    Ok(count)
}

/// The places that may hold a secret by a history, each with the node its catalog makes it.
///
/// A secret that no policy ever reached is not among them, unless it was exposed under an
/// earlier catalog. It has passed nothing on, so another catalog may leave it out.
fn exposed_places(
    kernel: &Kernel,
    history: &History,
    events: &[Event],
) -> Result<Vec<(Place, String)>> {
    let Some(text) = history.catalog() else {
        return error::invalid(
            "this ledger was not started with a catalog, so there is none to replace",
        );
    };
    let outcome = match history.replay(kernel)? {
        Replay::Consistent(outcome) => outcome,
        Replay::Invalid(reason) => {
            return error::ledger(format!("the ledger does not replay: {reason}"));
        }
    };
    let approved = (history.entries.iter())
        .filter(|entry| matches!(entry.decision, Decision::Approve(_)))
        .flat_map(|entry| {
            let (Change::Add(edges) | Change::Remove(edges)) = &entry.change;
            edges
        });
    let reached: BTreeSet<&String> = approved.flatten().collect();
    let mut before = BTreeSet::new();
    for event in events {
        if let Event::LedgerRebased { exposed, .. } = event {
            before.extend(events::places(exposed));
        }
    }
    let is_exposed = |(place, node): &(Place, String)| {
        before.contains(place) || (outcome.exposed.contains(node) && reached.contains(node))
    };
    let catalog = Catalog::from_recorded(text)?;
    let places = catalog
        .places()
        .filter_map(|(place, role)| Some((place.clone(), role.node()?.to_string())));
    Ok(places.filter(is_exposed).collect())
}

/// Fails if one of the places is no longer exposed under the transaction's catalog.
///
/// Places are compared and not nodes, because the names of nodes are the catalog's to give:
/// a store could be split in two, or be listed as a secret for a while, and come out clean.
/// Sandboxes need no check of their own. One that still exists keeps its edge from the place
/// it learned the secret from, so it is exposed if the place is.
fn check_still_exposed(transaction: &mut Transaction, places: &[(Place, String)]) -> Result<()> {
    let exposed = transaction.exposed()?;
    let catalog = transaction.catalog();
    for ((host, port), node) in places {
        let now = catalog.role_of(host, *port).and_then(Role::node);
        if !now.is_some_and(|now| exposed.iter().any(|name| name == now)) {
            return error::invalid(format!(
                "{node} may hold a secret at {host}:{port}, and this catalog would take that \
                 place for clean. Keep it listed as part of {node}, under `also` if {node} has \
                 moved, or list it as a secret"
            ));
        }
    }
    Ok(())
}

/// Records one approved entry in the new ledger, deciding it again if the catalog matters.
fn decide_again(transaction: &mut Transaction, revision: usize, entry: &Entry) -> Result<()> {
    let Some(basis) = entry.basis.as_ref().and_then(Basis::read) else {
        return error::invalid(format!(
            "revision {revision} was not decided from a policy, so it cannot be decided again"
        ));
    };
    let unresolved = |reason: Error| {
        Error::unresolved(format!(
            "under this catalog revision {revision} cannot be classified: {reason}"
        ))
    };
    match &basis.event {
        Event::AccessRequested { .. } => {}
        Event::NameFreed
        | Event::SandboxDeleted {
            name_shared: false, ..
        } => return end_node(transaction, &basis).map(drop),
        Event::ExportReleased {
            sink_address,
            served_from,
            ..
        } => {
            check_release(
                transaction.catalog(),
                &basis.node,
                sink_address,
                served_from,
            )
            .map_err(unresolved)?;
            return transaction
                .record_event(&basis.node, &basis.to_value())
                .map(drop);
        }
        // These happened, whatever the catalog says.
        Event::LedgerStarted { .. }
        | Event::LedgerRebased { .. }
        | Event::SandboxCreated { .. }
        | Event::SandboxDeleted {
            name_shared: true, ..
        }
        | Event::ProfileAllowed { .. }
        | Event::ProfileImported { .. }
        | Event::ProviderAllowed { .. }
        | Event::ProviderCreated { .. } => {
            return transaction
                .record_event(&basis.node, &basis.to_value())
                .map(drop);
        }
    }
    let edges = edges(transaction.catalog(), &basis.node, &basis.policy()).map_err(unresolved)?;
    let ruling = transaction.decide(&Grant {
        subject: basis.node.clone(),
        expected_node: ExpectedNode::Either,
        typed_by_person: false,
        edges: edges.into_iter().collect(),
        basis: Some(basis.to_value()),
        // The next rebase needs the entry too, even if it adds no edge now.
        always_record: true,
    })?;
    match ruling {
        Ruling::Approved { .. } | Ruling::Unaffected => Ok(()),
        Ruling::Unresolved(reason) => Err(unresolved(Error::unresolved(reason))),
        Ruling::Rejected { route, .. } => error::invalid(format!(
            "under this catalog revision {revision} would have been refused: {}",
            route.join(" → ")
        )),
    }
}

/// Fails if a release was made for another address of its sink, or was served from another
/// place, than the catalog has. The files were reviewed for that address only, and whoever
/// can read them where they were served must still be held to the sink.
fn check_release(
    catalog: &Catalog,
    release_point: &str,
    sink_address: &str,
    served_from: &str,
) -> Result<()> {
    let address = |node: &str| catalog.address_of(node).unwrap_or_else(|| "nowhere".into());
    let points = catalog.release_points();
    let sink = points.iter().find(|point| point.node == release_point);
    let sink_now = sink.map_or_else(|| "nowhere".into(), |point| address(&point.sink));
    let served_now = address(release_point);
    if sink_now == sink_address && served_now == served_from {
        return Ok(());
    }
    error::unresolved(format!(
        "it released an export for {sink_address}, served from {served_from}, and the catalog \
         now has them at {sink_now} and {served_now}. Keep both as they were, and name a new \
         place as another sink"
    ))
}
