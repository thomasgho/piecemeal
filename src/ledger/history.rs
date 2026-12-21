use crate::catalog::release_violation;
use crate::error::{self, Error, Result};
use crate::kernel::{Decision, Kernel, Outcome, PROTOCOL, ReplayAnswer};
use crate::plan::{Change, Edge, ExpectedNode, GrantContext, Plan, similarity_key};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;

pub(super) const FORMAT: u32 = 1;
/// The largest exported history that is read. A million entries of one endpoint take half
/// of it.
pub const MAX_BUNDLE: u64 = 1024 * 1024 * 1024;

/// One decided change. Its revision is its position in the history, limited_list from 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub change: Change,
    pub decision: Decision,
    /// What an adapter worked the change out from, such as the endpoints of a policy. It is
    /// hashed with the entry and not interpreted here. With it the history can be decided
    /// again under another catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<serde_json::Value>,
}

/// The fleet's sources and sinks and every decision made about it. Written as JSON, this is
/// an exported history, or bundle.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    pub(super) version: u32,
    pub(super) protocol: String,
    pub sources: Vec<String>,
    pub sinks: Vec<String>,
    /// The text of the catalog the history was decided with. None if it was decided from
    /// plans written by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) catalog: Option<String>,
    pub entries: Vec<Entry>,
    /// The hash of everything above, in order.
    pub head: String,
    /// The edges in force, listed under both of their ends.
    #[serde(skip)]
    edges_by_node: HashMap<String, BTreeSet<Edge>>,
}

/// What the kernel decided about the steps of a plan.
#[derive(Debug)]
pub struct RecordedDecisions {
    /// How many entries the ledger held before the first step.
    pub baseline: usize,
    pub decisions: Vec<Decision>,
    pub head: String,
}

pub enum Replay {
    Consistent(Outcome),
    /// Why not: the history has a format this version does not read, its entries do not hash
    /// to its head, or the kernel decides one of them otherwise.
    Invalid(String),
}

pub(super) fn to_json(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(Error::ledger)
}

/// The next hash of the chain. Each part ends in a newline, and compact JSON holds none, so
/// two different lists of parts never hash the same text.
fn chain(previous: &str, parts: [&str; 2]) -> String {
    let mut digest = Sha256::new();
    for part in [previous, parts[0], parts[1]] {
        digest.update(part.as_bytes());
        digest.update(b"\n");
    }
    crate::hex(&digest.finalize())
}

impl History {
    pub(super) fn start(
        sources: Vec<String>,
        sinks: Vec<String>,
        catalog: Option<String>,
    ) -> Result<Self> {
        let mut history = Self {
            version: FORMAT,
            protocol: PROTOCOL.into(),
            sources,
            sinks,
            catalog,
            entries: Vec::new(),
            head: String::new(),
            edges_by_node: HashMap::new(),
        };
        history.head = history.first_head()?;
        Ok(history)
    }

    /// Reads an exported history. Nothing about it has been checked yet: `replay` does that.
    pub fn read(input: impl Read) -> Result<Self> {
        let mut data = Vec::new();
        input
            .take(MAX_BUNDLE + 1)
            .read_to_end(&mut data)
            .map_err(Error::ledger)?;
        if data.len() > MAX_BUNDLE as usize {
            return error::invalid("the exported history exceeds 1 GiB");
        }
        let mut history: Self = serde_json::from_slice(&data).map_err(Error::ledger)?;
        let entries = std::mem::take(&mut history.entries);
        for entry in &entries {
            if matches!(entry.decision, Decision::Approve(_)) {
                history.apply(&entry.change);
            }
        }
        history.entries = entries;
        Ok(history)
    }

    /// The head of a history without entries.
    pub(super) fn first_head(&self) -> Result<String> {
        let fleet = chain(
            &self.protocol,
            [&to_json(&self.sources)?, &to_json(&self.sinks)?],
        );
        Ok(match &self.catalog {
            None => fleet,
            Some(catalog) => chain(&fleet, ["catalog", catalog]),
        })
    }

    fn next_head(head: &str, entry: &Entry) -> Result<String> {
        let decided = chain(head, [&to_json(&entry.change)?, &to_json(&entry.decision)?]);
        Ok(match &entry.basis {
            None => decided,
            Some(basis) => chain(&decided, ["basis", &to_json(basis)?]),
        })
    }

    pub(super) fn push(&mut self, entry: Entry) -> Result<()> {
        self.head = Self::next_head(&self.head, &entry)?;
        if matches!(entry.decision, Decision::Approve(_)) {
            self.apply(&entry.change);
        }
        self.entries.push(entry);
        Ok(())
    }

    /// Brings `edges_by_node` up to date with an approved change.
    fn apply(&mut self, change: &Change) {
        let (Change::Add(edges) | Change::Remove(edges)) = change;
        for edge in edges {
            for node in edge {
                let in_force = self.edges_by_node.entry(node.clone()).or_default();
                match change {
                    Change::Add(_) => in_force.insert(edge.clone()),
                    Change::Remove(_) => in_force.remove(edge),
                };
            }
        }
    }

    /// The text of the catalog the history was decided with, if it was decided with one.
    pub fn catalog(&self) -> Option<&str> {
        self.catalog.as_deref()
    }

    /// The edges in force that start or end at a node.
    pub fn edges_in_force(&self, node: &str) -> BTreeSet<Edge> {
        self.edges_by_node.get(node).cloned().unwrap_or_default()
    }

    /// The revision and route of an earlier rejection of this very change, if nothing was
    /// approved since. The kernel would then reject it again.
    pub fn standing_rejection(&self, change: &Change) -> Option<(usize, &[String])> {
        let recent = self.entries.iter().enumerate().rev();
        let rejected = recent.map_while(|(index, entry)| match &entry.decision {
            Decision::Reject(route) => Some((index + 1, &entry.change, route.as_slice())),
            Decision::Approve(_) => None,
        });
        let mut same = rejected.filter(|(_, recorded, _)| *recorded == change);
        same.next().map(|(revision, _, route)| (revision, route))
    }

    /// The route of a rejected revision, each edge with the revision that granted it. An edge
    /// the rejected change asked for itself has the rejected revision.
    ///
    /// The secret is followed along the route as the entries were recorded. An edge that has
    /// since been removed is found at the revision that granted it when the secret crossed.
    pub fn route_with_revisions(&self, revision: usize) -> Option<Vec<(Edge, usize)>> {
        let entry = self.entries.get(revision.checked_sub(1)?)?;
        let (Decision::Reject(route), Change::Add(requested)) = (&entry.decision, &entry.change)
        else {
            return None;
        };
        let ends = route.iter().zip(route.iter().skip(1));
        let mut hops = ends.map(|(from, to)| [from.clone(), to.clone()]);
        let mut next = hops.next();
        let mut granted: BTreeMap<&Edge, usize> = BTreeMap::new();
        let mut steps = Vec::new();
        for (index, earlier) in self.entries.iter().enumerate().take(revision - 1) {
            match (&earlier.decision, &earlier.change) {
                (Decision::Reject(_), _) => continue,
                (_, Change::Add(edges)) => edges.iter().for_each(|edge| {
                    granted.entry(edge).or_insert(index + 1);
                }),
                (_, Change::Remove(edges)) => edges.iter().for_each(|edge| {
                    granted.remove(edge);
                }),
            }
            while let Some(at) = next.as_ref().and_then(|hop| granted.get(hop)) {
                steps.push((next.take()?, *at));
                next = hops.next();
            }
        }
        // The rest of the route is over edges that are in force or requested.
        for hop in next.into_iter().chain(hops) {
            let at = granted.get(&hop).copied();
            let at = at.or_else(|| requested.contains(&hop).then_some(revision))?;
            steps.push((hop, at));
        }
        Some(steps)
    }

    /// Whether a grant may be decided on top of this history. It must be read with the same
    /// catalog, its subject must be new or recorded as the caller expects, and a node that
    /// reads what was released for a sink must not be given a way elsewhere.
    pub fn check_context(&self, context: Option<&GrantContext>, added: &[Edge]) -> Result<()> {
        let context = match (context, &self.catalog) {
            (None, None) => return Ok(()),
            (Some(context), Some(catalog)) if context.catalog == *catalog => context,
            (Some(_), Some(_)) => {
                return error::invalid("the ledger was started with another catalog");
            }
            (Some(_), None) => return error::invalid("the ledger was started without a catalog"),
            (None, Some(_)) => {
                return error::invalid(
                    "the ledger was started with a catalog, so it goes on from policies and not \
                     from plans",
                );
            }
        };
        let subject = &context.subject;
        if context.typed_by_person {
            self.check_similar_names([subject.as_str()].into_iter())?;
        }
        // A rejected change was never made, so it does not count.
        let is_recorded = || {
            self.entries.iter().any(|entry| {
                let (Change::Add(edges) | Change::Remove(edges)) = &entry.change;
                matches!(entry.decision, Decision::Approve(_))
                    && edges.iter().flatten().any(|name| name == subject)
            })
        };
        // The history is searched only if the answer matters, so that an interceptor's
        // decisions do not become slower as it grows.
        let mismatch = match context.expected_node {
            ExpectedNode::New => is_recorded().then_some("already in the ledger, so it is not new"),
            ExpectedNode::Existing => (!is_recorded()).then_some("not in the ledger, so it is new"),
            ExpectedNode::Either => None,
        };
        if let Some(mismatch) = mismatch {
            return error::invalid(format!("{subject} is {mismatch}"));
        }
        if context.release_points.is_empty() || added.is_empty() {
            return Ok(());
        }
        let mut edges = self.edges_in_force(subject);
        edges.extend(added.iter().cloned());
        match release_violation(&context.release_points, subject, &edges) {
            Some(reason) => error::unresolved(reason),
            None => Ok(()),
        }
    }

    /// Refuses a name that is not recorded but differs only in case or punctuation from one
    /// that is.
    fn check_similar_names<'a>(&self, names: impl Iterator<Item = &'a str>) -> Result<()> {
        let in_entries = self.entries.iter().flat_map(|entry| {
            let (Change::Add(edges) | Change::Remove(edges)) = &entry.change;
            edges.iter().flatten()
        });
        let recorded: BTreeSet<&str> = in_entries
            .chain(&self.sources)
            .chain(&self.sinks)
            .map(String::as_str)
            .collect();
        let by_key: BTreeMap<_, _> = (recorded.iter())
            .map(|name| (similarity_key(name), name))
            .collect();
        for name in names {
            match by_key.get(&similarity_key(name)) {
                Some(similar) if !recorded.contains(name) => {
                    return error::invalid(format!(
                        "{name} differs only in case or punctuation from {similar}, which the \
                         ledger holds"
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether a plan may be decided on top of this history.
    pub(super) fn check_plan(&self, plan: &Plan) -> Result<()> {
        self.check_context(plan.context.as_ref(), &plan.added())?;
        let sorted = |nodes: &[String]| {
            let mut sorted = nodes.to_vec();
            sorted.sort();
            sorted
        };
        if sorted(&plan.sources) != sorted(&self.sources)
            || sorted(&plan.sinks) != sorted(&self.sinks)
        {
            return error::invalid("the plan and the ledger name different sources or sinks");
        }
        match &plan.context {
            // A plan written by hand declares its own nodes, so it could misspell one.
            None => self.check_similar_names(plan.names()),
            Some(_) => Ok(()),
        }
    }

    /// Why the history cannot be replayed at all, if so.
    pub(super) fn find_defect(&self) -> Result<Option<String>> {
        if self.version != FORMAT || self.protocol != PROTOCOL {
            return Ok(Some(format!(
                "unsupported format {} for {:?}",
                self.version, self.protocol
            )));
        }
        let mut head = self.first_head()?;
        for entry in &self.entries {
            head = Self::next_head(&head, entry)?;
        }
        Ok((head != self.head)
            .then(|| format!("the entries chain to head {head}, not {}", self.head)))
    }

    /// Has the kernel decide the whole history again. It must decide each entry as recorded.
    pub fn replay(&self, kernel: &Kernel) -> Result<Replay> {
        self.replay_with(kernel, &[])
    }

    /// Decides a plan's steps after the history, without recording them.
    pub(super) fn decide_plan(&self, kernel: &Kernel, plan: &Plan) -> Result<Vec<Decision>> {
        self.check_plan(plan)?;
        match self.replay_with(kernel, &plan.steps)? {
            Replay::Consistent(outcome) => Ok(outcome.decisions),
            Replay::Invalid(reason) => {
                error::ledger(format!("the ledger does not replay: {reason}"))
            }
        }
    }

    fn replay_with(&self, kernel: &Kernel, steps: &[Change]) -> Result<Replay> {
        if let Some(defect) = self.find_defect()? {
            return Ok(Replay::Invalid(defect));
        }
        let changes = self.entries.iter().map(|entry| entry.change.clone());
        let plan = Plan {
            sources: self.sources.clone(),
            sinks: self.sinks.clone(),
            steps: changes.chain(steps.iter().cloned()).collect(),
            context: None,
        };
        if plan.steps.is_empty() {
            return error::ledger("the history holds no entries");
        }
        let recorded: Vec<_> = (self.entries.iter())
            .map(|entry| entry.decision.clone())
            .collect();
        // Compared exactly, routes included, so that a forged one is found. A kernel that
        // chooses another of several routes would therefore not replay an old ledger.
        match kernel.replay(&plan, &recorded)? {
            ReplayAnswer::Decided(outcome) => Ok(Replay::Consistent(outcome)),
            ReplayAnswer::Diverged { revision, decision } => {
                let was = revision
                    .checked_sub(1)
                    .and_then(|index| recorded.get(index));
                Ok(Replay::Invalid(format!(
                    "revision {revision} was recorded as {} and replays as {}",
                    to_json(&was)?,
                    to_json(&decision)?
                )))
            }
        }
    }
}
