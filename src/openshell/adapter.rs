//! Decides a gateway's operations and follows which sandbox each name stands for.

use super::names::Names;
use super::record::{Event, Record};
use super::request::{self, Committed, Proposal};
use super::{Failure, beyond_release, edges, unlisted};
use crate::admission::{Gate, Grant, Ruling};
use crate::error::{self, Result};
use crate::ledger::History;
use crate::plan::{Edge, Presence};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every operation is allowed. What would have been refused is logged and recorded.
    Advisory,
    /// An operation that is rejected or unresolved is denied.
    Enforcing,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Advisory => "advisory",
            Self::Enforcing => "enforcing",
        }
    }

    /// What the gateway should do when this service cannot answer.
    pub fn failure_policy(self) -> &'static str {
        match self {
            Self::Advisory => "fail_open",
            Self::Enforcing => "fail_closed",
        }
    }
}

pub struct Adapter {
    gate: Gate,
    mode: Mode,
    /// Which node each name stands for, as the ledger's entries add up to. Held for the
    /// whole of a decision or a report, so that a sandbox's deletion and the creation of
    /// the next one under its name are not taken in between each other.
    names: Mutex<Names>,
}

/// Whether a change is to the sandbox the gateway reported creating under the name, asked
/// for by that sandbox or by someone who is not a sandbox. What a change grants is added
/// to what the sandbox was given before, and that is known only if every grant since its
/// creation was decided here. A sandbox that was there before may have a provider, a
/// template or a policy nobody decided, and an approved creation says nothing: the
/// gateway may have refused it for a sandbox it already had.
///
/// A sandbox sends its policy as it starts. Should that arrive before the gateway's
/// report it is refused, and the sandbox sends it again.
fn speaks_for(names: &Names, sandbox: &str, asking: Option<&str>) -> bool {
    match (names.reported(sandbox), asking) {
        (Some(reported), Some(asking)) => reported == asking,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Whether an entry was recorded while nothing was enforced.
fn unenforced(history: &History) -> bool {
    let records = history
        .entries
        .iter()
        .filter_map(|entry| entry.basis.as_ref());
    records
        .filter_map(Record::read)
        .any(|record| record.advisory)
}

/// Holds a node to the rule for what was released over all it was ever given: the edges it
/// would get, with those it has. Why they would break the rule, if they would.
pub(super) fn beyond_release_ever(
    gate: &Gate,
    node: &str,
    edges: &BTreeSet<Edge>,
) -> Result<Option<String>> {
    let catalog = gate.catalog();
    let from = |released: &str| [released.to_string(), node.to_string()];
    let mut reads = false;
    for (released, _) in catalog.released() {
        reads |= edges.contains(&from(released)) || gate.granted(&[from(released)])?;
    }
    if !reads {
        return Ok(None);
    }
    let mut all = edges.clone();
    all.extend(gate.grants(node)?);
    Ok(beyond_release(catalog, node, &all))
}

/// Puts to a gate something that grants nothing and is recorded for what it says.
pub(super) fn note(gate: &Gate, record: &Record) -> Result<Ruling> {
    gate.decide(&Grant {
        subject: record.node.clone(),
        presence: Presence::Any,
        typed: false,
        edges: Vec::new(),
        basis: Some(record.basis()),
        always: true,
    })
}

/// Ends a node's grants at a gate for a sandbox that is gone. The revision that ended
/// them, if it held any. The deletion is recorded either way.
pub(super) fn retire(gate: &Gate, record: &Record) -> Result<Option<usize>> {
    let ended = gate.retire(&record.node, record.basis())?;
    if ended.is_none() {
        note(gate, record)?;
    }
    Ok(ended)
}

impl Adapter {
    /// Opens the ledger. Also the number of entries it holds, or none if it has not been
    /// started.
    pub fn open(gate: Gate, mode: Mode) -> Result<(Self, Option<usize>)> {
        let entries = gate.open()?;
        // While nothing is enforced the gateway goes on with what was refused or could not
        // be classified, and the ledger then holds less than the fleet does.
        if mode == Mode::Enforcing && gate.history(unenforced)? == Some(true) {
            return error::ledger(
                "this ledger was recorded without enforcing, when operations that were \
                 refused went ahead. Enforce from an empty state directory",
            );
        }
        let adapter = Self {
            gate,
            mode,
            names: Mutex::default(),
        };
        Ok((adapter, entries))
    }

    pub fn gate(&self) -> &Gate {
        &self.gate
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The names, brought up to the ledger as it stands.
    fn names(&self) -> Result<MutexGuard<'_, Names>> {
        let mut names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        self.follow(&mut names)?;
        Ok(names)
    }

    fn follow(&self, names: &mut Names) -> Result<()> {
        let taken = names.taken;
        // Only what was recorded since is read, so a decision does not cost the history.
        let news = |history: &History| match history.entries.get(taken..) {
            Some(news) => (taken, news.to_vec()),
            None => (0, history.entries.clone()),
        };
        if let Some((from, news)) = self.gate.history(news)? {
            names.resume(from, &news);
        }
        Ok(())
    }

    fn record(&self, node: &str, sandbox: &str, event: Event) -> Record {
        Record {
            node: node.to_string(),
            sandbox: sandbox.to_string(),
            advisory: self.mode == Mode::Advisory,
            event,
        }
    }

    /// Decides one operation as a gateway hands it to an interceptor before committing it:
    /// reads it, works out what it would grant and puts that to the gate. `asking` is the
    /// id of the sandbox that asks, where a sandbox does.
    pub fn decide(&self, method: &str, operation: &Value, asking: Option<&str>) -> Result<Ruling> {
        let unresolved = |failure| {
            let (Failure::Unresolved(reason) | Failure::Invalid(reason)) = failure;
            Ok(Ruling::Unresolved(reason))
        };
        let (sandbox, creating, policy) = match request::read(method, operation) {
            Ok(Proposal::Unaffected) => return Ok(Ruling::Unaffected),
            Ok(Proposal::Grant {
                sandbox,
                creating,
                policy,
            }) => (sandbox, creating, policy),
            Err(failure) => return unresolved(failure),
        };
        let names = self.names()?;
        let subject = names.node(&sandbox);
        let edges = match edges(self.gate.catalog(), &subject, &policy) {
            Ok(edges) => edges,
            Err(failure) => return unresolved(failure),
        };
        if let Some(reason) = beyond_release_ever(&self.gate, &subject, &edges)? {
            return Ok(Ruling::Unresolved(reason));
        }
        let record = Record {
            advisory: self.mode == Mode::Advisory,
            ..policy.record(&subject, &sandbox, creating)
        };
        // A change that comes this far names an endpoint.
        if !creating && !speaks_for(&names, &sandbox, asking) {
            return Ok(Ruling::Unresolved(format!(
                "the gateway has not reported creating {sandbox} through this interceptor, so \
                 what it already reaches is not known"
            )));
        }
        // A creation counts each time, until the name may stand for two sandboxes and a
        // third changes nothing. Beyond that a policy is recorded the first time it is
        // given to the node: a running sandbox sends its policy back.
        let counts = creating && names.creations(&sandbox) < 2;
        let recorded = counts || !(policy.is_idle() || names.knows(&record));
        self.gate.decide(&Grant {
            basis: recorded.then(|| record.basis()),
            subject,
            // A name the ledger holds is a sandbox whose creation the gateway refused
            // after it was approved here, or one whose deletion was not reported. It
            // keeps what it was granted, which can only reject more.
            presence: Presence::Any,
            // The gateway keeps the sandbox's name, so it is taken exactly.
            typed: false,
            edges: edges.into_iter().collect(),
            always: counts,
        })
    }

    /// What `public` stands for in a route through the sandbox an operation is about: the
    /// sandbox's node and the destinations of the operation that the catalog does not list.
    pub fn unlisted(&self, method: &str, operation: &Value) -> Option<(String, Vec<String>)> {
        let Ok(Proposal::Grant {
            sandbox, policy, ..
        }) = request::read(method, operation)
        else {
            return None;
        };
        let node = self.names().ok()?.node(&sandbox);
        Some((node, unlisted(self.gate.catalog(), &policy)))
    }

    /// Takes in what a gateway reports once it has committed an operation. The revision
    /// that ended a deleted sandbox's grants, if one did.
    pub fn observe(&self, method: &str, response: &Value) -> Result<Option<usize>> {
        let names = self.names()?;
        Ok(match request::committed(method, response) {
            Committed::Created { sandbox, id } if names.is_news(&sandbox, &id) => {
                let event = Event::Reported { id };
                note(
                    &self.gate,
                    &self.record(&names.node(&sandbox), &sandbox, event),
                )?;
                None
            }
            Committed::Deleted { id } => {
                let Some(sandbox) = names.bound(&id).map(String::from) else {
                    return Ok(None);
                };
                let node = names.node(&sandbox);
                // Grants are ended only when the name can stand for no other sandbox:
                // exactly one creation under it was let through since it was last given
                // out. With two, the gateway may have gone on with either, or with one
                // after the other was deleted, and the grants of both went to one node.
                match names.creations(&sandbox) {
                    1 => retire(
                        &self.gate,
                        &self.record(&node, &sandbox, Event::Deleted { id }),
                    )?,
                    _ => {
                        note(
                            &self.gate,
                            &self.record(&node, &sandbox, Event::Gone { id }),
                        )?;
                        None
                    }
                }
            }
            Committed::Created { .. } | Committed::Other => None,
        })
    }
}
