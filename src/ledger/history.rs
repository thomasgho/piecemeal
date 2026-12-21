use crate::error::{self, Error, Result};
use crate::graph::{Change, Edge, similarity_key};
use crate::kernel::{Decision, PROTOCOL};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub change: Change,
    pub decision: Decision,
    pub basis: Option<serde_json::Value>,
}

impl Entry {
    pub fn is_approved(&self) -> bool {
        matches!(self.decision, Decision::Approve(_))
    }
}

#[derive(Debug)]
pub struct History {
    pub sources: Vec<String>,
    pub sinks: Vec<String>,
    pub(super) catalog: Option<String>,
    pub entries: Vec<Entry>,
    pub head: String,
    edges_by_node: HashMap<String, BTreeSet<Edge>>,
}

pub(super) fn to_json(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(Error::ledger)
}

// Compact JSON contains no newline, so parts cannot run together.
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

    pub(super) fn first_head(&self) -> Result<String> {
        let fleet = chain(PROTOCOL, [&to_json(&self.sources)?, &to_json(&self.sinks)?]);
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
        if entry.is_approved() {
            self.apply(&entry.change);
        }
        self.entries.push(entry);
        Ok(())
    }

    fn apply(&mut self, change: &Change) {
        for edge in change.edges() {
            for node in edge {
                let in_force = self.edges_by_node.entry(node.clone()).or_default();
                match change {
                    Change::Add(_) => in_force.insert(edge.clone()),
                    Change::Remove(_) => in_force.remove(edge),
                };
            }
        }
    }

    /// Revisions count from 1.
    pub fn entry(&self, revision: usize) -> Option<&Entry> {
        self.entries.get(revision.checked_sub(1)?)
    }

    pub fn catalog(&self) -> Option<&str> {
        self.catalog.as_deref()
    }

    pub fn edges_in_force(&self, node: &str) -> BTreeSet<Edge> {
        self.edges_by_node.get(node).cloned().unwrap_or_default()
    }

    pub(super) fn is_in_force(&self, edge: &Edge) -> bool {
        let [from, _] = edge;
        self.edges_by_node
            .get(from)
            .is_some_and(|edges| edges.contains(edge))
    }

    pub fn standing_rejection(&self, change: &Change) -> Option<(usize, &[String])> {
        self.entries
            .iter()
            .enumerate()
            .rev()
            .map_while(|(index, entry)| match &entry.decision {
                Decision::Reject(route) => Some((index + 1, &entry.change, route.as_slice())),
                Decision::Approve(_) => None,
            })
            .find(|(_, recorded, _)| *recorded == change)
            .map(|(revision, _, route)| (revision, route))
    }

    pub fn route_with_revisions(&self, revision: usize) -> Option<Vec<(Edge, usize)>> {
        let entry = self.entry(revision)?;
        let (Decision::Reject(route), Change::Add(requested)) = (&entry.decision, &entry.change)
        else {
            return None;
        };
        let mut hops = route
            .iter()
            .zip(route.iter().skip(1))
            .map(|(from, to)| [from.clone(), to.clone()]);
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
        for hop in next.into_iter().chain(hops) {
            let at = granted
                .get(&hop)
                .copied()
                .or_else(|| requested.contains(&hop).then_some(revision))?;
            steps.push((hop, at));
        }
        Some(steps)
    }

    pub fn names_approved(&self, node: &str) -> bool {
        let mut approved = self.entries.iter().filter(|entry| entry.is_approved());
        approved.any(|entry| entry.change.names().any(|name| name == node))
    }

    pub(crate) fn check_similar_names<'a>(
        &self,
        names: impl Iterator<Item = &'a str>,
    ) -> Result<()> {
        let recorded: BTreeSet<&str> = self
            .entries
            .iter()
            .flat_map(|entry| entry.change.names())
            .chain(&self.sources)
            .chain(&self.sinks)
            .map(String::as_str)
            .collect();
        let by_key: BTreeMap<_, _> = recorded
            .iter()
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
}
