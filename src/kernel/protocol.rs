use super::{Decision, PROTOCOL};
use crate::plan::{Change, Plan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Serialize)]
pub(super) struct Request<'a> {
    protocol: &'static str,
    sources: &'a [String],
    sinks: &'a [String],
    steps: &'a [Change],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    protocol: String,
    decisions: Vec<Decision>,
}

impl<'a> Request<'a> {
    pub(super) fn new(plan: &'a Plan) -> Self {
        Self {
            protocol: PROTOCOL,
            sources: &plan.sources,
            sinks: &plan.sinks,
            steps: &plan.steps,
        }
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>, String> {
        let mut line = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        line.push(b'\n');
        Ok(line)
    }

    pub(super) fn decode(&self, output: &[u8]) -> Result<Vec<Decision>, String> {
        let response: Response = serde_json::from_slice(output)
            .map_err(|error| format!("invalid kernel response: {error}"))?;
        if response.protocol != PROTOCOL || response.decisions.len() != self.steps.len() {
            return Err("kernel protocol or decision count mismatch".into());
        }
        let nodes = self.nodes();
        for decision in &response.decisions {
            let (Decision::Approve(named) | Decision::Reject(named)) = decision;
            if let Some(unknown) = named.iter().find(|name| !nodes.contains(name.as_str())) {
                return Err(format!("unknown kernel node {unknown:?}"));
            }
            if let Decision::Reject(witness) = decision {
                self.check_endpoints(witness)?;
            }
        }
        Ok(response.decisions)
    }

    fn check_endpoints(&self, witness: &[String]) -> Result<(), String> {
        match witness {
            [first, .., last] if self.sources.contains(first) && self.sinks.contains(last) => {
                Ok(())
            }
            _ => Err("invalid kernel witness".into()),
        }
    }

    fn nodes(&self) -> BTreeSet<&'a str> {
        let mut nodes = BTreeSet::new();
        nodes.extend(self.sources.iter().chain(self.sinks).map(String::as_str));
        for change in self.steps {
            let (Change::Add(edges) | Change::Remove(edges)) = change;
            nodes.extend(edges.iter().flatten().map(String::as_str));
        }
        nodes
    }
}

#[cfg(test)]
mod tests;
