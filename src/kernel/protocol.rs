use super::{Decision, Outcome, PROTOCOL};
use crate::plan::{Change, Edge, Plan};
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
    grants: Vec<Edge>,
    exposed: Vec<String>,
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

    pub(super) fn decode(&self, output: &[u8]) -> Result<Outcome, String> {
        let response: Response = serde_json::from_slice(output)
            .map_err(|error| format!("invalid kernel response: {error}"))?;
        if response.protocol != PROTOCOL || response.decisions.len() != self.steps.len() {
            return Err("kernel protocol or decision count mismatch".into());
        }
        let nodes = self.nodes();
        let decided = response.decisions.iter().flat_map(|decision| {
            let (Decision::Approve(named) | Decision::Reject(named)) = decision;
            named
        });
        let state = response.grants.iter().flatten().chain(&response.exposed);
        if let Some(unknown) = decided
            .chain(state)
            .find(|name| !nodes.contains(name.as_str()))
        {
            return Err(format!("unknown kernel node {unknown:?}"));
        }
        for decision in &response.decisions {
            if let Decision::Reject(witness) = decision {
                self.check_route(witness)?;
            }
        }
        Ok(Outcome {
            decisions: response.decisions,
            grants: response.grants,
            exposed: response.exposed,
        })
    }

    /// A route runs from a source to a sink, reaches no other sink and repeats no node. The
    /// kernel is proved to answer so. This catches a program that is not the kernel.
    fn check_route(&self, witness: &[String]) -> Result<(), String> {
        let distinct: BTreeSet<_> = witness.iter().collect();
        match witness {
            [first, between @ .., last]
                if self.sources.contains(first)
                    && self.sinks.contains(last)
                    && between.iter().all(|node| !self.sinks.contains(node))
                    && distinct.len() == witness.len() =>
            {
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
