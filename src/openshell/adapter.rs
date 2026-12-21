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
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Advisory,
    Enforcing,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Advisory => "advisory",
            Self::Enforcing => "enforcing",
        }
    }

    pub fn failure_policy(self) -> &'static str {
        match self {
            Self::Advisory => "fail_open",
            Self::Enforcing => "fail_closed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller<'a> {
    Person,
    Sandbox(&'a str),
}

/// How long the gateway may take to act on an approval.
const TIME_TO_CARRY_OUT: Duration = Duration::from_secs(60);

pub struct Adapter {
    decider: Decider,
    mode: Mode,
    state: Mutex<GatewayState>,
    last_changes: Mutex<HashMap<String, Instant>>,
    started: Instant,
    time_to_carry_out: Duration,
}

impl Adapter {
    pub fn start(kernel: Kernel, catalog: Catalog, path: PathBuf, mode: Mode) -> Result<Self> {
        let id = uuid::Uuid::new_v4().to_string();
        let started = Event::LedgerStarted { mode, id };
        let first = |transaction: &mut Transaction| record_for_fleet(transaction, started);
        let (decider, _) = Decider::create(kernel, catalog, path, first)?;
        Ok(Self::new(decider, mode, GatewayState::default()))
    }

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

    pub fn head_at(&self, revision: usize) -> Result<Option<String>> {
        self.decider.head_at(revision)
    }

    pub(super) fn transaction<T>(
        &self,
        action: impl FnOnce(&GatewayState, &mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let mut shared = self.state.lock();
        // An error leaves an empty state, which is rebuilt from the ledger.
        let mut state = std::mem::take(&mut *shared);
        let result = self.decider.transaction(|transaction| {
            let entries = &transaction.history().entries;
            match entries.get(state.revision..) {
                Some(new) => state.apply(state.revision, new)?,
                None => state.apply(0, entries)?,
            }
            action(&state, transaction)
        })?;
        *shared = state;
        Ok(result)
    }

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
                expected_node: ExpectedNode::Either,
                typed_by_person: false,
                edges: edges.into_iter().collect(),
                basis: Some(basis.to_value()),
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
        let is_known = match caller {
            Caller::Person => state.has_live_sandbox(name),
            Caller::Sandbox(id) => state.is_live(name, id),
        };
        if is_known {
            Ok(())
        } else {
            error::unresolved(format!(
                "the gateway has not reported creating {name} through this interceptor, so what \
                 it already reaches is not known. Delete it and create it again"
            ))
        }
    }

    /// The gateway resolves names late: a change approved for a deleted sandbox could reach the
    /// next one with its name.
    fn reuse_delay(&self, name: &str) -> Option<Duration> {
        let changes = self.last_changes.lock();
        let left = self
            .time_to_carry_out
            .checked_sub(changes.get(name).unwrap_or(&self.started).elapsed());
        left.filter(|left| !left.is_zero())
    }

    fn remember_change(&self, name: &str) {
        let mut changes = self.last_changes.lock();
        changes.retain(|_, last| last.elapsed() < self.time_to_carry_out);
        changes.insert(name.to_string(), Instant::now());
    }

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
                        record(transaction, &basis)?;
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

    pub fn sandbox_deleted(&self, id: &str) -> Result<Option<usize>> {
        self.transaction(|state, transaction| record_deletion(state, transaction, id.to_string()))
    }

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

    pub fn time_to_carry_out(&self) -> Duration {
        self.time_to_carry_out
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        self.transaction(|state, transaction| {
            let history = transaction.history();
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

pub struct Snapshot {
    pub revision: usize,
    pub head: String,
    pub sandboxes: BTreeMap<String, String>,
    pub uncertain_names: BTreeMap<String, NameUse>,
}

pub(super) fn record(transaction: &mut Transaction, basis: &Basis) -> Result<usize> {
    transaction.record_event(&basis.node, &basis.to_value())
}

pub(super) fn record_for_fleet(transaction: &mut Transaction, event: Event) -> Result<usize> {
    let basis = Basis {
        node: transaction.catalog().fleet().to_string(),
        sandbox_name: String::new(),
        event,
    };
    record(transaction, &basis)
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
        record(transaction, &basis)?;
        return Ok(None);
    }
    end_node(transaction, &basis)
}

pub(super) fn end_node(transaction: &mut Transaction, basis: &Basis) -> Result<Option<usize>> {
    let ended = transaction.end_grants(&basis.node, &basis.to_value())?;
    if ended.is_none() {
        record(transaction, basis)?;
    }
    Ok(ended)
}

fn with_provider_endpoints(
    catalog: &Catalog,
    state: &GatewayState,
    node: &str,
    policy: &Policy,
) -> Result<Policy> {
    let mut whole = policy.clone();
    for provider in &policy.providers {
        let endpoints = state.providers.endpoints_of(provider)?;
        let added = Policy::from_endpoints(
            endpoints
                .iter()
                .map(RecordedEndpoint::to_endpoint)
                .collect(),
        );
        edges(catalog, node, &added).map_err(|reason| {
            error::Error::unresolved(format!(
                "its provider {provider} may add what its profile was once allowed: {reason}"
            ))
        })?;
        whole.endpoints.extend(added.endpoints);
    }
    Ok(whole)
}
