use serde::de::{Deserializer, Error, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Read;
use std::marker::PhantomData;

const MAX_INPUT: u64 = 1024 * 1024;
const MAX_NAME: usize = 128;
const MAX_ITEMS: usize = 100_000;

thread_local! {
    static ITEMS: Cell<usize> = const { Cell::new(0) };
}

/// Reads a list while counting its items against one limit for the whole plan. A YAML alias
/// can repeat a list without repeating its text, so the size of the file is no bound.
fn counted<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Counted<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Counted<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a list")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Vec<T>, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = list.next_element()? {
                let read = ITEMS.get() + 1;
                if read > MAX_ITEMS {
                    return Err(A::Error::custom(format!(
                        "the plan holds more than {MAX_ITEMS} entries"
                    )));
                }
                ITEMS.set(read);
                items.push(item);
            }
            Ok(items)
        }
    }

    deserializer.deserialize_seq(Counted(PhantomData))
}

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
    #[serde(deserialize_with = "counted")]
    sources: Vec<String>,
    #[serde(deserialize_with = "counted")]
    sinks: Vec<String>,
    #[serde(default, deserialize_with = "counted")]
    nodes: Vec<String>,
    #[serde(deserialize_with = "counted")]
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    #[serde(default, deserialize_with = "counted")]
    add: Vec<Edge>,
    #[serde(default, deserialize_with = "counted")]
    remove: Vec<Edge>,
}

impl Plan {
    /// A source or sink that no step mentions. In a plan that stands alone that is a
    /// mistake, most often a name spelt differently where it is used.
    pub fn unused_endpoint(&self) -> Option<&str> {
        let used: BTreeSet<&str> = self.names().collect();
        let endpoints = self.sources.iter().chain(&self.sinks);
        endpoints
            .map(String::as_str)
            .find(|name| !used.contains(name))
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().flat_map(|change| {
            let (Change::Add(edges) | Change::Remove(edges)) = change;
            edges.iter().flatten().map(String::as_str)
        })
    }

    pub fn read(input: impl Read) -> Result<Self, String> {
        let mut data = Vec::new();
        input
            .take(MAX_INPUT + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() > MAX_INPUT as usize {
            return Err("plan exceeds 1 MiB".into());
        }
        ITEMS.set(0);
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
        // A name used in a step must be declared, so that a misspelling is an error and not
        // a new node that happens to break a route.
        let mut declared = BTreeSet::new();
        let mut folded = BTreeMap::new();
        for name in self.sources.iter().chain(&self.sinks).chain(&self.nodes) {
            validate_name(name)?;
            if !declared.insert(name.as_str()) {
                return Err(format!("{name} is declared twice"));
            }
            if let Some(other) = folded.insert(alike(name), name) {
                return Err(format!(
                    "{other} and {name} differ only in case or punctuation"
                ));
            }
        }

        let mut steps = Vec::with_capacity(self.steps.len());
        for (index, step) in self.steps.into_iter().enumerate() {
            let change = step
                .validate(&declared)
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
    fn validate(self, declared: &BTreeSet<&str>) -> Result<Change, String> {
        for name in self.add.iter().chain(&self.remove).flatten() {
            validate_name(name)?;
            if !declared.contains(name.as_str()) {
                return Err(format!("{name} is not a source, a sink or a declared node"));
            }
        }
        match (self.add.is_empty(), self.remove.is_empty()) {
            (false, true) => Ok(Change::Add(self.add)),
            (true, false) => Ok(Change::Remove(self.remove)),
            _ => Err("specify either add or remove with at least one edge".into()),
        }
    }
}

/// What two names share when they differ only in case or punctuation: their runs of
/// letters and digits, in order.
pub(crate) fn alike(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

pub(crate) fn validate_name(name: &str) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use super::Plan;

    #[test]
    fn names_with_other_letters_or_digits_are_told_apart() {
        let plan = "version: 1\nsources: [data]\nsinks: [public]\n\
                    nodes: [v1.2, v12, v1, docs, docs2, a/b, ab, b/a]\n\
                    steps: [{add: [[data, v1.2], [v1.2, public]]}]";
        Plan::read(plan.as_bytes()).unwrap();
    }
}
