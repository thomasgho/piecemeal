use super::adapter::{end_node, record, record_for_fleet};
use super::edges;
use super::events::{self, Basis, Event, Mode, RecordedEndpoint};
use crate::catalog::{Catalog, Place, Role};
use crate::decider::{Decider, Grant, Ruling, Transaction};
use crate::error::{self, Error, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{Entry, History, Replay};
use crate::plan::{Change, ExpectedNode};
use std::collections::BTreeSet;
use std::path::Path;

pub fn rebase(
    kernel: Kernel,
    history: &History,
    catalog: Catalog,
    by: &str,
    out: &Path,
) -> Result<usize> {
    let events: Vec<Event> = history
        .entries
        .iter()
        .filter_map(|entry| entry.basis.as_ref())
        .filter_map(Basis::read)
        .map(|basis| basis.event)
        .collect();
    if events
        .iter()
        .any(|event| matches!(event, Event::LedgerStarted { mode, .. } if *mode == Mode::Advisory))
    {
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
            exposed: exposed_places
                .iter()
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
    let approved = history
        .entries
        .iter()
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
    let catalog = Catalog::from_recorded(text)?;
    Ok(catalog
        .places()
        .filter_map(|(place, role)| Some((place.clone(), role.node()?.to_string())))
        .filter(|(place, node)| {
            before.contains(place) || (outcome.exposed.contains(node) && reached.contains(node))
        })
        .collect())
}

/// Compares places rather than nodes, whose names a catalog can change.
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
            return record(transaction, &basis).map(drop);
        }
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
            return record(transaction, &basis).map(drop);
        }
    }
    let edges = edges(transaction.catalog(), &basis.node, &basis.policy()).map_err(unresolved)?;
    let ruling = transaction.decide(&Grant {
        subject: basis.node.clone(),
        expected_node: ExpectedNode::Either,
        typed_by_person: false,
        edges: edges.into_iter().collect(),
        basis: Some(basis.to_value()),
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
