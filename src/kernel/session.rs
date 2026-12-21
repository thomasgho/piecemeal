//! A kernel that stays running and decides each change as it is sent, so that a decision
//! costs one step and not the history before it.

use super::protocol::{check_route, line, read_decision};
use super::{Decision, PROTOCOL, process};
use crate::error::{self, Error, Result};
use crate::plan::{Change, Edge, validate_name};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

const INVALID: &str = "invalid kernel response";

pub struct Session {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    sources: Vec<String>,
    sinks: Vec<String>,
    /// Every name sent so far. The kernel may answer with no other.
    names: BTreeSet<String>,
}

impl Session {
    pub(super) fn start(path: &Path, sources: &[String], sinks: &[String]) -> Result<Self> {
        let mut child = Command::new(path)
            .arg("follow")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| Error::kernel(format!("cannot start {}: {error}", path.display())))?;
        let input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let (found, lines) = mpsc::channel();
        // The answers are read on a thread of their own so that waiting for one can end.
        thread::spawn(move || {
            let answers = BufReader::new(output).lines().map_while(|line| line.ok());
            for answer in answers {
                if found.send(answer).is_err() {
                    break;
                }
            }
        });
        let mut session = Self {
            child,
            input,
            lines,
            sources: sources.to_vec(),
            sinks: sinks.to_vec(),
            names: BTreeSet::new(),
        };
        let opening = [
            format!("{PROTOCOL}\n"),
            session.name_line("sources", sources)?,
            session.name_line("sinks", sinks)?,
        ];
        session.send(&opening.concat())?;
        // The kernel repeats the opening once it has all of it.
        for sent in &opening {
            session.expect_echo(sent)?;
        }
        Ok(session)
    }

    /// A line of names. A word ends at a space and a line at a newline, so a name holding
    /// either would be read as something else.
    fn name_line<'a>(
        &mut self,
        kind: &str,
        names: impl IntoIterator<Item = &'a String> + Clone,
    ) -> Result<String> {
        for name in names.clone() {
            validate_name(name)?;
            self.names.insert(name.clone());
        }
        Ok(line(kind, names))
    }

    fn send(&mut self, text: &str) -> Result<()> {
        let written = self.input.write_all(text.as_bytes());
        let flushed = written.and_then(|()| self.input.flush());
        flushed.map_err(|error| Error::kernel(format!("the kernel stopped: {error}")))
    }

    /// One line of the kernel's answer, without its newline.
    fn read_line(&mut self) -> Result<String> {
        self.lines.recv_timeout(process::TIMEOUT).map_err(|_| {
            let _ = self.child.kill();
            Error::kernel("the kernel did not answer")
        })
    }

    /// Reads the kernel's copy of a line that was sent. Anything but the bytes sent means
    /// the two sides read it differently.
    fn expect_echo(&mut self, sent: &str) -> Result<()> {
        match self.read_line()? + "\n" == sent {
            true => Ok(()),
            false => error::kernel("the kernel understood the request differently"),
        }
    }

    /// The names on an answer line of the given kind, each of which was sent before.
    fn read_name_line(&mut self, kind: &str) -> Result<Vec<String>> {
        let answer = self.read_line()?;
        let mut words = answer.split(' ');
        if words.next() != Some(kind) {
            return error::kernel(INVALID);
        }
        let known = |name: &str| self.names.contains(name).then(|| name.to_string());
        let names: Option<Vec<String>> = words.map(known).collect();
        names.ok_or_else(|| Error::kernel(INVALID))
    }

    /// Decides one change after those sent before it.
    pub fn decide(&mut self, change: &Change) -> Result<Decision> {
        let (kind, edges) = match change {
            Change::Add(edges) => ("add", edges),
            Change::Remove(edges) => ("remove", edges),
        };
        let sent = self.name_line(kind, edges.iter().flatten())?;
        self.send(&sent)?;
        self.expect_echo(&sent)?;
        let answer = self.read_line()?;
        let words: Vec<&str> = answer.split(' ').collect();
        let decision = read_decision(&words).ok_or_else(|| Error::kernel(INVALID))?;
        let (Decision::Approve(named) | Decision::Reject(named)) = &decision;
        if !named.iter().all(|name| self.names.contains(name)) {
            return error::kernel(INVALID);
        }
        if let Decision::Reject(route) = &decision {
            check_route(&self.sources, &self.sinks, route)?;
        }
        Ok(decision)
    }

    /// Whether every one of the edges is already in force.
    pub fn are_in_force(&mut self, edges: &[Edge]) -> Result<bool> {
        let sent = self.name_line("granted", edges.iter().flatten())?;
        self.send(&sent)?;
        self.expect_echo(&sent)?;
        match self.read_line()?.as_str() {
            "yes" => Ok(true),
            "no" => Ok(false),
            _ => error::kernel(INVALID),
        }
    }

    /// The grants in force and the nodes that could hold a secret.
    pub fn state(&mut self) -> Result<(Vec<Edge>, Vec<String>)> {
        self.send("state\n")?;
        let granted = self.read_name_line("grants")?;
        let exposed = self.read_name_line("exposed")?;
        if granted.len() % 2 != 0 {
            return error::kernel(INVALID);
        }
        let edge = |pair: &[String]| [pair[0].clone(), pair[1].clone()];
        Ok((granted.chunks(2).map(edge).collect(), exposed))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
