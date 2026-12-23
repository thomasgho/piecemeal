use super::adapter::Adapter;
use super::requests::PROBE_PREFIX;
use crate::error::{self, Error, Result};
use parking_lot::Mutex;
use serde::Deserialize;
use std::collections::{BTreeSet, VecDeque};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

/// The ids of the last probes the interceptor was asked about. It proves that a gateway asks
/// this interceptor: a gateway that does not refuses the id, and nothing is imported.
#[derive(Default)]
pub struct Probes(Mutex<VecDeque<String>>);

const PROBES_KEPT: usize = 16;

impl Probes {
    pub fn heard(&self, id: &str) {
        let mut heard = self.0.lock();
        if heard.len() == PROBES_KEPT {
            heard.pop_front();
        }
        heard.push_back(id.to_string());
    }

    /// Others' probes can push one out, which only delays what it was for.
    pub fn was_heard(&self, id: &str) -> bool {
        let mut heard = self.0.lock();
        let found = heard.iter().position(|probe| probe == id);
        found.and_then(|index| heard.remove(index)).is_some()
    }
}

pub struct OpenshellCommand {
    pub path: PathBuf,
    pub gateway: String,
}

impl OpenshellCommand {
    pub fn new(gateway: String) -> Self {
        Self {
            path: "openshell".into(),
            gateway,
        }
    }

    fn run(&self, args: &[&str]) -> Result<Output> {
        let mut command = Command::new(&self.path);
        command.args(["--gateway", &self.gateway]).args(args);
        command
            .stdin(Stdio::null())
            .output()
            .map_err(|error| Error::invalid(format!("{}: {error}", self.path.display())))
    }

    fn check_interceptor(&self, heard: &dyn Fn(&str) -> bool) -> Result<()> {
        let id = format!("{PROBE_PREFIX}{}", uuid::Uuid::new_v4().simple());
        let profile = format!("id: \"{id}\"\ndisplay_name: Piecemeal\n");
        let failed = |error: io::Error| Error::invalid(format!("cannot write a probe: {error}"));
        let mut builder = tempfile::Builder::new();
        let mut file = builder.suffix(".yaml").tempfile().map_err(failed)?;
        file.write_all(profile.as_bytes()).map_err(failed)?;
        let path = file.path().to_string_lossy();
        self.run(&["provider", "profile", "import", "-f", &path])?;
        if heard(&id) {
            return Ok(());
        }
        error::invalid(format!(
            "the gateway {} does not ask the interceptor of this ledger, so its list of \
             sandboxes was not used. Check that it is the right gateway and that piecemeal serve is running",
            self.gateway
        ))
    }

    fn list_checked(&self, heard: &dyn Fn(&str) -> bool) -> Result<Existing> {
        self.check_interceptor(heard)?;
        let existing = self.list()?;
        self.check_interceptor(heard)?;
        Ok(existing)
    }

    fn list(&self) -> Result<Existing> {
        let mut existing = Existing::default();
        let mut seen_tokens = BTreeSet::from([String::new()]);
        let mut token = String::new();
        loop {
            let mut args = vec!["sandbox", "list", "--all-workspaces", "--output", "json"];
            args.extend(["--page-size", "1000"]);
            if !token.is_empty() {
                args.extend(["--page-token", &token]);
            }
            let output = self.run(&args)?;
            if !output.status.success() {
                let message = String::from_utf8_lossy(&output.stderr);
                return error::invalid(format!(
                    "the sandboxes were not listed: {}",
                    message.trim()
                ));
            }
            let unknown = || Error::invalid("the list of sandboxes is not one this version reads");
            let page: Page = serde_json::from_slice(&output.stdout).map_err(|_| unknown())?;
            for sandbox in page.sandboxes {
                let fields = [&sandbox.id, &sandbox.workspace, &sandbox.name];
                if !fields.into_iter().all(|field| is_plain(field)) {
                    return Err(unknown());
                }
                let name = format!("{}/{}", sandbox.workspace, sandbox.name);
                existing.names.insert(name);
                existing.ids.insert(sandbox.id);
            }
            token = page.next_page_token;
            if token.is_empty() {
                return Ok(existing);
            }
            if !seen_tokens.insert(token.clone()) {
                return error::invalid("the gateway repeats a page of its list of sandboxes");
            }
        }
    }
}

#[derive(Deserialize)]
struct Page {
    sandboxes: Vec<ListedSandbox>,
    next_page_token: String,
}

#[derive(Deserialize)]
struct ListedSandbox {
    id: String,
    name: String,
    workspace: String,
}

#[derive(Default)]
struct Existing {
    ids: BTreeSet<String>,
    names: BTreeSet<String>,
}

fn is_plain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

#[derive(Debug, PartialEq, Eq)]
pub struct PruneReport {
    pub known: usize,
    pub deleted: Vec<DeletedSandbox>,
    pub freed_names: Vec<(String, usize)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DeletedSandbox {
    pub id: String,
    pub name: String,
    pub grants_ended_at: Option<usize>,
}

/// `heard` says whether the interceptor was asked about a probe, by its id.
pub fn prune(
    adapter: &Adapter,
    openshell: &OpenshellCommand,
    heard: &dyn Fn(&str) -> bool,
    wait: impl FnOnce(Duration),
) -> Result<PruneReport> {
    let ledger = adapter.snapshot()?;
    let mut report = PruneReport {
        known: ledger.sandboxes.len(),
        deleted: Vec::new(),
        freed_names: Vec::new(),
    };
    if ledger.sandboxes.is_empty() && ledger.uncertain_names.is_empty() {
        return Ok(report);
    }

    let existing = openshell.list_checked(heard)?;
    for (id, name) in &ledger.sandboxes {
        if !existing.ids.contains(id) {
            report.deleted.push(DeletedSandbox {
                id: id.clone(),
                name: name.clone(),
                grants_ended_at: adapter.sandbox_deleted(id)?,
            });
        }
    }

    let is_missing = |existing: &Existing, name: &String| !existing.names.contains(name);
    if ledger
        .uncertain_names
        .keys()
        .any(|name| is_missing(&existing, name))
    {
        wait(adapter.time_to_carry_out());
        let existing = openshell.list_checked(heard).map_err(|error| {
            let recorded = report.deleted.len();
            error.context(format!(
                "the deletion of {recorded} sandboxes was recorded, but no name was freed"
            ))
        })?;
        for (name, then) in &ledger.uncertain_names {
            if is_missing(&existing, name) {
                let freed = adapter.free_name(name, then)?;
                report
                    .freed_names
                    .extend(freed.map(|revision| (name.clone(), revision)));
            }
        }
    }
    Ok(report)
}

const FIRST_SWEEP: Duration = Duration::from_secs(5);
const SETTLED: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(300);

/// Prunes once at the start, and after each deletion the gateway only accepted, until that
/// sandbox is gone from the gateway.
pub fn keep_pruning(
    adapter: &Adapter,
    openshell: &OpenshellCommand,
    probes: &Probes,
    accepted: &Receiver<String>,
) {
    let mut pending = BTreeSet::new();
    let mut swept = false;
    let mut wait = FIRST_SWEEP;
    loop {
        let next = if swept && pending.is_empty() {
            accepted.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            accepted.recv_timeout(wait)
        };
        match next {
            Ok(id) => {
                pending.insert(id);
                wait = SETTLED;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        wait = (wait * 2).min(LONGEST_WAIT);
        let heard = |id: &str| probes.was_heard(id);
        match prune(adapter, openshell, &heard, thread::sleep).and_then(|report| {
            log(&report);
            adapter.snapshot()
        }) {
            Ok(ledger) => {
                swept = true;
                pending.retain(|id| ledger.sandboxes.contains_key(id));
            }
            Err(error) => eprintln!("piecemeal: no sandbox was taken to be gone: {error}"),
        }
    }
}

fn log(report: &PruneReport) {
    for DeletedSandbox {
        id,
        name,
        grants_ended_at,
    } in &report.deleted
    {
        match grants_ended_at {
            Some(revision) => eprintln!(
                "piecemeal: {name} ({id}) is gone · its grants ended at revision {revision}"
            ),
            None => eprintln!(
                "piecemeal: {name} ({id}) is gone · no grants were ended: it had none left, or \
                 another sandbox may have its name"
            ),
        }
    }
    for (name, revision) in &report.freed_names {
        eprintln!(
            "piecemeal: no sandbox is named {name} · the grants under the name ended at revision \
             {revision}"
        );
    }
}
