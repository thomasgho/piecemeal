use super::{Decision, PROTOCOL};
use crate::plan::{Change, Edge, Plan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

type NodeId = usize;

#[derive(Serialize)]
pub(super) struct Request<'a> {
    protocol: &'static str,
    sources: Vec<NodeId>,
    sinks: Vec<NodeId>,
    steps: Vec<IndexedChange>,
    #[serde(skip)]
    names: Vec<&'a str>,
}

#[derive(Serialize, Default)]
struct IndexedChange {
    add: Vec<[NodeId; 2]>,
    remove: Vec<[NodeId; 2]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    protocol: String,
    decisions: Vec<IndexedDecision>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum IndexedDecision {
    Approve(Vec<NodeId>),
    Reject(Vec<NodeId>),
}

impl<'a> Request<'a> {
    pub(super) fn new(plan: &'a Plan) -> Self {
        let names = node_names(plan);
        let index = |name: &String| names.binary_search(&name.as_str()).expect("indexed node");
        let edge = |[from, to]: &Edge| [index(from), index(to)];
        let steps = plan
            .steps
            .iter()
            .map(|change| match change {
                Change::Add(edges) => IndexedChange {
                    add: edges.iter().map(edge).collect(),
                    ..Default::default()
                },
                Change::Remove(edges) => IndexedChange {
                    remove: edges.iter().map(edge).collect(),
                    ..Default::default()
                },
            })
            .collect();

        Self {
            protocol: PROTOCOL,
            sources: plan.sources.iter().map(index).collect(),
            sinks: plan.sinks.iter().map(index).collect(),
            steps,
            names,
        }
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>, String> {
        let mut line = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        line.push(b'\n');
        Ok(line)
    }

    pub(super) fn decode(&self, output: &[u8]) -> Result<Vec<Decision<'a>>, String> {
        let response: Response = serde_json::from_slice(output)
            .map_err(|error| format!("invalid kernel response: {error}"))?;
        if response.protocol != PROTOCOL || response.decisions.len() != self.steps.len() {
            return Err("kernel protocol or decision count mismatch".into());
        }
        response
            .decisions
            .into_iter()
            .map(|decision| self.resolve(decision))
            .collect()
    }

    fn resolve(&self, decision: IndexedDecision) -> Result<Decision<'a>, String> {
        match decision {
            IndexedDecision::Approve(nodes) => Ok(Decision::Approve {
                newly_exposed: self.labels(nodes)?,
            }),
            IndexedDecision::Reject(nodes) => {
                let [first, .., last] = nodes.as_slice() else {
                    return Err("invalid kernel witness".into());
                };
                if !self.sources.contains(first) || !self.sinks.contains(last) {
                    return Err("invalid kernel witness".into());
                }
                Ok(Decision::Reject {
                    witness: self.labels(nodes)?,
                })
            }
        }
    }

    fn labels(&self, nodes: Vec<NodeId>) -> Result<Vec<&'a str>, String> {
        nodes
            .into_iter()
            .map(|id| {
                self.names
                    .get(id)
                    .copied()
                    .ok_or_else(|| format!("unknown kernel node {id}"))
            })
            .collect()
    }
}

fn node_names(plan: &Plan) -> Vec<&str> {
    let mut names = BTreeSet::new();
    names.extend(plan.sources.iter().chain(&plan.sinks).map(String::as_str));
    for change in &plan.steps {
        let (Change::Add(edges) | Change::Remove(edges)) = change;
        names.extend(edges.iter().flatten().map(String::as_str));
    }
    names.into_iter().collect()
}

#[cfg(test)]
mod tests;
