use crate::catalog::{Catalog, PUBLIC};
use crate::error::{self, ErrorKind, Result};
use crate::graph::{Change, Edge, similarity_key, validate_name};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{History, OpenLedger};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const UNSAFE_FLOW: &str = "PM001";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedNode {
    New,
    Existing,
    Either,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub subject: String,
    pub expected_node: ExpectedNode,
    pub typed_by_person: bool,
    pub edges: Vec<Edge>,
    pub basis: Option<Value>,
    pub always_record: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ruling {
    Unaffected,
    Approved {
        revision: usize,
        newly_exposed: Vec<String>,
    },
    Rejected {
        revision: usize,
        route: Vec<String>,
    },
    Unresolved(String),
}

struct LedgerState {
    open: Option<OpenLedger>,
    last_known: (usize, String),
}

impl LedgerState {
    fn new(open: OpenLedger) -> Self {
        let history = open.history();
        Self {
            last_known: (history.entries.len(), history.head.clone()),
            open: Some(open),
        }
    }
}

pub struct Decider {
    kernel: Kernel,
    catalog: Catalog,
    path: PathBuf,
    ledger: Mutex<LedgerState>,
}

fn sinks_with_public(catalog: &Catalog) -> Vec<String> {
    let mut sinks = catalog.sinks();
    sinks.push(PUBLIC.to_string());
    sinks
}

fn open_with_catalog(kernel: &Kernel, catalog: &Catalog, path: &Path) -> Result<OpenLedger> {
    let ledger = OpenLedger::open(kernel, path)?;
    match ledger.history().catalog() {
        Some(text) if text == catalog.text() => Ok(ledger),
        Some(_) => error::invalid(
            "the ledger was started with another catalog. To go on with this one, stop serving \
             and run rebase",
        ),
        None => error::invalid("the ledger was started without a catalog"),
    }
}

impl Decider {
    pub fn create<T>(
        kernel: Kernel,
        catalog: Catalog,
        path: PathBuf,
        first: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<(Self, T)> {
        let is_new_file = !path.exists();
        let (sources, sinks) = (catalog.sources(), sinks_with_public(&catalog));
        let text = Some(catalog.text().to_string());
        let mut ledger = OpenLedger::create(&kernel, &path, sources, sinks, text)?;
        let result = first(&mut Transaction {
            catalog: &catalog,
            ledger: &mut ledger,
        });
        if result.is_err() && is_new_file {
            // Safe: the write lock is still held.
            let _ = fs::remove_file(&path);
        }
        let result = result?;
        ledger.commit()?;
        let decider = Self {
            kernel,
            catalog,
            path,
            ledger: Mutex::new(LedgerState::new(ledger)),
        };
        Ok((decider, result))
    }

    pub fn open(kernel: Kernel, catalog: Catalog, path: PathBuf) -> Result<Self> {
        let ledger = open_with_catalog(&kernel, &catalog, &path)?;
        Ok(Self {
            kernel,
            catalog,
            path,
            ledger: Mutex::new(LedgerState::new(ledger)),
        })
    }

    /// Decides as a ledger would, or a new one if none is given, and stores nothing.
    pub fn preview<T>(
        kernel: &Kernel,
        catalog: &Catalog,
        path: Option<&Path>,
        action: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let mut ledger = match path {
            Some(path) => open_with_catalog(kernel, catalog, path)?,
            None => {
                let (sources, sinks) = (catalog.sources(), sinks_with_public(catalog));
                OpenLedger::unsaved(kernel, sources, sinks, Some(catalog.text().to_string()))?
            }
        };
        action(&mut Transaction {
            catalog,
            ledger: &mut ledger,
        })
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    fn reopen(&self, (revision, head): &(usize, String)) -> Result<OpenLedger> {
        let lost = "the ledger no longer holds what was recorded to it";
        if !self.path.exists() {
            return error::ledger(lost);
        }
        let ledger = OpenLedger::open(&self.kernel, &self.path)?;
        if ledger.head_at(*revision)?.as_ref() == Some(head) {
            Ok(ledger)
        } else {
            error::ledger(lost)
        }
    }

    pub fn head_at(&self, revision: usize) -> Result<Option<String>> {
        self.transaction(|transaction| transaction.ledger.head_at(revision))
    }

    pub fn read_history<T>(&self, read: impl FnOnce(&History) -> T) -> Result<T> {
        self.transaction(|transaction| Ok(read(transaction.history())))
    }

    pub fn decide(&self, grant: &Grant) -> Result<Ruling> {
        self.transaction(|transaction| transaction.decide(grant))
    }

    pub fn transaction<T>(&self, action: impl FnOnce(&mut Transaction) -> Result<T>) -> Result<T> {
        let mut state = self.ledger.lock();
        let mut ledger = match state.open.take() {
            Some(ledger) => ledger,
            None => self.reopen(&state.last_known)?,
        };
        if !ledger.begin(&self.path)? {
            ledger = self.reopen(&state.last_known)?;
            if !ledger.begin(&self.path)? {
                return error::ledger("another process keeps replacing the ledger");
            }
        }
        let result = action(&mut Transaction {
            catalog: &self.catalog,
            ledger: &mut ledger,
        })?;
        ledger.commit()?;
        *state = LedgerState::new(ledger);
        Ok(result)
    }
}

pub struct Transaction<'a> {
    catalog: &'a Catalog,
    ledger: &'a mut OpenLedger,
}

impl Transaction<'_> {
    pub fn catalog(&self) -> &Catalog {
        self.catalog
    }

    pub fn history(&self) -> &History {
        self.ledger.history()
    }

    pub fn exposed(&mut self) -> Result<Vec<String>> {
        Ok(self.ledger.state()?.1)
    }

    /// Whether the grant is for a sandbox by a name it may have, and names nothing unlisted.
    pub fn check(&self, grant: &Grant) -> Result<()> {
        let subject = &grant.subject;
        validate_name(subject)?;
        let listed = self.listed_nodes();
        if listed.contains(subject) {
            return error::invalid(format!(
                "{subject} is a name the catalog gives to something else"
            ));
        }
        let mut named = grant.edges.iter().flatten();
        if let Some(unlisted) = named.find(|name| *name != subject && !listed.contains(*name)) {
            return error::invalid(format!("{unlisted} is not in the catalog"));
        }
        if grant.typed_by_person {
            let key = similarity_key(subject);
            if let Some(other) = listed.iter().find(|other| similarity_key(other) == key) {
                return error::invalid(format!(
                    "{subject} differs only in case or punctuation from {other}, which the \
                     catalog names"
                ));
            }
            let name = std::iter::once(subject.as_str());
            self.history().check_similar_names(name)?;
        }
        match grant.expected_node {
            ExpectedNode::New if self.history().names_approved(subject) => error::invalid(format!(
                "{subject} is already in the ledger, so it is not new"
            )),
            ExpectedNode::Existing if !self.history().names_approved(subject) => {
                error::invalid(format!("{subject} is not in the ledger, so it is new"))
            }
            ExpectedNode::New | ExpectedNode::Existing | ExpectedNode::Either => Ok(()),
        }
    }

    fn listed_nodes(&self) -> BTreeSet<String> {
        let catalog = self.catalog;
        let nodes = [
            catalog.sources(),
            sinks_with_public(catalog),
            catalog.nodes(),
        ];
        nodes.into_iter().flatten().collect()
    }

    pub fn decide(&mut self, grant: &Grant) -> Result<Ruling> {
        if let Err(reason) = self.check(grant) {
            return Ok(Ruling::Unresolved(reason.to_string()));
        }
        if !grant.always_record && self.ledger.are_in_force(&grant.edges)? {
            return Ok(Ruling::Unaffected);
        }
        let change = Change::Add(grant.edges.clone());
        // A gateway repeats itself. What a person asks to be recorded is recorded.
        if !grant.typed_by_person
            && let Some((revision, route)) = self.history().standing_rejection(&change)
        {
            let route = route.to_vec();
            return Ok(Ruling::Rejected { revision, route });
        }
        let decided = self.ledger.record(change, grant.basis.clone());
        let revision = self.history().entries.len();
        match decided {
            Ok(Decision::Approve(newly_exposed)) => Ok(Ruling::Approved {
                revision,
                newly_exposed,
            }),
            Ok(Decision::Reject(route)) => Ok(Ruling::Rejected { revision, route }),
            Err(error) if error.kind() == ErrorKind::Unresolved => {
                Ok(Ruling::Unresolved(error.to_string()))
            }
            Err(error) => Err(error),
        }
    }

    pub fn record_event(&mut self, basis: Value) -> Result<usize> {
        self.record_harmless(Change::Add(Vec::new()), basis)
    }

    pub fn end_grants(&mut self, node: &str, basis: Value) -> Result<Option<usize>> {
        if self.listed_nodes().contains(node) {
            return error::invalid(format!("{node} is in the catalog and is no sandbox"));
        }
        let edges: Vec<Edge> = self.history().edges_in_force(node).into_iter().collect();
        if edges.is_empty() {
            return Ok(None);
        }
        self.record_harmless(Change::Remove(edges), basis).map(Some)
    }

    fn record_harmless(&mut self, change: Change, basis: Value) -> Result<usize> {
        match self.ledger.record(change, Some(basis))? {
            Decision::Approve(exposed) if exposed.is_empty() => Ok(self.history().entries.len()),
            Decision::Approve(_) | Decision::Reject(_) => {
                error::kernel("a change that grants nothing was not simply approved")
            }
        }
    }
}
