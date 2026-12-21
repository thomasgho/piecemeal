use crate::catalog::{Catalog, PUBLIC};
use crate::error::{self, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{History, Live};
use crate::plan::{Change, Edge, Origin, Plan, Presence, alike, validate_name};
use serde_json::Value;
use std::fs;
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
        let (sources, sinks) = (catalog.sources(), sinks(catalog));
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
            catalog: catalog.text().to_string(),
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
struct Held {
    /// None after an error, when it may not match its file.
    live: Option<Live>,
    /// How many entries the ledger last held here, and their head. A file that no longer
    /// holds them has forgotten grants, so it is not recorded to.
    seen: (usize, String),
}

impl Held {
    fn new(live: Live) -> Self {
        let history = live.history();
        Self {
            seen: (history.entries.len(), history.head.clone()),
            live: Some(live),
        }
    }
}

/// Decides grants against one ledger, one at a time.
pub struct Gate {
    kernel: Kernel,
    catalog: Catalog,
    path: PathBuf,
    /// Holding the ledger is what makes the gate its one writer in this process.
    held: Mutex<Held>,
}

fn sinks(catalog: &Catalog) -> Vec<String> {
    let mut sinks = catalog.sinks();
    sinks.push(PUBLIC.to_string());
    sinks
}

impl Gate {
    /// Makes a ledger with what a first turn records in it. There is none if the turn fails.
    /// This is the only way a gate comes to a new ledger: one that is missing was lost.
    pub fn create<T>(
        kernel: Kernel,
        catalog: Catalog,
        path: PathBuf,
        first: impl FnOnce(&mut Turn) -> Result<T>,
    ) -> Result<(Self, T)> {
        let made_here = !path.exists();
        let text = catalog.text().to_string();
        let mut live = Live::create(&kernel, &path, catalog.sources(), sinks(&catalog), text)?;
        let mut turn = Turn {
            catalog: &catalog,
            live: &mut live,
        };
        let done = first(&mut turn);
        if done.is_err() && made_here {
            // Nobody can have started a ledger in it, as it is still held.
            let _ = fs::remove_file(&path);
        }
        let done = done?;
        live.commit()?;
        let gate = Self {
            kernel,
            catalog,
            path,
            held: Mutex::new(Held::new(live)),
        };
        Ok((gate, done))
    }

    /// Opens the ledger and has the kernel decide its history again.
    pub fn open(kernel: Kernel, catalog: Catalog, path: PathBuf) -> Result<Self> {
        let live = Live::open(&kernel, &path)?;
        // A ledger of another catalog would refuse every grant. Better to say so now.
        if live.history().catalog() != Some(catalog.text()) {
            return error::invalid("the ledger was started with another catalog");
        }
        Ok(Self {
            kernel,
            catalog,
            path,
            held: Mutex::new(Held::new(live)),
        })
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Opens the ledger from its file again, which must still hold what it held here before.
    fn reopen(&self, (entries, head): &(usize, String)) -> Result<Live> {
        let forgotten = "the ledger no longer holds what was recorded to it";
        if !self.path.exists() {
            return error::ledger(forgotten);
        }
        let live = Live::open(&self.kernel, &self.path)?;
        match live.holds(*entries, head)? {
            true => Ok(live),
            false => error::ledger(forgotten),
        }
    }

    /// The head the ledger had once it held this many entries.
    pub fn head_at(&self, revision: usize) -> Result<Option<String>> {
        self.turn(|turn| turn.live.head_at(revision))
    }

    /// Reads the recorded history.
    pub fn history<T>(&self, read: impl FnOnce(&History) -> T) -> Result<T> {
        self.turn(|turn| Ok(read(turn.history())))
    }

    /// Decides a grant and records the decision. Callers may ask about several at once, and
    /// take turns.
    pub fn decide(&self, grant: &Grant) -> Result<Ruling> {
        self.turn(|turn| turn.decide(grant))
    }

    /// Takes a turn at the ledger, which nobody else writes to until it is over. It starts
    /// from all that is recorded by then, also by another process. What it records is kept
    /// if it succeeds, all of it, and nothing if not.
    pub fn turn<T>(&self, action: impl FnOnce(&mut Turn) -> Result<T>) -> Result<T> {
        // A panic while the lock was held left the ledger as its last transaction did.
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        // What is held is dropped on any error, since it may then not match the file.
        let mut live = match held.live.take() {
            Some(live) => live,
            None => self.reopen(&held.seen)?,
        };
        if !live.begin(&self.path)? {
            // Another file is in its place, or the file lost what it held.
            live = self.reopen(&held.seen)?;
            if !live.begin(&self.path)? {
                return error::ledger("the ledger is being replaced by someone else");
            }
        }
        let mut turn = Turn {
            catalog: &self.catalog,
            live: &mut live,
        };
        let done = action(&mut turn)?;
        live.commit()?;
        *held = Held::new(live);
        Ok(done)
    }
}

/// The ledger while one caller has it. What is recorded in a turn follows on all that the
/// turn could read.
pub struct Turn<'a> {
    catalog: &'a Catalog,
    live: &'a mut Live,
}

impl Turn<'_> {
    pub fn catalog(&self) -> &Catalog {
        self.catalog
    }

    pub fn history(&self) -> &History {
        self.live.history()
    }

    /// The nodes that could hold a secret by now.
    pub fn exposed(&mut self) -> Result<Vec<String>> {
        self.live.exposed()
    }

    fn plan(&self, nodes: Vec<String>, change: Change, origin: &Origin) -> Result<Plan> {
        let catalog = self.catalog;
        let (sources, sinks) = (catalog.sources(), sinks(catalog));
        Plan::changing(sources, sinks, nodes, change, origin.clone())
    }

    /// Decides a grant and records the decision.
    ///
    /// The grant is recorded when it is approved here, though whoever asked may not go on
    /// to make it. The ledger then holds a grant that is not in force, which can only
    /// reject more.
    pub fn decide(&mut self, grant: &Grant) -> Result<Ruling> {
        match grant.plan(self.catalog) {
            Ok((origin, plan)) => self.put(&origin, plan.as_ref(), grant.news),
            Err(reason) => Ok(Ruling::Unresolved(reason.to_string())),
        }
    }

    /// Records something about a node, or the fleet, that changes no edge. The revision that
    /// records it.
    pub fn note(&mut self, node: &str, basis: &Value) -> Result<usize> {
        let origin = self.origin(node, Presence::Any, basis);
        let nodes = self.catalog.nodes();
        let plan = self.plan(nodes, Change::Add(Vec::new()), &origin)?;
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
        let edges: Vec<Edge> = self.history().grants(subject).into_iter().collect();
        if edges.is_empty() {
            return Ok(None);
        }
        let origin = self.origin(subject, Presence::Known, basis);
        let mut nodes = self.catalog.nodes();
        nodes.push(subject.to_string());
        let plan = self.plan(nodes, Change::Remove(edges), &origin)?;
        let admission = self.live.record(&plan)?;
        Ok(Some(admission.baseline + 1))
    }

    /// Where a change of a subject that is made here comes from.
    fn origin(&self, subject: &str, presence: Presence, basis: &Value) -> Origin {
        Origin {
            catalog: self.catalog.text().to_string(),
            released: self.catalog.released(),
            subject: subject.to_string(),
            presence,
            typed: false,
            basis: Some(basis.clone()),
        }
    }

    /// Puts a planned grant to the ledger.
    fn put(&mut self, origin: &Origin, plan: Option<&Plan>, news: bool) -> Result<Ruling> {
        let added = plan.map(Plan::added).unwrap_or_default();
        if let Err(reason) = self.history().accepts(Some(origin), &added) {
            return Ok(Ruling::Unresolved(reason.to_string()));
        }
        let Some(plan) = plan else {
            return Ok(Ruling::Unaffected);
        };
        let live = &mut *self.live;
        // The same grant is often asked for again. What is already in force needs no
        // decision and no entry.
        if !news && live.granted(&added)? {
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
