use super::adapter::with_provider_endpoints;
use super::events::{Basis, policy_of};
use super::gateway::GatewayState;
use super::{Policy, edges};
use crate::catalog::Catalog;
use crate::decider::{Decider, ExpectedNode, Grant, Ruling};
use crate::error::Result;
use crate::graph::Edge;
use crate::kernel::Kernel;
use crate::ledger::{History, LedgerFile};
use serde::Serialize;
use serde_json::json;
use std::path::Path;
use std::slice;

/// What would let a refused request through now. Each was put to the kernel on its own.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Remedies {
    pub nothing_needed: bool,
    /// Each is what to leave out together.
    pub without: Vec<Vec<String>>,
    pub once_deleted: Vec<String>,
}

struct Trial<'a> {
    kernel: &'a Kernel,
    ledger: LedgerFile,
    catalog: Catalog,
    state: GatewayState,
    node: String,
}

impl Trial<'_> {
    fn edges(&self, policy: &Policy) -> Result<Vec<Edge>> {
        let whole = with_provider_endpoints(&self.catalog, &self.state, &self.node, policy)?;
        let edges = edges(&self.catalog, &self.node, &whole)?;
        Ok(edges.into_iter().collect())
    }

    fn ask(&self, policy: &Policy, deleted: Option<&str>) -> Result<Ruling> {
        let edges = match self.edges(policy) {
            Ok(edges) => edges,
            Err(reason) => return Ok(Ruling::Unresolved(reason.to_string())),
        };
        let path = Some(self.ledger.path.as_path());
        Decider::preview(self.kernel, &self.catalog, path, |transaction| {
            self.ledger.check_head(&transaction.history().head)?;
            if let Some(node) = deleted {
                transaction.end_grants(node, json!(null))?;
            }
            transaction.decide(&Grant {
                subject: self.node.clone(),
                expected_node: ExpectedNode::Either,
                typed_by_person: false,
                edges,
                basis: None,
                always_record: false,
            })
        })
    }

    fn is_allowed(&self, policy: &Policy, deleted: Option<&str>) -> Result<bool> {
        let ruling = self.ask(policy, deleted)?;
        Ok(matches!(
            ruling,
            Ruling::Approved { .. } | Ruling::Unaffected
        ))
    }

    /// The policy without whatever in it leads to or from the place, and what that was. What a
    /// provider added is recorded as an endpoint too, and goes with the provider.
    fn without(&self, basis: &Basis, place: &str) -> Result<(Policy, Vec<String>)> {
        let mut left = Policy::from_endpoints(Vec::new());
        let mut dropped = Vec::new();
        let touches = |part: &Policy| -> Result<bool> {
            Ok(self.edges(part)?.iter().flatten().any(|node| node == place))
        };
        for endpoint in basis.endpoints() {
            let part = policy_of(slice::from_ref(endpoint));
            if touches(&part)? {
                dropped.push(endpoint.to_string());
            } else {
                left.endpoints.extend(part.endpoints);
            }
        }
        for provider in basis.providers() {
            let mut part = Policy::from_endpoints(Vec::new());
            part.providers.push(provider.clone());
            if touches(&part)? {
                dropped.push(format!("the provider {provider}"));
            } else {
                left.providers.push(provider.clone());
            }
        }
        Ok((left, dropped))
    }
}

/// None if the revision is not a refusal of what a policy asked for, or if that can no longer be
/// asked for: the sandbox that was to be changed is gone, or the policy cannot be classified.
pub fn remedies(
    kernel: &Kernel,
    path: &Path,
    history: &History,
    revision: usize,
) -> Result<Option<Remedies>> {
    let refused = history.entry(revision).filter(|entry| !entry.is_approved());
    let (Some(basis), Some(catalog)) = (refused.and_then(Basis::of), history.catalog()) else {
        return Ok(None);
    };

    let mut state = GatewayState::default();
    state.apply(0, &history.entries)?;
    let node = state.node(&basis.sandbox_name);
    if node != basis.node && !basis.is_creation() {
        return Ok(None);
    }

    let trial = Trial {
        kernel,
        ledger: LedgerFile {
            path: path.to_path_buf(),
            expected_head: Some(history.head.clone()),
        },
        catalog: Catalog::from_recorded(catalog)?,
        state,
        node,
    };

    let policy = basis.policy();
    let mut found = Remedies::default();
    let route = match trial.ask(&policy, None)? {
        Ruling::Rejected { route, .. } => route,
        Ruling::Unresolved(_) => return Ok(None),
        Ruling::Approved { .. } | Ruling::Unaffected => {
            found.nothing_needed = true;
            return Ok(Some(found));
        }
    };

    // What breaks this route is not enough if another is open, and what does not is no use.
    for place in route.iter().filter(|place| **place != trial.node) {
        let (left, dropped) = trial.without(&basis, place)?;
        let is_new = !dropped.is_empty() && !found.without.contains(&dropped);
        if is_new && trial.is_allowed(&left, None)? {
            found.without.push(dropped);
        }
        if let Some(name) = trial.state.name_ended_by_deletion(place)
            && trial.is_allowed(&policy, Some(place))?
        {
            found.once_deleted.push(name.to_string());
        }
    }
    Ok(Some(found))
}
