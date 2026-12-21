//! Changes to a fleet: plans written by hand, and plans made from a grant.

use crate::catalog::ReleasePoint;
use crate::error::{self, Result};
use crate::yaml::{self, limited_list};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

const MAX_INPUT: u64 = 1024 * 1024;
/// Room for a workspace and a sandbox name of 63 bytes each and the count after them.
const MAX_NAME: usize = 160;

pub type Edge = [String; 2];

pub struct Plan {
    pub(crate) sources: Vec<String>,
    pub(crate) sinks: Vec<String>,
    pub(crate) steps: Vec<Change>,
    pub(crate) context: Option<GrantContext>,
}

/// What a ledger checks before it decides a plan that was made from a grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantContext {
    /// The text of the catalog that gave the grant's destinations their names.
    pub(crate) catalog: String,
    /// The catalog's release points. The subject's edges, old and new together, must respect
    /// them.
    pub(crate) release_points: Vec<ReleasePoint>,
    /// The node the grant is for.
    pub subject: String,
    pub expected_node: ExpectedNode,
    /// Whether a person typed the subject's name. If so, a name that is similar to a recorded
    /// one is refused as a likely mistake.
    pub typed_by_person: bool,
    /// See `Entry::basis`.
    pub basis: Option<serde_json::Value>,
}

/// Whether the caller expects the ledger to hold a grant's subject already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedNode {
    /// No approved entry names it.
    New,
    /// An approved entry names it. This finds a misspelt name.
    Existing,
    /// The caller does not know.
    Either,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    Add(Vec<Edge>),
    Remove(Vec<Edge>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanFile {
    version: u32,
    #[serde(deserialize_with = "limited_list")]
    sources: Vec<String>,
    #[serde(deserialize_with = "limited_list")]
    sinks: Vec<String>,
    #[serde(default, deserialize_with = "limited_list")]
    nodes: Vec<String>,
    #[serde(deserialize_with = "limited_list")]
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    #[serde(default, deserialize_with = "limited_list")]
    add: Vec<Edge>,
    #[serde(default, deserialize_with = "limited_list")]
    remove: Vec<Edge>,
}

impl Plan {
    /// A source or sink that no step mentions. In a plan that stands alone that is a
    /// mistake, most often a name spelt differently where it is used.
    pub fn unused_source_or_sink(&self) -> Option<&str> {
        let used: BTreeSet<&str> = self.names().collect();
        let endpoints = self.sources.iter().chain(&self.sinks);
        endpoints
            .map(String::as_str)
            .find(|name| !used.contains(name))
    }

    /// Every edge the plan's steps add.
    pub(crate) fn added(&self) -> Vec<Edge> {
        let added = self.steps.iter().filter_map(|change| match change {
            Change::Add(edges) => Some(edges),
            Change::Remove(_) => None,
        });
        added.flatten().cloned().collect()
    }

    pub(crate) fn basis(&self) -> Option<serde_json::Value> {
        self.context
            .as_ref()
            .and_then(|origin| origin.basis.clone())
    }

    pub fn context(&self) -> Option<&GrantContext> {
        self.context.as_ref()
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().flat_map(|change| {
            let (Change::Add(edges) | Change::Remove(edges)) = change;
            edges.iter().flatten().map(String::as_str)
        })
    }

    pub fn read(input: impl Read) -> Result<Self> {
        yaml::read::<PlanFile>(input, MAX_INPUT)?.validate(false)
    }

    /// A plan of one change, checked like one that was read from a file, except that the
    /// change may be empty. An empty change records an event.
    pub(crate) fn from_change(
        sources: Vec<String>,
        sinks: Vec<String>,
        nodes: Vec<String>,
        change: Change,
        origin: GrantContext,
    ) -> Result<Self> {
        let step = match change {
            Change::Add(add) => Step {
                add,
                remove: Vec::new(),
            },
            Change::Remove(remove) => Step {
                add: Vec::new(),
                remove,
            },
        };
        let document = PlanFile {
            version: 1,
            sources,
            sinks,
            nodes,
            steps: vec![step],
        };
        let mut plan = document.validate(true)?;
        plan.context = Some(origin);
        Ok(plan)
    }
}

impl PlanFile {
    fn validate(self, may_be_empty: bool) -> Result<Plan> {
        if self.version != 1 {
            return error::invalid(format!("unsupported plan version {}", self.version));
        }
        if self.sources.is_empty() || self.sinks.is_empty() || self.steps.is_empty() {
            return error::invalid("sources, sinks and steps must all be nonempty");
        }
        // A name used in a step must be declared, so that a misspelling is an error and not
        // a new node that happens to break a route.
        let mut declared = BTreeSet::new();
        let mut folded = BTreeMap::new();
        for name in self.sources.iter().chain(&self.sinks).chain(&self.nodes) {
            validate_name(name)?;
            if !declared.insert(name.as_str()) {
                return error::invalid(format!("{name} is declared twice"));
            }
            if let Some(other) = folded.insert(similarity_key(name), name) {
                return error::invalid(format!(
                    "{other} and {name} differ only in case or punctuation"
                ));
            }
        }

        let mut steps = Vec::with_capacity(self.steps.len());
        for (index, step) in self.steps.into_iter().enumerate() {
            let change = step
                .validate(&declared, may_be_empty)
                .map_err(|error| error.context(format!("step {}", index + 1)))?;
            steps.push(change);
        }
        Ok(Plan {
            sources: self.sources,
            sinks: self.sinks,
            steps,
            context: None,
        })
    }
}

impl Step {
    fn validate(self, declared: &BTreeSet<&str>, may_be_empty: bool) -> Result<Change> {
        for name in self.add.iter().chain(&self.remove).flatten() {
            validate_name(name)?;
            if !declared.contains(name.as_str()) {
                return error::invalid(format!(
                    "{name} is not a source, a sink or a declared node"
                ));
            }
        }
        match (self.add.is_empty(), self.remove.is_empty()) {
            (false, true) => Ok(Change::Add(self.add)),
            (true, false) => Ok(Change::Remove(self.remove)),
            (true, true) if may_be_empty => Ok(Change::Add(Vec::new())),
            _ => error::invalid("specify either add or remove with at least one edge"),
        }
    }
}

/// The letters and digits of a name, in lower case. Names with the same key are easily
/// mistaken for each other.
pub(crate) fn similarity_key(name: &str) -> String {
    let kept = name.chars().filter(char::is_ascii_alphanumeric);
    kept.map(|c| c.to_ascii_lowercase()).collect()
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    if name.len() > MAX_NAME {
        return error::invalid(format!("node name exceeds {MAX_NAME} bytes"));
    }
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.:/".contains(&c))
    {
        return error::invalid(format!("invalid node name: {name:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Plan;

    #[test]
    fn names_with_other_letters_or_digits_are_told_apart() {
        assert_eq!(
            super::similarity_key("./My_Docs:1/"),
            super::similarity_key("mydocs1")
        );
        let plan = "version: 1\nsources: [data]\nsinks: [public]\n\
                    nodes: [v1.2, v13, v1, docs, docs2, a/b, b/a]\n\
                    steps: [{add: [[data, v1.2], [v1.2, public]]}]";
        Plan::read(plan.as_bytes()).unwrap();
    }
}
