//! Decides a gateway's operations and follows which sandbox each name stands for.

use super::names::Names;
use super::record::{Event, Reached, Record};
use super::request::{self, Committed, Proposal};
use super::{Failure, Policy, edges, unlisted};
use crate::admission::{Gate, Grant, Ruling, Turn};
use crate::catalog::Catalog;
use crate::error::{self, Result};
use crate::plan::Presence;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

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
    /// Which node each name stands for, as the ledger's entries add up to. Brought up to the
    /// ledger in every turn, so that a sandbox's deletion and the creation of the next one
    /// under its name are not taken in between each other.
    names: Mutex<Names>,
    /// When a person's change under each name was last let through.
    changed: Mutex<HashMap<String, Instant>>,
    opened: Instant,
    settles: Duration,
}

/// How long the gateway may take to carry out what it was let do, from when it was decided.
/// It looks a sandbox up by its name only then, so a change could reach the next sandbox that
/// has the name.
const SETTLES: Duration = Duration::from_secs(60);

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
    names.reported(sandbox, asking)
}

/// Ends a node's grants for a sandbox that is gone. The revision that ended them, if it held
/// any. The deletion is recorded either way.
pub(super) fn retire(turn: &mut Turn, record: &Record) -> Result<Option<usize>> {
    let ended = turn.retire(&record.node, &record.basis())?;
    if ended.is_none() {
        turn.note(&record.node, &record.basis())?;
    }
    Ok(ended)
}

impl Adapter {
    /// Opens the ledger to decide for a gateway. Also the number of entries it holds. One at a
    /// time may: what was let through a moment ago is known to it alone.
    ///
    /// A ledger is started for one mode and keeps to it. While nothing is enforced the
    /// gateway goes on with what is refused, with what could not be classified and with
    /// what it could not ask, so such a ledger holds less than the fleet does.
    pub fn open(gate: Gate, mode: Mode) -> Result<(Self, usize)> {
        gate.open()?;
        let adapter = Self::new(gate, mode);
        let entries = adapter.turn(|names, turn| {
            let entries = turn.history().map_or(0, |history| history.entries.len());
            match mode {
                Mode::Enforcing if names.unenforced => error::ledger(
                    "this ledger was started without enforcing, when operations that were \
                     refused went ahead. Enforce from an empty state directory, on a fleet \
                     whose sandboxes are new. A store that may hold a secret by now is listed \
                     as a secret",
                ),
                Mode::Advisory if entries == 0 => {
                    adapter.taken(turn, Event::Unenforced)?;
                    Ok(1)
                }
                Mode::Advisory if !names.unenforced => error::ledger(
                    "this ledger was not started by serving without --enforce, and doing so now \
                     would let operations go ahead that it does not hold. Serve without \
                     --enforce from an empty state directory",
                ),
                _ => Ok(entries),
            }
        })?;
        Ok((adapter, entries))
    }

    /// Opens a ledger that was started, in the mode it was started for, to take in what is gone
    /// beside the interceptor that decides.
    pub fn resume(gate: Gate) -> Result<Self> {
        gate.open()?;
        let adapter = Self::new(gate, Mode::Enforcing);
        let mode = match adapter.turn(|names, _| Ok(names.unenforced))? {
            true => Mode::Advisory,
            false => Mode::Enforcing,
        };
        Ok(Self { mode, ..adapter })
    }

    fn new(gate: Gate, mode: Mode) -> Self {
        Self {
            gate,
            mode,
            names: Mutex::default(),
            changed: Mutex::default(),
            opened: Instant::now(),
            settles: SETTLES,
        }
    }

    /// Takes the gateway to carry out what it was let do within another time.
    pub fn settling_in(self, settles: Duration) -> Self {
        Self { settles, ..self }
    }

    /// How long a name that was given back has to rest before another sandbox may have it. A
    /// change let through before this interceptor started is not known, and may have been
    /// the moment before.
    fn unsettled(&self, sandbox: &str) -> Option<Duration> {
        let changed = self.changed.lock().unwrap_or_else(PoisonError::into_inner);
        let last = changed.get(sandbox).unwrap_or(&self.opened);
        self.settles
            .checked_sub(last.elapsed())
            .filter(|left| !left.is_zero())
    }

    /// Notes that a change under a name was let through, whether or not it told anything.
    fn changing(&self, sandbox: &str) {
        let mut changed = self.changed.lock().unwrap_or_else(PoisonError::into_inner);
        changed.retain(|_, last| last.elapsed() < self.settles);
        changed.insert(sandbox.to_string(), Instant::now());
    }

    pub fn gate(&self) -> &Gate {
        &self.gate
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Takes a turn at the ledger, with the names as its entries add up to.
    fn turn<T>(&self, action: impl Fn(&Names, &mut Turn) -> Result<T>) -> Result<T> {
        self.gate
            .turn(|turn| {
                let mut kept = self.names.lock().unwrap_or_else(PoisonError::into_inner);
                // Taken out for as long as the turn may fail. What it read is then read again.
                let mut names = std::mem::take(&mut *kept);
                if let Some(history) = turn.history() {
                    // Only what was recorded since is read, so a decision does not cost the
                    // history.
                    let from = match names.taken <= history.entries.len() {
                        true => names.taken,
                        false => 0,
                    };
                    names.resume(from, &history.entries[from..])?;
                }
                let done = action(&names, turn)?;
                *kept = names;
                Ok(done)
            })
            // The ledger may not hold what the names were taken from if it was not written.
            .inspect_err(|_| {
                let mut kept = self.names.lock().unwrap_or_else(PoisonError::into_inner);
                *kept = Names::default();
            })
    }

    /// Decides one operation as a gateway hands it to an interceptor before committing it:
    /// reads it, works out what it would grant and puts that to the gate. `asking` is the
    /// id of the sandbox that asks, where a sandbox does.
    pub fn decide(&self, method: &str, operation: &Value, asking: Option<&str>) -> Result<Ruling> {
        let (sandbox, creating, policy) = match request::read(method, operation) {
            Ok(Proposal::Unaffected) => return Ok(Ruling::Unaffected),
            Ok(Proposal::Profiles(profiles)) => return self.profiles(&profiles),
            Ok(Proposal::Provider { provider, kind }) => return self.provider(&provider, &kind),
            Ok(Proposal::Grant {
                sandbox,
                creating,
                policy,
            }) => (sandbox, creating, policy),
            Err(Failure::Unresolved(reason) | Failure::Invalid(reason)) => {
                return Ok(Ruling::Unresolved(reason));
            }
        };
        if creating && asking.is_some() {
            return Ok(Ruling::Unresolved(
                "a sandbox may not create another: who it would be for is not known".into(),
            ));
        }
        self.turn(|names, turn| {
            let subject = names.node(&sandbox);
            let left = self
                .unsettled(&sandbox)
                .filter(|_| creating && subject != sandbox);
            if let Some(left) = left {
                return Ok(Ruling::Unresolved(format!(
                    "a change to the last sandbox named {sandbox} may still be on its way, and \
                     would reach this one. Try again in {} s, or use another name",
                    left.as_secs() + 1
                )));
            }
            let policy = match provided(self.gate.catalog(), names, &subject, &policy) {
                Ok(policy) => policy,
                Err(reason) => return Ok(Ruling::Unresolved(reason)),
            };
            let edges = match edges(self.gate.catalog(), &subject, &policy) {
                Ok(edges) => edges,
                Err(Failure::Unresolved(reason) | Failure::Invalid(reason)) => {
                    return Ok(Ruling::Unresolved(reason));
                }
            };
            // A change that comes this far names an endpoint or a provider.
            if !creating && !speaks_for(names, &sandbox, asking) {
                return Ok(Ruling::Unresolved(format!(
                    "the gateway has not reported creating {sandbox} through this interceptor, \
                     so what it already reaches is not known"
                )));
            }
            let record = policy.record(&subject, &sandbox, creating);
            let ruling = turn.decide(&Grant {
                basis: Some(record.basis()),
                subject,
                // A name the ledger holds is a sandbox whose creation the gateway refused
                // after it was approved here, or one whose deletion was not reported. It
                // keeps what it was granted, which can only reject more.
                presence: Presence::Any,
                // The gateway keeps the sandbox's name, so it is taken exactly.
                typed: false,
                edges: edges.into_iter().collect(),
                // An endpoint or provider is recorded the first time the node is given it,
                // also where it adds no edge, since it may under another catalog. A running
                // sandbox sends its policy back, which tells nothing.
                news: (creating && names.counts(&sandbox)) || !names.knows(&record),
            })?;
            // The gateway holds a sandbox that asks to its own id, and a person to the name.
            let let_through = matches!(ruling, Ruling::Approved { .. } | Ruling::Unaffected);
            if !creating && asking.is_none() && let_through {
                self.changing(&sandbox);
            }
            Ok(ruling)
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
        let shown = self.turn(|names, _| {
            let node = names.node(&sandbox);
            let whole = provided(self.gate.catalog(), names, &node, &policy);
            Ok(whole.map(|policy| (node, unlisted(self.gate.catalog(), &policy))))
        });
        shown.ok()?.ok()
    }

    /// Takes in what provider profiles would reach. No sandbox has a provider that would
    /// bring it more by this, so there is nothing to decide yet.
    fn profiles(&self, profiles: &[(String, Vec<Reached>)]) -> Result<Ruling> {
        self.turn(|names, turn| {
            let known = &names.providers;
            let refused = |(name, reached): &(String, Vec<Reached>)| {
                let changed = known.may_reach(name, reached);
                changed.err()
            };
            if let Some(reason) = profiles.iter().find_map(refused) {
                return Ok(Ruling::Unresolved(reason));
            }
            let wider = profiles
                .iter()
                .filter(|(name, reached)| known.is_wider(name, reached));
            let mut ruling = Ruling::Unaffected;
            for (profile, endpoints) in wider.cloned() {
                ruling = self.taken(turn, Event::Profile { profile, endpoints })?;
            }
            Ok(ruling)
        })
    }

    /// Takes in which profile a provider is of.
    fn provider(&self, provider: &str, kind: &str) -> Result<Ruling> {
        self.turn(|names, turn| {
            if let Err(reason) = names.providers.may_be(provider, kind) {
                return Ok(Ruling::Unresolved(reason));
            }
            if names.providers.is_of(provider, kind) {
                return Ok(Ruling::Unaffected);
            }
            let (provider, kind) = (provider.to_string(), kind.to_string());
            self.taken(turn, Event::Provider { provider, kind })
        })
    }

    /// Records what is not about one sandbox, for the fleet.
    fn taken(&self, turn: &mut Turn, event: Event) -> Result<Ruling> {
        let record = Record {
            node: self.gate.catalog().fleet().to_string(),
            sandbox: String::new(),
            event,
        };
        Ok(Ruling::Approved {
            revision: turn.note(&record.node, &record.basis())?,
            newly_exposed: Vec::new(),
        })
    }

    /// Takes in what a gateway reports once it has committed an operation. The revision
    /// that ended a deleted sandbox's grants, if one did.
    pub fn observe(&self, method: &str, response: &Value) -> Result<Option<usize>> {
        let committed = request::committed(method, response);
        self.turn(|names, turn| match &committed {
            Committed::Created { sandbox, id } if names.is_news(sandbox, id) => {
                let record = Record {
                    node: names.node(sandbox),
                    sandbox: sandbox.clone(),
                    event: Event::Reported { id: id.clone() },
                };
                turn.note(&record.node, &record.basis())?;
                Ok(None)
            }
            Committed::Deleted { id } => gone(names, turn, id),
            Committed::Imported(profiles) => {
                for (profile, covers) in profiles {
                    if names.providers.awaits_import(profile, *covers) {
                        let profile = profile.clone();
                        self.taken(turn, Event::ProfileImported { profile })?;
                    }
                }
                Ok(None)
            }
            Committed::Provided { provider } if names.providers.awaits(provider) => {
                let provider = provider.clone();
                self.taken(turn, Event::ProviderCreated { provider })?;
                Ok(None)
            }
            _ => Ok(None),
        })
    }

    /// The sandboxes the ledger holds, by the ids the gateway reported, with how many entries
    /// say so and the head they lead to.
    pub fn standing(&self) -> Result<Standing> {
        self.turn(|names, turn| {
            let history = turn.history();
            Ok(Standing {
                revision: history.map_or(0, |history| history.entries.len()),
                head: history.map_or_else(String::new, |history| history.head.clone()),
                sandboxes: names.standing(),
            })
        })
    }

    /// The head the ledger had once it held this many entries.
    pub fn head_at(&self, revision: usize) -> Result<Option<String>> {
        self.gate.head_at(revision)
    }

    /// Takes in that a sandbox is gone. The revision that ended its grants, if one did.
    pub fn gone(&self, id: &str) -> Result<Option<usize>> {
        self.turn(|names, turn| gone(names, turn, id))
    }
}

/// What a ledger holds of a gateway at some revision.
pub struct Standing {
    pub revision: usize,
    pub head: String,
    /// The id of each sandbox and the name it was reported under.
    pub sandboxes: BTreeMap<String, String>,
}

fn gone(names: &Names, turn: &mut Turn, id: &str) -> Result<Option<usize>> {
    let Some((sandbox, alone)) = names.bound(id) else {
        return Ok(None);
    };
    let id = id.to_string();
    let record = Record {
        node: names.node(sandbox),
        sandbox: sandbox.to_string(),
        event: match alone {
            true => Event::Deleted { id },
            false => Event::Gone { id },
        },
    };
    if alone {
        return retire(turn, &record);
    }
    turn.note(&record.node, &record.basis())?;
    Ok(None)
}

/// A policy with what the sandbox's providers add to it.
fn provided(
    catalog: &Catalog,
    names: &Names,
    node: &str,
    policy: &Policy,
) -> std::result::Result<Policy, String> {
    let mut whole = policy.clone();
    for provider in &policy.providers {
        let reached = names.providers.reach(provider)?;
        let added = Policy::of(reached.iter().map(Reached::endpoint).collect());
        // Said here, where it is known that it is not the policy that names the endpoint.
        if let Err(Failure::Unresolved(reason) | Failure::Invalid(reason)) =
            edges(catalog, node, &added)
        {
            return Err(format!(
                "its provider {provider} may add what its profile was once allowed: {reason}"
            ));
        }
        whole.endpoints.extend(added.endpoints);
    }
    Ok(whole)
}
