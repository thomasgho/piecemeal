use crate::catalog::ReleasePoint;
use crate::error::{self, Result};
use crate::yaml;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

const MAX_INPUT: usize = 1024 * 1024;
const MAX_NAME: usize = 160;

pub type Edge = [String; 2];

pub struct Plan {
    pub(crate) sources: Vec<String>,
    pub(crate) sinks: Vec<String>,
    pub(crate) steps: Vec<Change>,
    pub(crate) context: Option<GrantContext>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantContext {
    pub(crate) catalog: String,
    pub(crate) release_points: Vec<ReleasePoint>,
    pub subject: String,
    pub expected_node: ExpectedNode,
    pub typed_by_person: bool,
    pub basis: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedNode {
    New,
    Existing,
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
    sources: Vec<String>,
    sinks: Vec<String>,
    #[serde(default)]
    nodes: Vec<String>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    #[serde(default)]
    add: Vec<Edge>,
    #[serde(default)]
    remove: Vec<Edge>,
}

impl Plan {
    pub fn unused_source_or_sink(&self) -> Option<&str> {
        let used: BTreeSet<&str> = self.names().collect();
        self.sources
            .iter()
            .chain(&self.sinks)
            .map(String::as_str)
            .find(|name| !used.contains(name))
    }

    pub(crate) fn added(&self) -> Vec<Edge> {
        self.steps
            .iter()
            .filter_map(|change| match change {
                Change::Add(edges) => Some(edges),
                Change::Remove(_) => None,
            })
            .flatten()
            .cloned()
            .collect()
    }

    pub(crate) fn basis(&self) -> Option<serde_json::Value> {
        let basis = self.context.as_ref()?.basis.clone();
        basis.filter(|basis| !basis.is_null())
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

pub(crate) fn similarity_key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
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
