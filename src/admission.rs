use crate::catalog::{Catalog, PUBLIC};
use crate::error::{self, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{History, Live};
use crate::plan::{Change, Edge, Origin, Plan, Presence, alike, validate_name};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

/// What an operation would grant, in the kernel's terms. An adapter makes one from the
/// requests of the system it adapts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The node the edges are granted to.
    pub subject: String,
    pub presence: Presence,
    /// Whether a person typed the subject's name, as opposed to a system that keeps it.
    pub typed: bool,
    pub edges: Vec<Edge>,
    /// What the edges were worked out from, which is recorded with the decision. A grant
    /// that is let through is recorded for it even where it adds no edge, so that the
    /// history can be decided again in full under another reading of what it was
    /// worked out from.
    pub basis: Option<serde_json::Value>,
    /// Whether the grant is recorded each time it is let through, and not only the first
    /// time the ledger sees what it was decided from. So is what an adapter counts.
    pub always: bool,
}

impl Grant {
    /// The plan that adds the edges to those in force. There is none for a grant that adds
    /// nothing and was worked out from nothing that needs recording. The subject joins the
    /// nodes the catalog names and must not be mistaken for one.
    pub fn plan(&self, catalog: &Catalog) -> Result<(Origin, Option<Plan>)> {
        let sources = catalog.sources();
        let mut sinks = catalog.sinks();
        sinks.push(PUBLIC.to_string());
        let mut nodes = catalog.nodes();

        let subject = &self.subject;
        validate_name(subject)?;
        let same = |name: &&String| match self.typed {
            true => alike(name) == alike(subject),
            false => *name == subject,
        };
        if let Some(other) = sources.iter().chain(&sinks).chain(&nodes).find(same) {
            return error::ledger(format!(
                "{subject} is too close to {other}, which the catalog names"
            ));
        }
        nodes.push(subject.clone());

        let origin = Origin {
            catalog: catalog.digest().to_string(),
            subject: subject.clone(),
            presence: self.presence,
            typed: self.typed,
            basis: self.basis.clone(),
        };
        if self.edges.is_empty() && self.basis.is_none() {
            return Ok((origin, None));
        }
        let change = Change::Add(self.edges.clone());
        let plan = Plan::changing(sources, sinks, nodes, change, origin.clone())?;
        Ok((origin, Some(plan)))
    }
}

/// What was decided about one grant.
#[derive(Debug, PartialEq, Eq)]
pub enum Ruling {
    /// Nothing new would be granted and nothing new was learned of the subject, so nothing
    /// was recorded.
    Unaffected,
    Approved {
        revision: usize,
        newly_exposed: Vec<String>,
    },
    /// A route from a source to a sink that the grant would complete.
    Rejected { revision: usize, route: Vec<String> },
    /// The grant cannot be put to the ledger as it stands. Nothing is assumed and nothing
    /// was recorded.
    Unresolved(String),
}

/// The gate's hold on its ledger.
#[derive(Default)]
struct Held {
    live: Option<Live>,
    /// How many entries the ledger last held here, and their head. A file that no longer
    /// holds them has forgotten grants, so it is not recorded to.
    seen: Option<(usize, String)>,
}

impl Held {
    fn keep(&mut self, live: Option<Live>) {
        if let Some(live) = &live {
            let history = live.history();
            self.seen = Some((history.entries.len(), history.head.clone()));
        }
        self.live = live;
    }
}

/// Decides grants against one ledger, one at a time.
pub struct Gate {
    kernel: Kernel,
    catalog: Catalog,
    ledger: PathBuf,
    /// Holding the ledger is what makes the gate its one writer in this process.
    held: Mutex<Held>,
}

impl Gate {
    /// The ledger is started by the first grant that is recorded.
    pub fn new(kernel: Kernel, catalog: Catalog, ledger: PathBuf) -> Self {
        Self {
            kernel,
            catalog,
            ledger,
            held: Mutex::default(),
        }
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Opens the ledger and has the kernel decide its history again. The number of entries
    /// it holds, or none if it has not been started.
    pub fn open(&self) -> Result<Option<usize>> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let live = self.reopen(&held)?;
        // A ledger of another catalog would refuse every grant. Better to say so now.
        if let Some(live) = &live {
            if live.history().catalog() != Some(self.catalog.digest()) {
                return error::invalid("the ledger was started with another catalog");
            }
        }
        let entries = live.as_ref().map(|live| live.history().entries.len());
        held.keep(live);
        Ok(entries)
    }

    /// Opens the ledger from its file, which must still hold what it held here before.
    fn reopen(&self, held: &Held) -> Result<Option<Live>> {
        let live = Live::open(&self.kernel, &self.ledger)?;
        let Some((entries, head)) = &held.seen else {
            return Ok(live);
        };
        match &live {
            Some(live) if live.holds(*entries, head)? => {}
            _ => return error::ledger("the ledger no longer holds what was recorded to it"),
        }
        Ok(live)
    }

    /// Records something about one of the catalog's own nodes that changes no edge. The
    /// revision that records it.
    pub fn note(&self, node: &str, basis: serde_json::Value) -> Result<usize> {
        let nodes = self.catalog.nodes();
        if !nodes.iter().any(|listed| listed == node) {
            return error::invalid(format!("{node} is not a node the catalog names"));
        }
        let origin = Origin {
            catalog: self.catalog.digest().to_string(),
            subject: node.to_string(),
            presence: Presence::Any,
            typed: false,
            basis: Some(basis),
        };
        let mut sinks = self.catalog.sinks();
        sinks.push(PUBLIC.to_string());
        let nothing = Change::Add(Vec::new());
        let plan = Plan::changing(
            self.catalog.sources(),
            sinks,
            nodes,
            nothing,
            origin.clone(),
        )?;
        match self.with_ledger(|live| self.put(live, &origin, Some(&plan), true))? {
            Ruling::Approved { revision, .. } => Ok(revision),
            other => error::ledger(format!("the note was not recorded: {other:?}")),
        }
    }

    /// Whether every one of the edges is in force.
    pub fn granted(&self, edges: &[Edge]) -> Result<bool> {
        self.with_ledger(|live| match live {
            Some(live) => live.granted(edges).map(Some),
            None => Ok(Some(edges.is_empty())),
        })
    }

    /// The edges in force that a node is an end of.
    pub fn grants(&self, node: &str) -> Result<Vec<Edge>> {
        self.with_ledger(|live| {
            let mut edges = match live {
                Some(live) => live.grants()?,
                None => Vec::new(),
            };
            edges.retain(|edge| edge.iter().any(|end| end == node));
            Ok(Some(edges))
        })
    }

    /// Reads the recorded history, if the ledger was started.
    pub fn history<T>(&self, read: impl Fn(&History) -> T) -> Result<Option<T>> {
        self.with_ledger(|live| Ok(Some(live.as_ref().map(|live| read(live.history())))))
    }

    /// Decides a grant and records the decision. Callers may ask about several at once.
    /// Each is decided after the one before it was recorded, which the lock sees to.
    ///
    /// The grant is recorded when it is approved here, though whoever asked may not go on
    /// to make it. The ledger then holds a grant that is not in force, which can only
    /// reject more.
    pub fn decide(&self, grant: &Grant) -> Result<Ruling> {
        let (origin, plan) = match grant.plan(&self.catalog) {
            Ok(planned) => planned,
            Err(reason) => return Ok(Ruling::Unresolved(reason.to_string())),
        };
        self.with_ledger(|live| self.put(live, &origin, plan.as_ref(), grant.always))
    }

    /// Records that a subject is gone: every edge to or from it is out of force. For whoever
    /// has that confirmed by the system that enforces the grants. The revision that records
    /// it, or none if no edge of the subject was in force.
    ///
    /// What the subject could have learned, and passed on, stays as it was.
    pub fn retire(&self, subject: &str, basis: serde_json::Value) -> Result<Option<usize>> {
        self.with_ledger(|live| {
            let Some(live) = live else {
                return Ok(Some(None));
            };
            let mut edges = live.grants()?;
            edges.retain(|edge| edge.iter().any(|node| node == subject));
            if edges.is_empty() {
                return Ok(Some(None));
            }
            let origin = Origin {
                catalog: self.catalog.digest().to_string(),
                subject: subject.to_string(),
                presence: Presence::Known,
                typed: false,
                basis: Some(basis.clone()),
            };
            let mut sinks = self.catalog.sinks();
            sinks.push(PUBLIC.to_string());
            let mut nodes = self.catalog.nodes();
            nodes.push(subject.to_string());
            let sources = self.catalog.sources();
            let plan = Plan::changing(sources, sinks, nodes, Change::Remove(edges), origin)?;
            let recorded = live.record(&plan)?;
            Ok(recorded.map(|admission| Some(admission.baseline + 1)))
        })
    }

    /// Does something to the ledger while holding it, which makes callers take turns. What
    /// is held is dropped on an error and when someone else wrote to the file, since it may
    /// then no longer match the file, and the ledger is opened again from the file. The
    /// action answers none to ask for that.
    fn with_ledger<T>(&self, action: impl Fn(&mut Option<Live>) -> Result<Option<T>>) -> Result<T> {
        // A panic while the lock was held left the ledger as its last transaction did.
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..3 {
            // Another process may have written to the file since. What is held would then
            // answer from a history that is no longer the ledger's.
            let mut live = match held.live.take() {
                Some(live) if live.is_in_place(&self.ledger) && live.is_current() => Some(live),
                _ => self.reopen(&held)?,
            };
            if let Some(done) = action(&mut live)? {
                held.keep(live);
                return Ok(done);
            }
        }
        error::ledger("the ledger is being written to by someone else")
    }

    /// Puts a planned grant to the open ledger, starting the ledger if there is none. None
    /// if the ledger has to be opened again first.
    fn put(
        &self,
        live: &mut Option<Live>,
        origin: &Origin,
        plan: Option<&Plan>,
        always: bool,
    ) -> Result<Option<Ruling>> {
        // A ledger that was not started holds nothing.
        let accepted = match live.as_ref() {
            Some(live) => live.history().accepts(Some(origin)),
            None if origin.presence == Presence::Known => error::ledger(format!(
                "{} is not in the ledger, so it is new",
                origin.subject
            )),
            None => Ok(()),
        };
        if let Err(reason) = accepted {
            return Ok(Some(Ruling::Unresolved(reason.to_string())));
        }
        let Some(plan) = plan else {
            return Ok(Some(Ruling::Unaffected));
        };
        let live = match live {
            Some(live) => live,
            None => live.insert(Live::create(&self.kernel, &self.ledger, plan)?),
        };
        // The same grant is often asked for again. What is already in force, from what the
        // ledger already holds, needs no decision and no entry.
        let noted = (origin.basis.as_ref()).is_none_or(|basis| live.notes(basis));
        if noted && !always && live.granted(&plan.added())? {
            return Ok(Some(Ruling::Unaffected));
        }
        // A caller that is refused tends to ask again. The refusal stands while nothing has
        // been approved since, and asking again adds no entry.
        if let [change] = plan.steps.as_slice() {
            if let Some((revision, route)) = live.history().rejection(change) {
                let route = route.to_vec();
                return Ok(Some(Ruling::Rejected { revision, route }));
            }
        }
        let Some(admission) = live.record(plan)? else {
            return Ok(None);
        };
        let revision = admission.baseline + 1;
        match admission.decisions.into_iter().next() {
            Some(Decision::Approve(newly_exposed)) => Ok(Some(Ruling::Approved {
                revision,
                newly_exposed,
            })),
            Some(Decision::Reject(route)) => Ok(Some(Ruling::Rejected { revision, route })),
            None => error::ledger("the kernel decided nothing"),
        }
    }
}
