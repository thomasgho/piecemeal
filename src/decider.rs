use crate::catalog::{Catalog, PUBLIC};
use crate::error::{self, Result};
use crate::kernel::{Decision, Kernel};
use crate::ledger::{History, OpenLedger};
use crate::node::{Edge, similarity_key, validate_name};
use crate::plan::{Change, ExpectedNode, GrantContext, Plan};
use parking_lot::Mutex;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

pub const UNSAFE_FLOW: &str = "PM001";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub subject: String,
    pub expected_node: ExpectedNode,
    pub typed_by_person: bool,
    pub edges: Vec<Edge>,
    pub basis: Option<Value>,
    pub always_record: bool,
}

impl Grant {
    pub fn plan(&self, catalog: &Catalog) -> Result<(GrantContext, Option<Plan>)> {
        let subject = &self.subject;
        validate_name(subject)?;
        let (sources, sinks) = (catalog.sources(), sinks_with_public(catalog));
        let mut nodes = catalog.nodes();
        if let Some(other) = sources.iter().chain(&sinks).chain(&nodes).find(|name| {
            if self.typed_by_person {
                similarity_key(name) == similarity_key(subject)
            } else {
                *name == subject
            }
        }) {
            return error::invalid(if other == subject {
                format!("{subject} is a name the catalog gives to something else")
            } else {
                format!(
                    "{subject} differs only in case or punctuation from {other}, which the \
                     catalog names"
                )
            });
        }
        nodes.push(subject.clone());

        let context = GrantContext {
            catalog: catalog.text().to_string(),
            release_points: catalog.release_points(),
            subject: subject.clone(),
            expected_node: self.expected_node,
            typed_by_person: self.typed_by_person,
            basis: self.basis.clone(),
        };
        if self.edges.is_empty() && !self.always_record {
            return Ok((context, None));
        }
        let change = Change::Add(self.edges.clone());
        let plan = Plan::from_change(sources, sinks, nodes, change, context.clone())?;
        Ok((context, Some(plan)))
    }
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

impl Decider {
    pub fn create<T>(
        kernel: Kernel,
        catalog: Catalog,
        path: PathBuf,
        first: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<(Self, T)> {
        let is_new_file = !path.exists();
        let (sources, sinks) = (catalog.sources(), sinks_with_public(&catalog));
        let text = catalog.text().to_string();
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
        let ledger = OpenLedger::open(&kernel, &path)?;
        if ledger.history().catalog() != Some(catalog.text()) {
            return error::invalid(
                "the ledger was started with another catalog. To go on with this one, stop \
                 serving and run rebase",
            );
        }
        Ok(Self {
            kernel,
            catalog,
            path,
            ledger: Mutex::new(LedgerState::new(ledger)),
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
        self.ledger.exposed()
    }

    pub fn decide(&mut self, grant: &Grant) -> Result<Ruling> {
        match grant.plan(self.catalog) {
            Ok((context, plan)) => self.decide_plan(&context, plan.as_ref(), grant.always_record),
            Err(reason) => Ok(Ruling::Unresolved(reason.to_string())),
        }
    }

    pub fn record_event(&mut self, node: &str, basis: &Value) -> Result<usize> {
        let context = self.context(node, ExpectedNode::Either, basis);
        let nodes = self.catalog.nodes();
        let plan = self.plan(nodes, Change::Add(Vec::new()), &context)?;
        match self.decide_plan(&context, Some(&plan), true)? {
            Ruling::Approved { revision, .. } => Ok(revision),
            Ruling::Unresolved(reason) => error::invalid(reason),
            Ruling::Unaffected | Ruling::Rejected { .. } => {
                error::ledger("an event was not recorded")
            }
        }
    }

    pub fn end_grants(&mut self, node: &str, basis: &Value) -> Result<Option<usize>> {
        let edges: Vec<Edge> = self.history().edges_in_force(node).into_iter().collect();
        if edges.is_empty() {
            return Ok(None);
        }
        let context = self.context(node, ExpectedNode::Existing, basis);
        let mut nodes = self.catalog.nodes();
        nodes.push(node.to_string());
        let plan = self.plan(nodes, Change::Remove(edges), &context)?;
        let recorded = self.ledger.record(&plan)?;
        Ok(Some(recorded.baseline + 1))
    }

    fn plan(&self, nodes: Vec<String>, change: Change, context: &GrantContext) -> Result<Plan> {
        let (sources, sinks) = (self.catalog.sources(), sinks_with_public(self.catalog));
        Plan::from_change(sources, sinks, nodes, change, context.clone())
    }

    fn context(&self, node: &str, expected_node: ExpectedNode, basis: &Value) -> GrantContext {
        GrantContext {
            catalog: self.catalog.text().to_string(),
            release_points: self.catalog.release_points(),
            subject: node.to_string(),
            expected_node,
            typed_by_person: false,
            basis: Some(basis.clone()),
        }
    }

    fn decide_plan(
        &mut self,
        context: &GrantContext,
        plan: Option<&Plan>,
        always_record: bool,
    ) -> Result<Ruling> {
        let added = plan.map(Plan::added).unwrap_or_default();
        if let Err(reason) = self.history().check_context(Some(context), &added) {
            return Ok(Ruling::Unresolved(reason.to_string()));
        }
        let Some(plan) = plan else {
            return Ok(Ruling::Unaffected);
        };
        if !always_record && self.ledger.are_in_force(&added)? {
            return Ok(Ruling::Unaffected);
        }
        if let [change] = plan.steps.as_slice()
            && let Some((revision, route)) = self.history().standing_rejection(change)
        {
            let route = route.to_vec();
            return Ok(Ruling::Rejected { revision, route });
        }
        let recorded = self.ledger.record(plan)?;
        let revision = recorded.baseline + 1;
        match recorded.decisions.into_iter().next() {
            Some(Decision::Approve(newly_exposed)) => Ok(Ruling::Approved {
                revision,
                newly_exposed,
            }),
            Some(Decision::Reject(route)) => Ok(Ruling::Rejected { revision, route }),
            None => error::kernel("the kernel decided nothing"),
        }
    }
}
