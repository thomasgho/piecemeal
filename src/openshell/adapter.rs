//! Decides the operations of one OpenShell gateway and records what the gateway reports.

use super::events::{Basis, Event, RecordedEndpoint};
use super::reports::{self, Report};
use super::requests::{self, Request};
use super::state::{GatewayState, NameUse};
use super::{Policy, edges, unlisted_destinations};
use crate::catalog::Catalog;
use crate::decider::{Decider, Grant, Ruling, Transaction};
use crate::error::{self, Result};
use crate::kernel::Kernel;
use crate::ledger::History;
use crate::plan::ExpectedNode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

    /// What the gateway is to do when the interceptor cannot answer.
    pub fn failure_policy(self) -> &'static str {
        match self {
            Self::Advisory => "fail_open",
            Self::Enforcing => "fail_closed",
        }
    }
}

/// Who asks the gateway for an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller<'a> {
    Person,
    /// The sandbox with this id. The id is empty if the caller is not known to be a person
    /// and the gateway does not say which sandbox it is.
    Sandbox(&'a str),
}

/// Assumed for `Adapter::time_to_carry_out`.
const TIME_TO_CARRY_OUT: Duration = Duration::from_secs(60);

/// Only one adapter may decide for a gateway at a time, since only it knows which changes may
/// still be on their way. The command holds a lock for that. Others may record beside it that
/// sandboxes are gone, or releases.
pub struct Adapter {
    decider: Decider,
    mode: Mode,
    /// What the ledger's entries say. It is brought up to date in every transaction.
    state: Mutex<GatewayState>,
    /// When a person's change to a sandbox of each name was last allowed. See `reuse_delay`.
    last_changes: Mutex<HashMap<String, Instant>>,
    started: Instant,
    time_to_carry_out: Duration,
}

impl Adapter {
    /// Creates the ledger of a gateway. It exists from then on, also while no operation has
    /// been decided, so a ledger that is missing later has been lost.
    ///
    /// A ledger stays in the mode it was started in. In advisory mode the gateway carries out
    /// operations that were refused or could not be decided, so the ledger holds less than
    /// the sandboxes can reach, and nothing could be enforced from it later.
    pub fn start(kernel: Kernel, catalog: Catalog, path: PathBuf, mode: Mode) -> Result<Self> {
        // Without it two gateways with the same history would have the same head, by which
        // `prune` tells them apart.
        let id = uuid::Uuid::new_v4().to_string();
        let started = Event::LedgerStarted { mode, id };
        let first = |transaction: &mut Transaction| record_for_fleet(transaction, started);
        let (decider, _) = Decider::create(kernel, catalog, path, first)?;
        Ok(Self::new(decider, mode, GatewayState::default()))
    }

    /// Opens the ledger of a gateway, in the mode it was started in.
    pub fn open(kernel: Kernel, catalog: Catalog, path: PathBuf) -> Result<Self> {
        let decider = Decider::open(kernel, catalog, path)?;
        let mut state = GatewayState::default();
        decider.transaction(|transaction| state.apply(0, &transaction.history().entries))?;
        match state.mode {
            Some(mode) => Ok(Self::new(decider, mode, state)),
            None => error::ledger("the ledger was not started by serving a gateway"),
        }
    }

    fn new(decider: Decider, mode: Mode, state: GatewayState) -> Self {
        Self {
            decider,
            mode,
            state: Mutex::new(state),
            last_changes: Mutex::default(),
            started: Instant::now(),
            time_to_carry_out: TIME_TO_CARRY_OUT,
        }
    }

    /// Assumes another time for the gateway to carry out an operation. For tests.
    pub fn with_time_to_carry_out(self, time_to_carry_out: Duration) -> Self {
        Self {
            time_to_carry_out,
            ..self
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn catalog(&self) -> &Catalog {
        self.decider.catalog()
    }

    pub fn read_history<T>(&self, read: impl FnOnce(&History) -> T) -> Result<T> {
        self.decider.read_history(read)
    }

    /// The head the ledger had at a revision, if it has come that far.
    pub fn head_at(&self, revision: usize) -> Result<Option<String>> {
        self.decider.head_at(revision)
    }

    /// Runs `action` as one transaction of the ledger, with the state the ledger is in then.
    pub(super) fn transaction<T>(
        &self,
        action: impl FnOnce(&GatewayState, &mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let mut shared = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Taken out, so that an error leaves an empty state, which is then built up again.
        let mut state = std::mem::take(&mut *shared);
        let result = self.decider.transaction(|transaction| {
            let entries = &transaction.history().entries;
            // Only the new entries are read, so a decision does not become slower as the
            // ledger grows.
            match entries.get(state.revision..) {
                Some(new) => state.apply(state.revision, new)?,
                None => state.apply(0, entries)?,
            }
            action(&state, transaction)
        })?;
        *shared = state;
        Ok(result)
    }

    /// Decides an operation the gateway is about to carry out.
    pub fn decide(&self, method: &str, operation: &Value, caller: Caller) -> Result<Ruling> {
        match requests::read(method, operation) {
            Err(reason) => Ok(Ruling::Unresolved(reason.to_string())),
            Ok(Request::NothingNew) => Ok(Ruling::Unaffected),
            Ok(Request::Profiles(profiles)) => self.decide_profiles(&profiles),
            Ok(Request::Provider { provider, profile }) => self.decide_provider(provider, profile),
            Ok(Request::Access {
                sandbox_name,
                creating,
                policy,
            }) => self.decide_access(&sandbox_name, creating, &policy, caller),
        }
    }

    fn decide_access(
        &self,
        name: &str,
        creating: bool,
        policy: &Policy,
        caller: Caller,
    ) -> Result<Ruling> {
        if creating && caller != Caller::Person {
            return Ok(Ruling::Unresolved(
                "a sandbox may not create another: who it would be for is not known".into(),
            ));
        }
        self.transaction(|state, transaction| {
            if let Err(reason) = self.check_subject(state, name, creating, caller) {
                return Ok(Ruling::Unresolved(reason.to_string()));
            }
            let catalog = self.catalog();
            let node = state.node(name);
            let policy = with_provider_endpoints(catalog, state, &node, policy);
            let edges = policy.and_then(|policy| Ok((edges(catalog, &node, &policy)?, policy)));
            let (edges, policy) = match edges {
                Ok(found) => found,
                Err(reason) => return Ok(Ruling::Unresolved(reason.to_string())),
            };
            let basis = Basis::for_policy(&policy, &node, name, creating);
            let ruling = transaction.decide(&Grant {
                // A creation under a name that has a node already may be one the gateway
                // failed to carry out before. The node keeps what it was granted, which can
                // only lead to more refusals.
                expected_node: ExpectedNode::Either,
                typed_by_person: false,
                edges: edges.into_iter().collect(),
                basis: Some(basis.to_value()),
                // Every creation is counted. A sandbox that sends its policy back while it runs
                // adds nothing.
                always_record: creating || !state.was_allowed(&basis),
                subject: node,
            })?;
            let allowed = matches!(ruling, Ruling::Approved { .. } | Ruling::Unaffected);
            if !creating && caller == Caller::Person && allowed {
                self.remember_change(name);
            }
            Ok(ruling)
        })
    }

    /// Whether it is known which sandbox a request is about, and what it was given before.
    fn check_subject(
        &self,
        state: &GatewayState,
        name: &str,
        creating: bool,
        caller: Caller,
    ) -> Result<()> {
        if creating {
            let is_reused = state.node(name) != name;
            return match self.reuse_delay(name).filter(|_| is_reused) {
                Some(delay) => error::unresolved(format!(
                    "a change to the last sandbox named {name} may still be on its way, and \
                     would reach this one. Try again in {} s, or use another name",
                    delay.as_secs() + 1
                )),
                None => Ok(()),
            };
        }
        // What a change adds is decided together with everything the sandbox has. That is known
        // only for a sandbox whose creation the gateway reported. An allowed creation is not
        // enough: the gateway may have refused it because it already had a sandbox of that
        // name, with a policy nobody decided here.
        //
        // A sandbox sends its policy when it starts, which can be before the report. It is
        // refused then and sends it again.
        let is_known = match caller {
            Caller::Person => state.has_live_sandbox(name),
            Caller::Sandbox(id) => state.is_live(name, id),
        };
        match is_known {
            true => Ok(()),
            false => error::unresolved(format!(
                "the gateway has not reported creating {name} through this interceptor, so what \
                 it already reaches is not known. Delete it and create it again"
            )),
        }
    }

    /// How long to wait before a name may be given to another sandbox.
    ///
    /// The gateway looks up a sandbox by name when it carries out a person's change. If the
    /// sandbox was deleted and its name reused in the meantime, the change reaches the new
    /// sandbox. After a start any change may have been allowed the moment before. A sandbox's
    /// own change does not count, since the gateway checks its id.
    fn reuse_delay(&self, name: &str) -> Option<Duration> {
        let changes = self.last_changes.lock();
        let changes = changes.unwrap_or_else(PoisonError::into_inner);
        let last = changes.get(name).unwrap_or(&self.started);
        let left = self.time_to_carry_out.checked_sub(last.elapsed());
        left.filter(|left| !left.is_zero())
    }

    fn remember_change(&self, name: &str) {
        let changes = self.last_changes.lock();
        let mut changes = changes.unwrap_or_else(PoisonError::into_inner);
        changes.retain(|_, last| last.elapsed() < self.time_to_carry_out);
        changes.insert(name.to_string(), Instant::now());
    }

    /// The node an access request is about and the destinations it names that the catalog
    /// does not list. In a route they are all `public`.
    pub fn unlisted_destinations(
        &self,
        method: &str,
        operation: &Value,
    ) -> Option<(String, Vec<String>)> {
        let Ok(Request::Access {
            sandbox_name,
            policy,
            ..
        }) = requests::read(method, operation)
        else {
            return None;
        };
        let found = self.transaction(|state, _| {
            let node = state.node(&sandbox_name);
            let policy = with_provider_endpoints(self.catalog(), state, &node, &policy)?;
            let unlisted = unlisted_destinations(self.catalog(), &policy);
            Ok((node, unlisted))
        });
        found.ok()
    }

    /// Provider profiles add nothing to a sandbox by themselves, so there is no route to look
    /// for. What they name is recorded for when a provider with one is attached.
    fn decide_profiles(&self, profiles: &[(String, Vec<RecordedEndpoint>)]) -> Result<Ruling> {
        self.transaction(|state, transaction| {
            for (profile, endpoints) in profiles {
                if let Err(reason) = state.providers.check_profile(profile, endpoints) {
                    return Ok(Ruling::Unresolved(reason.to_string()));
                }
            }
            let mut ruling = Ruling::Unaffected;
            for (profile, endpoints) in profiles.iter().cloned() {
                if state.providers.widens_profile(&profile, &endpoints) {
                    let allowed = Event::ProfileAllowed { profile, endpoints };
                    ruling = Ruling::Approved {
                        revision: record_for_fleet(transaction, allowed)?,
                        newly_exposed: Vec::new(),
                    };
                }
            }
            Ok(ruling)
        })
    }

    fn decide_provider(&self, provider: String, profile: String) -> Result<Ruling> {
        self.transaction(|state, transaction| {
            if let Err(reason) = state.providers.check_provider(&provider, &profile) {
                return Ok(Ruling::Unresolved(reason.to_string()));
            }
            if state.providers.may_have_profile(&provider, &profile) {
                return Ok(Ruling::Unaffected);
            }
            let allowed = Event::ProviderAllowed { provider, profile };
            Ok(Ruling::Approved {
                revision: record_for_fleet(transaction, allowed)?,
                newly_exposed: Vec::new(),
            })
        })
    }

    /// Records what the gateway reports once it has carried out an operation. The revision
    /// that ended the grants of a deleted sandbox, if one did.
    pub fn observe(&self, method: &str, response: &Value) -> Result<Option<usize>> {
        let report = reports::read(method, response);
        self.transaction(|state, transaction| {
            match report {
                Report::SandboxCreated { name, id } => {
                    if state.is_new_report(&name, &id) {
                        let basis = Basis {
                            node: state.node(&name),
                            sandbox_name: name,
                            event: Event::SandboxCreated { id },
                        };
                        transaction.record_event(&basis.node, &basis.to_value())?;
                    }
                }
                Report::SandboxDeleted { id } => return record_deletion(state, transaction, id),
                Report::ProfilesImported(imports) => {
                    for (profile, hides_platform_profile) in imports {
                        let providers = &state.providers;
                        if providers.is_new_import_report(&profile, hides_platform_profile) {
                            record_for_fleet(transaction, Event::ProfileImported { profile })?;
                        }
                    }
                }
                Report::ProviderCreated { provider } => {
                    if state.providers.is_new_provider_report(&provider) {
                        record_for_fleet(transaction, Event::ProviderCreated { provider })?;
                    }
                }
                Report::Other => {}
            }
            Ok(None)
        })
    }

    /// Records that a sandbox is gone. The revision that ended its grants, if one did.
    pub fn sandbox_deleted(&self, id: &str) -> Result<Option<usize>> {
        self.transaction(|state, transaction| record_deletion(state, transaction, id.to_string()))
    }

    /// Records that the gateway has no sandbox under a name, if the name is still used as it was
    /// then. The revision this has.
    ///
    /// The caller has made sure that no earlier creation, or report of one, is still on its
    /// way: see `time_to_carry_out`.
    pub fn free_name(&self, name: &str, then: &NameUse) -> Result<Option<usize>> {
        self.transaction(|state, transaction| {
            if state.name_use(name) != *then {
                return Ok(None);
            }
            let basis = Basis {
                node: state.node(name),
                sandbox_name: name.to_string(),
                event: Event::NameFreed,
            };
            end_node(transaction, &basis)?;
            Ok(Some(transaction.history().entries.len()))
        })
    }

    /// How long the gateway may take to carry out what it was allowed to do, and to report it.
    pub fn time_to_carry_out(&self) -> Duration {
        self.time_to_carry_out
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        self.transaction(|state, transaction| {
            let history = transaction.history();
            // In advisory mode a creation that is rejected again is carried out and not
            // recorded again, so no name can be known to be free.
            let uncertain_names = match self.mode {
                Mode::Enforcing => state.uncertain_names(),
                Mode::Advisory => BTreeMap::new(),
            };
            Ok(Snapshot {
                revision: history.entries.len(),
                head: history.head.clone(),
                sandboxes: state.live_sandboxes(),
                uncertain_names,
            })
        })
    }
}

/// What a ledger holds at one revision.
pub struct Snapshot {
    pub revision: usize,
    pub head: String,
    /// The name of each sandbox that is not known to be deleted, by its id.
    pub sandboxes: BTreeMap<String, String>,
    /// The names that may be of any number of sandboxes, or none.
    pub uncertain_names: BTreeMap<String, NameUse>,
}

/// Records an event that is not about one sandbox. The revision it has.
pub(super) fn record_for_fleet(transaction: &mut Transaction, event: Event) -> Result<usize> {
    let basis = Basis {
        node: transaction.catalog().fleet().to_string(),
        sandbox_name: String::new(),
        event,
    };
    transaction.record_event(&basis.node, &basis.to_value())
}

fn record_deletion(
    state: &GatewayState,
    transaction: &mut Transaction,
    id: String,
) -> Result<Option<usize>> {
    let Some(name) = state.name_of(&id) else {
        return Ok(None);
    };
    let name_shared = state.is_shared(name);
    let basis = Basis {
        node: state.node(name),
        sandbox_name: name.to_string(),
        event: Event::SandboxDeleted { id, name_shared },
    };
    if name_shared {
        transaction.record_event(&basis.node, &basis.to_value())?;
        return Ok(None);
    }
    end_node(transaction, &basis)
}

/// Ends a node, whose sandbox is gone. The revision that ended its grants, or none if it had
/// none. Its end is recorded either way.
pub(super) fn end_node(transaction: &mut Transaction, basis: &Basis) -> Result<Option<usize>> {
    let ended = transaction.end_grants(&basis.node, &basis.to_value())?;
    if ended.is_none() {
        transaction.record_event(&basis.node, &basis.to_value())?;
    }
    Ok(ended)
}

/// A policy with the endpoints its providers may add.
fn with_provider_endpoints(
    catalog: &Catalog,
    state: &GatewayState,
    node: &str,
    policy: &Policy,
) -> Result<Policy> {
    let mut whole = policy.clone();
    for provider in &policy.providers {
        let endpoints = state.providers.endpoints_of(provider)?;
        let endpoints = endpoints.iter().map(RecordedEndpoint::to_endpoint);
        let added = Policy::from_endpoints(endpoints.collect());
        // Checked for each provider alone, so that the message can say which one it is.
        edges(catalog, node, &added).map_err(|reason| {
            error::Error::unresolved(format!(
                "its provider {provider} may add what its profile was once allowed: {reason}"
            ))
        })?;
        whole.endpoints.extend(added.endpoints);
    }
    Ok(whole)
}
