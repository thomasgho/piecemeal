use super::{Decision, PROTOCOL};
use crate::error::{self, Error, Result};
use crate::graph::{Change, Edge, validate_name};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

const INVALID: &str = "invalid kernel response";
const TIMEOUT: Duration = Duration::from_secs(5);

fn line<'a>(kind: &str, names: impl IntoIterator<Item = &'a String>) -> String {
    let mut line = kind.to_string();
    for name in names {
        line.push(' ');
        line.push_str(name);
    }
    line.push('\n');
    line
}

fn read_decision(words: &[&str]) -> Option<Decision> {
    let nodes = words
        .get(1..)?
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    match *words.first()? {
        "approve" => Some(Decision::Approve(nodes)),
        "reject" => Some(Decision::Reject(nodes)),
        _ => None,
    }
}

fn edge<T: AsRef<str>>(names: &[T]) -> Option<Edge> {
    match names {
        [from, to] => Some([from.as_ref().to_string(), to.as_ref().to_string()]),
        _ => None,
    }
}

fn check_route(sources: &[String], sinks: &[String], route: &[String]) -> Result<()> {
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

pub struct Session {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    sources: Vec<String>,
    sinks: Vec<String>,
    names: BTreeSet<String>,
}

impl Session {
    pub(super) fn start(path: &Path, sources: &[String], sinks: &[String]) -> Result<Self> {
        let mut child = Command::new(path)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| Error::kernel(format!("cannot start {}: {error}", path.display())))?;
        let input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let (found, lines) = mpsc::channel();
        thread::spawn(move || {
            let mut output = BufReader::new(output);
            loop {
                let mut line = String::new();
                // A line without its end was cut short.
                match output.read_line(&mut line) {
                    Ok(_) if line.ends_with('\n') => line.pop(),
                    _ => break,
                };
                if found.send(line).is_err() {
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
        for sent in &opening {
            session.expect_echo(sent)?;
        }
        Ok(session)
    }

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
        written
            .and_then(|()| self.input.flush())
            .map_err(|error| Error::kernel(format!("the kernel stopped: {error}")))
    }

    fn read_line(&mut self) -> Result<String> {
        self.lines
            .recv_timeout(TIMEOUT)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => Error::kernel("the kernel did not answer"),
                RecvTimeoutError::Disconnected => Error::kernel("the kernel stopped"),
            })
    }

    fn expect_echo(&mut self, sent: &str) -> Result<()> {
        if self.read_line()? + "\n" == sent {
            Ok(())
        } else {
            error::kernel("the kernel understood the request differently")
        }
    }

    fn read_name_line(&mut self, kind: &str) -> Result<Vec<String>> {
        let answer = self.read_line()?;
        let mut words = answer.split(' ');
        if words.next() != Some(kind) {
            return error::kernel(INVALID);
        }
        let names: Option<Vec<String>> = words
            .map(|name| self.names.contains(name).then(|| name.to_string()))
            .collect();
        names.ok_or_else(|| Error::kernel(INVALID))
    }

    pub fn decide(&mut self, change: &Change) -> Result<Decision> {
        let kind = match change {
            Change::Add(_) => "add",
            Change::Remove(_) => "remove",
        };
        let sent = self.name_line(kind, change.edges().iter().flatten())?;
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

    pub fn state(&mut self) -> Result<(Vec<Edge>, Vec<String>)> {
        self.send("state\n")?;
        let granted = self.read_name_line("grants")?;
        let exposed = self.read_name_line("exposed")?;
        let grants: Option<Vec<Edge>> = granted.chunks(2).map(edge).collect();
        Ok((grants.ok_or_else(|| Error::kernel(INVALID))?, exposed))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::Session;
    use crate::graph::Change;
    use crate::kernel::Decision;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// Decides two changes with a kernel that says what it is told to.
    fn decide(answers: &str) -> Result<Decision, String> {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("kernel");
        let opening = "piecemeal/1\\nsources s\\nsinks t u\\n";
        let script = format!("#!/bin/sh\nprintf '{opening}{answers}'\nexec cat > /dev/null\n");
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let names =
            |names: &[&str]| -> Vec<String> { names.iter().map(ToString::to_string).collect() };
        let edge = |from: &str, to: &str| [from.to_string(), to.to_string()];
        let mut session = Session::start(&path, &names(&["s"]), &names(&["t", "u"]))
            .map_err(|error| error.to_string())?;
        let added = Change::Add(vec![edge("s", "a"), edge("a", "t"), edge("t", "u")]);
        session.decide(&added).map_err(|error| error.to_string())
    }

    #[test]
    fn rejects_malformed_answers() {
        let sent = "add s a a t t u\\n";
        let rejected = Decision::Reject(["s", "a", "t"].map(String::from).to_vec());
        assert_eq!(decide(&format!("{sent}reject s a t\\n")), Ok(rejected));
        for answer in [
            "allow",
            "approve stranger",
            "approve  a",
            "reject",
            "reject s",
            "reject a t",
            "reject s a",
            "reject s stranger t",
            "reject s a a t",
            "reject s a t u",
        ] {
            let error = decide(&format!("{sent}{answer}\\n")).unwrap_err();
            assert!(error.contains("invalid kernel"), "{answer}: {error}");
        }
        let error = decide(&format!("{sent}approve")).unwrap_err();
        assert!(error.contains("the kernel stopped"), "{error}");
        let error = decide("add s a a t\\napprove\\n").unwrap_err();
        assert!(
            error.contains("understood the request differently"),
            "{error}"
        );
    }

    #[test]
    fn never_sends_injected_names() {
        let long = "a".repeat(161);
        for name in ["", "a b", "a\nadd a b", "a\tb", "caf\u{e9}", &long] {
            let start = |sources: &str, sinks: &str| {
                let path = std::path::Path::new("/bin/cat");
                Session::start(path, &[sources.to_string()], &[sinks.to_string()])
            };
            assert!(start(name, "t").is_err(), "{name:?}");
            assert!(start("s", name).is_err(), "{name:?}");
            let mut session = start("s", "t").unwrap();
            let change = Change::Add(vec![["s".to_string(), name.to_string()]]);
            let error = session.decide(&change).unwrap_err().to_string();
            assert!(error.contains("node name"), "{name:?}: {error}");
        }
    }
}
