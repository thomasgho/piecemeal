use super::{Answer, Decision, Outcome, PROTOCOL};
use crate::plan::{Change, Plan};
use std::collections::BTreeSet;

/// A plan as text for the kernel: one line each for the protocol, the sources and the sinks,
/// then one line per step. A step that was decided before is followed by that decision.
pub(super) struct Request<'a> {
    plan: &'a Plan,
    recorded: usize,
    text: String,
}

fn line<'a>(kind: &str, names: impl IntoIterator<Item = &'a String>) -> String {
    let mut line = kind.to_string();
    for name in names {
        line.push(' ');
        line.push_str(name);
    }
    line.push('\n');
    line
}

fn decision_line(decision: &Decision) -> String {
    match decision {
        Decision::Approve(nodes) => line("approve", nodes),
        Decision::Reject(nodes) => line("reject", nodes),
    }
}

fn read_decision(words: &[&str]) -> Option<Decision> {
    let nodes = words
        .get(1..)?
        .iter()
        .map(|word| word.to_string())
        .collect();
    match *words.first()? {
        "approve" => Some(Decision::Approve(nodes)),
        "reject" => Some(Decision::Reject(nodes)),
        _ => None,
    }
}

impl<'a> Request<'a> {
    pub(super) fn new(plan: &'a Plan, recorded: &[Decision]) -> Self {
        let mut text = format!("{PROTOCOL}\n");
        text += &line("sources", &plan.sources);
        text += &line("sinks", &plan.sinks);
        for (index, change) in plan.steps.iter().enumerate() {
            text += &match change {
                Change::Add(edges) => line("add", edges.iter().flatten()),
                Change::Remove(edges) => line("remove", edges.iter().flatten()),
            };
            if let Some(decision) = recorded.get(index) {
                text += &decision_line(decision);
            }
        }
        Self {
            plan,
            recorded: recorded.len(),
            text,
        }
    }

    pub(super) fn encode(&self) -> &[u8] {
        self.text.as_bytes()
    }

    pub(super) fn decode(&self, output: &[u8]) -> Result<Answer, String> {
        let invalid = || "invalid kernel response".to_string();
        let output = std::str::from_utf8(output).map_err(|_| invalid())?;
        // The kernel repeats the request as it understood it. Anything but the bytes that
        // were sent means the two sides read the plan differently.
        let answer = output
            .strip_prefix(self.text.as_str())
            .and_then(|rest| rest.strip_prefix('\n'))
            .ok_or("the kernel understood the request differently")?;
        let lines: Vec<Vec<&str>> = answer
            .strip_suffix('\n')
            .ok_or_else(invalid)?
            .split('\n')
            .map(|line| line.split(' ').collect())
            .collect();
        let answer = match lines.as_slice() {
            [only] if only.first() == Some(&"diverged") => match only.as_slice() {
                [_, revision, decision @ ..] => Answer::Diverged {
                    revision: revision.parse().map_err(|_| invalid())?,
                    decision: read_decision(decision).ok_or_else(invalid)?,
                },
                _ => return Err(invalid()),
            },
            [decisions @ .., grants, exposed] => match (grants.as_slice(), exposed.as_slice()) {
                (["grants", granted @ ..], ["exposed", nodes @ ..])
                    if granted.len() % 2 == 0
                        && decisions.len() + self.recorded == self.plan.steps.len() =>
                {
                    let decisions: Option<Vec<_>> =
                        decisions.iter().map(|line| read_decision(line)).collect();
                    let pair = |pair: &[&str]| [pair[0].to_string(), pair[1].to_string()];
                    Answer::Decided(Outcome {
                        decisions: decisions.ok_or_else(invalid)?,
                        grants: granted.chunks(2).map(pair).collect(),
                        exposed: nodes.iter().map(|node| node.to_string()).collect(),
                    })
                }
                _ => return Err(invalid()),
            },
            _ => return Err(invalid()),
        };
        self.validate(&answer)?;
        Ok(answer)
    }

    fn validate(&self, answer: &Answer) -> Result<(), String> {
        let empty = Outcome::default();
        let (decisions, state) = match answer {
            Answer::Decided(outcome) => (outcome.decisions.as_slice(), outcome),
            Answer::Diverged { revision, decision } => {
                if !(1..=self.recorded).contains(revision) {
                    return Err("invalid kernel response".into());
                }
                (std::slice::from_ref(decision), &empty)
            }
        };
        let nodes = self.nodes();
        let decided = decisions.iter().flat_map(|decision| {
            let (Decision::Approve(named) | Decision::Reject(named)) = decision;
            named
        });
        let reported = state.grants.iter().flatten().chain(&state.exposed);
        if let Some(unknown) = decided
            .chain(reported)
            .find(|name| !nodes.contains(name.as_str()))
        {
            return Err(format!("unknown kernel node {unknown:?}"));
        }
        for decision in decisions {
            if let Decision::Reject(witness) = decision {
                self.check_route(witness)?;
            }
        }
        Ok(())
    }

    /// A route runs from a source to a sink, reaches no other sink and repeats no node. The
    /// kernel is proved to answer so. This catches a program that is not the kernel.
    fn check_route(&self, witness: &[String]) -> Result<(), String> {
        let distinct: BTreeSet<_> = witness.iter().collect();
        match witness {
            [first, between @ .., last]
                if self.plan.sources.contains(first)
                    && self.plan.sinks.contains(last)
                    && between.iter().all(|node| !self.plan.sinks.contains(node))
                    && distinct.len() == witness.len() =>
            {
                Ok(())
            }
            _ => Err("invalid kernel witness".into()),
        }
    }

    fn nodes(&self) -> BTreeSet<&'a str> {
        let endpoints = self.plan.sources.iter().chain(&self.plan.sinks);
        endpoints
            .map(String::as_str)
            .chain(self.plan.names())
            .collect()
    }
}

#[cfg(test)]
mod tests;
