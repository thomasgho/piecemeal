use serde::de::{Deserializer, Error, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::BTreeSet;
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
                        "the plan holds more than {MAX_ITEMS} steps and edges"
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
