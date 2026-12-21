use super::{Decision, Outcome, PROTOCOL, ReplayAnswer};
use crate::error::{self, Error, Result};
use crate::plan::{Change, Edge, Plan, validate_name};
use std::collections::BTreeSet;

/// A plan as text for the kernel: one line each for the protocol, the sources and the sinks,
/// then one line per step. A step that was decided before is followed by that decision.
pub(super) struct Request<'a> {
    plan: &'a Plan,
    recorded: &'a [Decision],
    text: String,
}

pub(super) fn line<'a>(kind: &str, names: impl IntoIterator<Item = &'a String>) -> String {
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

pub(super) fn read_decision(words: &[&str]) -> Option<Decision> {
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

/// An edge from the two names it has in the kernel's answer.
pub(super) fn edge<T: AsRef<str>>(names: &[T]) -> Option<Edge> {
    match names {
        [from, to] => Some([from.as_ref().to_string(), to.as_ref().to_string()]),
        _ => None,
    }
}

/// A route runs from a source to a sink, reaches no other sink and repeats no node. The
/// kernel is proved to answer so. This catches a program that is not the kernel.
pub(super) fn check_route(sources: &[String], sinks: &[String], route: &[String]) -> Result<()> {
    let distinct: BTreeSet<_> = route.iter().collect();
    match route {
        [first, between @ .., last]
            if sources.contains(first)
                && sinks.contains(last)
                && between.iter().all(|node| !sinks.contains(node))
                && distinct.len() == route.len() =>
        {
            Ok(())
        }
        _ => error::kernel("invalid kernel route"),
    }
}

impl<'a> Request<'a> {
    pub(super) fn new(plan: &'a Plan, recorded: &'a [Decision]) -> Result<Self> {
        if recorded.len() > plan.steps.len() {
            return error::kernel("more decisions than steps");
        }
        // A word ends at a space and a line at a newline, so a name holding either would be
        // read as something else. Names from a ledger or a bundle arrive here unchecked.
        let decided = recorded.iter().flat_map(|decision| {
            let (Decision::Approve(nodes) | Decision::Reject(nodes)) = decision;
            nodes
        });
        let endpoints = plan.sources.iter().chain(&plan.sinks);
        let listed = endpoints.chain(decided).map(String::as_str);
        for name in listed.chain(plan.names()) {
            validate_name(name)?;
        }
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
        Ok(Self {
            plan,
            recorded,
            text,
        })
    }

    pub(super) fn encode(&self) -> &[u8] {
        self.text.as_bytes()
    }

    pub(super) fn decode(&self, output: &[u8]) -> Result<ReplayAnswer> {
        let invalid = || Error::kernel("invalid kernel response");
        let output = std::str::from_utf8(output).map_err(|_| invalid())?;
        // The kernel repeats the request as it understood it. Anything but the bytes that
        // were sent means the two sides read the plan differently.
        let answer = output
            .strip_prefix(self.text.as_str())
            .and_then(|rest| rest.strip_prefix('\n'))
            .ok_or_else(|| Error::kernel("the kernel understood the request differently"))?;
        let lines: Vec<Vec<&str>> = answer
            .strip_suffix('\n')
            .ok_or_else(invalid)?
            .split('\n')
            .map(|line| line.split(' ').collect())
            .collect();
        let answer = match lines.as_slice() {
            [only] if only.first() == Some(&"diverged") => match only.as_slice() {
                [_, revision, decision @ ..] => ReplayAnswer::Diverged {
                    revision: revision
                        .parse()
                        .ok()
                        .filter(|number: &usize| number.to_string() == *revision)
                        .ok_or_else(invalid)?,
                    decision: read_decision(decision).ok_or_else(invalid)?,
                },
                _ => return Err(invalid()),
            },
            [decisions @ .., grants, exposed] => match (grants.as_slice(), exposed.as_slice()) {
                (["grants", granted @ ..], ["exposed", nodes @ ..])
                    if decisions.len() + self.recorded.len() == self.plan.steps.len() =>
                {
                    let decisions: Option<Vec<_>> =
                        decisions.iter().map(|line| read_decision(line)).collect();
                    let grants: Option<Vec<_>> = granted.chunks(2).map(edge).collect();
                    ReplayAnswer::Decided(Outcome {
                        decisions: decisions.ok_or_else(invalid)?,
                        grants: grants.ok_or_else(invalid)?,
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

    fn validate(&self, answer: &ReplayAnswer) -> Result<()> {
        let empty = Outcome::default();
        let (decisions, state) = match answer {
            ReplayAnswer::Decided(outcome) => (outcome.decisions.as_slice(), outcome),
            ReplayAnswer::Diverged { revision, decision } => {
                let recorded = revision
                    .checked_sub(1)
                    .and_then(|index| self.recorded.get(index));
                match recorded {
                    Some(recorded) if recorded != decision => {}
                    _ => return error::kernel("invalid kernel response"),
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
            return error::kernel(format!("unknown kernel node {unknown:?}"));
        }
        for decision in decisions {
            if let Decision::Reject(route) = decision {
                check_route(&self.plan.sources, &self.plan.sinks, route)?;
            }
        }
        Ok(())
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
