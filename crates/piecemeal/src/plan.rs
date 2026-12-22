use crate::error::{self, Result};
use crate::graph::{Change, Edge, similarity_key, validate_name};
use crate::yaml;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

const MAX_INPUT: usize = 1024 * 1024;

pub struct Plan {
    pub(crate) sources: Vec<String>,
    pub(crate) sinks: Vec<String>,
    pub(crate) steps: Vec<Change>,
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
    pub fn read(input: impl Read) -> Result<Self> {
        yaml::read::<PlanFile>(input, MAX_INPUT)?.validate()
    }

    pub fn unused_source_or_sink(&self) -> Option<&str> {
        let used: BTreeSet<&String> = self.steps.iter().flat_map(Change::names).collect();
        let mut listed = self.sources.iter().chain(&self.sinks);
        listed.find(|name| !used.contains(name)).map(String::as_str)
    }
}

impl PlanFile {
    fn validate(self) -> Result<Plan> {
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
                .validate(&declared)
                .map_err(|error| error.context(format!("step {}", index + 1)))?;
            steps.push(change);
        }
        Ok(Plan {
            sources: self.sources,
            sinks: self.sinks,
            steps,
        })
    }
}

impl Step {
    fn validate(self, declared: &BTreeSet<&str>) -> Result<Change> {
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
            _ => error::invalid("specify either add or remove with at least one edge"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Plan;

    #[test]
    fn similar_names() {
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
