use crate::catalog::{Catalog, PUBLIC};
use crate::error::{self, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{History, Live};
use crate::plan::{Change, Edge, Origin, Plan, Presence, alike, validate_name};
use serde_json::Value;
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
    /// What the edges were worked out from, which is recorded with the decision.
    pub basis: Option<Value>,
    /// Whether the grant is recorded though it may add no edge: it tells something the
    /// ledger does not hold, such as endpoints that lead somewhere under another catalog.
    pub news: bool,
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
            released: catalog.released(),
            subject: subject.clone(),
            presence: self.presence,
            typed: self.typed,
            basis: self.basis.clone(),
        };
        if self.edges.is_empty() && !self.news {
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

    /// Records something about a node, or the fleet, that changes no edge. The revision that
    /// records it.
    pub fn note(&self, node: &str, basis: &Value) -> Result<usize> {
        self.turn(|turn| turn.note(node, basis))
    }

    /// The head the ledger had once it held this many entries.
    pub fn head_at(&self, revision: usize) -> Result<Option<String>> {
        self.turn(|turn| {
            Ok(turn
                .live
                .as_ref()
                .map(|live| live.head_at(revision))
                .transpose()?
                .flatten())
        })
    }

    /// Reads the recorded history, if the ledger was started.
    pub fn history<T>(&self, read: impl Fn(&History) -> T) -> Result<Option<T>> {
        self.turn(|turn| Ok(turn.history().map(&read)))
    }

    /// Decides a grant and records the decision. Callers may ask about several at once, and
    /// take turns.
    pub fn decide(&self, grant: &Grant) -> Result<Ruling> {
        self.turn(|turn| turn.decide(grant))
    }

    /// Takes a turn at the ledger, which nobody else writes to until it is over. It starts
    /// from all that is recorded by then, also by another process. What it records is kept
    /// if it succeeds, all of it, and nothing if not. The action runs again if another
    /// process started the ledger meanwhile, so it must do nothing else.
    pub fn turn<T>(&self, action: impl Fn(&mut Turn) -> Result<T>) -> Result<T> {
        // A panic while the lock was held left the ledger as its last transaction did.
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..3 {
            // What is held is dropped on any error, since it may then not match the file.
            let live = match held.live.take() {
                Some(live) => Some(live),
                None => self.reopen(&held)?,
            };
            let live = match live {
                Some(mut live) => match live.begin(&self.ledger)? {
                    true => Some(live),
                    // Another file is in its place, or the file lost what it held.
                    false => continue,
                },
                None => None,
            };
            let mut turn = Turn {
                gate: self,
                live,
                overtaken: false,
            };
            let done = action(&mut turn);
            if turn.overtaken {
                continue;
            }
            let done = done?;
            if let Some(live) = &mut turn.live {
                live.commit()?;
            }
            held.keep(turn.live);
            return Ok(done);
        }
        error::ledger("the ledger is being replaced by someone else")
    }

    fn plan(&self, nodes: Vec<String>, change: Change, origin: &Origin) -> Result<Plan> {
        let mut sinks = self.catalog.sinks();
        sinks.push(PUBLIC.to_string());
        Plan::changing(self.catalog.sources(), sinks, nodes, change, origin.clone())
    }
}

/// The ledger while one caller has it. What is recorded in a turn follows on all that the
/// turn could read.
pub struct Turn<'a> {
    gate: &'a Gate,
    live: Option<Live>,
    /// Whether another process started the ledger since the turn began without one. The
    /// turn is then taken again.
    overtaken: bool,
}

impl Turn<'_> {
    /// The recorded history, if the ledger was started.
    pub fn history(&self) -> Option<&History> {
        self.live.as_ref().map(Live::history)
    }

    /// Decides a grant and records the decision.
    ///
    /// The grant is recorded when it is approved here, though whoever asked may not go on
    /// to make it. The ledger then holds a grant that is not in force, which can only
    /// reject more.
    pub fn decide(&mut self, grant: &Grant) -> Result<Ruling> {
        match grant.plan(&self.gate.catalog) {
            Ok((origin, plan)) => self.put(&origin, plan.as_ref(), grant.news),
            Err(reason) => Ok(Ruling::Unresolved(reason.to_string())),
        }
    }

    /// Records something about a node, or the fleet, that changes no edge. The revision that
    /// records it.
    pub fn note(&mut self, node: &str, basis: &Value) -> Result<usize> {
        let origin = self.origin(node, Presence::Any, basis);
        let nodes = self.gate.catalog.nodes();
        let plan = self.gate.plan(nodes, Change::Add(Vec::new()), &origin)?;
        match self.put(&origin, Some(&plan), true)? {
            Ruling::Approved { revision, .. } => Ok(revision),
            Ruling::Unresolved(reason) => error::invalid(reason),
            _ => error::ledger("a note was not recorded"),
        }
    }

    /// Records that a subject is gone: every edge to or from it is out of force. For whoever
    /// has that confirmed by the system that enforces the grants. The revision that records
    /// it, or none if no edge of the subject was in force.
    ///
    /// What the subject could have learned, and passed on, stays as it was.
    pub fn retire(&mut self, subject: &str, basis: &Value) -> Result<Option<usize>> {
        let edges = self.history().map(|history| history.grants(subject));
        let edges: Vec<Edge> = edges.unwrap_or_default().into_iter().collect();
        let origin = self.origin(subject, Presence::Known, basis);
        let Some(live) = self.live.as_mut().filter(|_| !edges.is_empty()) else {
            return Ok(None);
        };
        let mut nodes = self.gate.catalog.nodes();
        nodes.push(subject.to_string());
        let plan = self.gate.plan(nodes, Change::Remove(edges), &origin)?;
        let admission = live.record(&plan)?;
        Ok(Some(admission.baseline + 1))
    }

    /// Where a change of a subject that is made here comes from.
    fn origin(&self, subject: &str, presence: Presence, basis: &Value) -> Origin {
        Origin {
            catalog: self.gate.catalog.digest().to_string(),
            released: self.gate.catalog.released(),
            subject: subject.to_string(),
            presence,
            typed: false,
            basis: Some(basis.clone()),
        }
    }

    /// Puts a planned grant to the ledger, starting it if there is none.
    fn put(&mut self, origin: &Origin, plan: Option<&Plan>, news: bool) -> Result<Ruling> {
        // A ledger that was not started holds nothing.
        let accepted = match self.history() {
            Some(history) => {
                let added = plan.map(Plan::added).unwrap_or_default();
                history.accepts(Some(origin), &added)
            }
            None if origin.presence == Presence::Known => error::ledger(format!(
                "{} is not in the ledger, so it is new",
                origin.subject
            )),
            None => Ok(()),
        };
        if let Err(reason) = accepted {
            return Ok(Ruling::Unresolved(reason.to_string()));
        }
        let Some(plan) = plan else {
            return Ok(Ruling::Unaffected);
        };
        if self.live.is_none() {
            let Some(started) = Live::create(&self.gate.kernel, &self.gate.ledger, plan)? else {
                // What it holds was not read.
                self.overtaken = true;
                return error::ledger("the ledger was started by someone else");
            };
            self.live = Some(started);
        }
        let live = self.live.as_mut().expect("the ledger was started");
        // The same grant is often asked for again. What is already in force needs no
        // decision and no entry.
        if !news && live.granted(&plan.added())? {
            return Ok(Ruling::Unaffected);
        }
        // A caller that is refused tends to ask again. The refusal stands while nothing has
        // been approved since, and asking again adds no entry.
        if let [change] = plan.steps.as_slice() {
            if let Some((revision, route)) = live.history().rejection(change) {
                let route = route.to_vec();
                return Ok(Ruling::Rejected { revision, route });
            }
        }
        let admission = live.record(plan)?;
        let revision = admission.baseline + 1;
        match admission.decisions.into_iter().next() {
            Some(Decision::Approve(newly_exposed)) => Ok(Ruling::Approved {
                revision,
                newly_exposed,
            }),
            Some(Decision::Reject(route)) => Ok(Ruling::Rejected { revision, route }),
            None => error::kernel("the kernel decided nothing"),
        }
    }
}
