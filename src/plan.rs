use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Read;

const MAX_INPUT: u64 = 1024 * 1024;
const MAX_NAME: usize = 128;

pub type Edge = [String; 2];

pub struct Plan {
    pub(crate) sources: Vec<String>,
    pub(crate) sinks: Vec<String>,
    pub(crate) steps: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    Add(Vec<Edge>),
    Remove(Vec<Edge>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    sources: Vec<String>,
    sinks: Vec<String>,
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
    pub fn read(input: impl Read) -> Result<Self, String> {
        let mut data = Vec::new();
        input
            .take(MAX_INPUT + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() > MAX_INPUT as usize {
            return Err("plan exceeds 1 MiB".into());
        }
        let document: Document = serde_yaml_ng::from_slice(&data).map_err(|e| e.to_string())?;
        document.validate()
    }
}

impl Document {
    fn validate(self) -> Result<Plan, String> {
        if self.version != 1 {
            return Err(format!("unsupported plan version {}", self.version));
        }
        if self.sources.is_empty() || self.sinks.is_empty() || self.steps.is_empty() {
            return Err("sources, sinks and steps must all be nonempty".into());
        }
        let mut endpoints = BTreeSet::new();
        for name in self.sources.iter().chain(&self.sinks) {
            validate_name(name)?;
            if !endpoints.insert(name) {
                return Err(format!("duplicate source or sink: {name}"));
            }
        }

        let mut steps = Vec::with_capacity(self.steps.len());
        for (index, step) in self.steps.into_iter().enumerate() {
            let change = step
                .validate()
                .map_err(|error| format!("step {}: {error}", index + 1))?;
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
    fn validate(self) -> Result<Change, String> {
        for name in self.add.iter().chain(&self.remove).flatten() {
            validate_name(name)?;
        }
        match (self.add.is_empty(), self.remove.is_empty()) {
            (false, true) => Ok(Change::Add(self.add)),
            (true, false) => Ok(Change::Remove(self.remove)),
            _ => Err("specify either add or remove with at least one edge".into()),
        }
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.len() > MAX_NAME {
        return Err(format!("node name exceeds {MAX_NAME} bytes"));
    }
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.:/".contains(&c))
    {
        return Err(format!("invalid node name: {name:?}"));
    }
    Ok(())
}
