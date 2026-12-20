//! Decides a gateway's operations and follows which sandbox each name stands for.

use super::request::{self, Committed, Proposal};
use super::sandboxes::Sandboxes;
use super::{Failure, edges, unlisted};
use crate::admission::{Gate, Grant, Ruling};
use crate::error::{self, Result};
use crate::kernel::Decision;
use crate::ledger::History;
use crate::plan::Presence;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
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
    /// Held for the whole of a decision or an observation. A sandbox's deletion and the
    /// creation of the next one under its name must not be taken in between each other.
    sandboxes: Mutex<Sandboxes>,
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
fn speaks_for(sandboxes: &Sandboxes, name: &str, asking: Option<&str>) -> Result<bool> {
    Ok(match (sandboxes.reported(name)?, asking) {
        (Some(reported), Some(asking)) => reported == asking,
        (Some(_), None) => true,
        (None, _) => false,
    })
}

/// Where a ledger stands: its last revision and head, or nothing if it was not started.
pub(super) fn position(history: Option<&History>) -> String {
    history.map_or(String::new(), |history| {
        format!("{} {}", history.entries.len(), history.head)
    })
}

/// Has the record of names beside a ledger follow it through being decided again.
pub fn follow_rebase(names: &Path, before: &History, after: Option<&History>) -> Result<()> {
    Sandboxes::moved(names, &position(Some(before)), &position(after))
}

/// Whether an entry was recorded while nothing was enforced.
fn unenforced(history: &History) -> bool {
    let marked = |basis: &Value| basis["advisory"].as_bool() == Some(true);
    (history.entries.iter()).any(|entry| entry.basis.as_ref().is_some_and(marked))
}

/// The sandboxes under each name that the ledger records as deleted, by their ids.
fn deletions(history: &History) -> BTreeMap<String, Vec<String>> {
    let mut deleted: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in &history.entries {
        let Some(basis) = &entry.basis else { continue };
        let named = (basis["sandbox"].as_str(), basis["deleted"].as_str());
        if let (Some(name), Some(id), Decision::Approve(_)) = (named.0, named.1, &entry.decision) {
            deleted
                .entry(name.to_string())
                .or_default()
                .push(id.to_string());
        }
    }
    deleted
}

impl Adapter {
    /// Opens the ledger and the record of names beside it, at `sandboxes`. Also the number
    /// of entries the ledger holds, or none if it has not been started.
    pub fn open(gate: Gate, mode: Mode, sandboxes: &Path) -> Result<(Self, Option<usize>)> {
        let entries = gate.open()?;
        // While nothing is enforced the gateway goes on with what was refused or could not
        // be classified, and the ledger then holds less than the fleet does.
        if mode == Mode::Enforcing && gate.history(unenforced)? == Some(true) {
            return error::ledger(
                "this ledger was recorded without enforcing, when operations that were \
                 refused went ahead. Enforce from an empty state directory",
            );
        }
        let stands = gate.history(|history| position(Some(history)))?;
        let sandboxes = Sandboxes::open(sandboxes, &stands.unwrap_or_default())?;
        // The ledger says which sandboxes each name has had. A record of names that was
        // lost, or put back as it once was, is brought up to it.
        for (name, ids) in gate.history(deletions)?.unwrap_or_default() {
            sandboxes.deleted_before(&name, &ids)?;
        }
        let adapter = Self {
            gate,
            mode,
            sandboxes: Mutex::new(sandboxes),
        };
        Ok((adapter, entries))
    }

    pub fn gate(&self) -> &Gate {
        &self.gate
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Whether a deletion can still end grants: the record of names has followed the
    /// ledger without a gap.
    pub fn ends_grants(&self) -> Result<bool> {
        self.sandboxes().follows()
    }

    /// What a decision was made from, marked while nothing is enforced.
    fn noted(&self, basis: Value) -> Value {
        let mut basis = basis;
        if self.mode == Mode::Advisory {
            basis["advisory"] = Value::Bool(true);
        }
        basis
    }

    /// Notes in the record of names where the ledger stands after a decision or a report.
    fn stamp(&self, sandboxes: &Sandboxes) -> Result<()> {
        let stands = self.gate.history(|history| position(Some(history)))?;
        sandboxes.stamp(&stands.unwrap_or_default())
    }

    fn sandboxes(&self) -> MutexGuard<'_, Sandboxes> {
        self.sandboxes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
        let sandboxes = self.sandboxes();
        let subject = sandboxes.node(&sandbox)?;
        let edges = match edges(self.gate.catalog(), &subject, &policy) {
            Ok(edges) => edges,
            Err(failure) => return unresolved(failure),
        };
        let grant = Grant {
            basis: policy.basis(&subject).map(|basis| self.noted(basis)),
            subject,
            // A name the ledger holds is a sandbox whose creation the gateway refused
            // after it was approved here, or one whose deletion was not reported. It
            // keeps what it was granted, which can only reject more.
            presence: Presence::Any,
            // The gateway keeps the sandbox's name, so it is taken exactly.
            typed: false,
            edges: edges.into_iter().collect(),
        };
        // A change whose policy leads nowhere is let through for any sandbox.
        if !creating && grant.basis.is_some() && !speaks_for(&sandboxes, &sandbox, asking)? {
            return Ok(Ruling::Unresolved(format!(
                "the gateway has not reported creating {sandbox} through this interceptor, so \
                 what it already reaches is not known"
            )));
        }
        let ruling = self.gate.decide(&grant)?;
        // Only a creation the gateway is not told to deny can go ahead.
        let denied = matches!(ruling, Ruling::Rejected { .. } | Ruling::Unresolved(_));
        if creating && !(denied && self.mode == Mode::Enforcing) {
            sandboxes.creating(&sandbox)?;
        }
        self.stamp(&sandboxes)?;
        Ok(ruling)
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
        let node = self.sandboxes().node(&sandbox).ok()?;
        Some((node, unlisted(self.gate.catalog(), &policy)))
    }

    /// Takes in what a gateway reports once it has committed an operation. The revision
    /// that ended a deleted sandbox's grants, if one did.
    pub fn observe(&self, method: &str, response: &Value) -> Result<Option<usize>> {
        let sandboxes = self.sandboxes();
        match request::committed(method, response) {
            Committed::Created { sandbox, id } => sandboxes.bind(&sandbox, &id).map(|()| None),
            Committed::Deleted { id } => {
                let Some(deleted) = sandboxes.deleted(&id)? else {
                    return sandboxes.gone(&id).map(|()| None);
                };
                // The grants are ended first, in the ledger. If the name is not then moved
                // on here, the ledger's count of deletions moves it on at the next start.
                let basis = json!({"node": deleted.node, "sandbox": deleted.name, "deleted": id});
                let revision = self.gate.retire(&deleted.node, self.noted(basis))?;
                sandboxes.retire(&deleted.name, revision.is_some())?;
                self.stamp(&sandboxes)?;
                Ok(revision)
            }
            Committed::Other => Ok(None),
        }
    }
}
