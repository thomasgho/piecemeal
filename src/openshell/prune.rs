//! Asks the gateway which sandboxes exist and ends the grants of the others.
//!
//! When a running sandbox is deleted, the gateway reports only that the deletion was
//! accepted. It does not report when the sandbox is gone. Upstream has whoever needs to know
//! list the sandboxes until its id is missing.
//!
//! Asking the wrong gateway would end every grant, as it has none of the sandboxes. A
//! gateway has no identity to compare, so it is probed: it is asked to import a profile with
//! an id that is not valid. Its interceptor sees the request first and refuses it with the
//! head of its own ledger, which no other interceptor knows.

use super::adapter::{Adapter, Snapshot};
use crate::error::{self, Error, Result};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// A profile id with a colon is not valid, so no real import starts with this.
const PROBE_PREFIX: &str = "piecemeal:";

/// The revision a probe asks the head of, if the operation is a probe.
pub fn probed_revision(operation: &Value) -> Option<usize> {
    let [item] = operation.get("profiles")?.as_array()?.as_slice() else {
        return None;
    };
    let id = item.pointer("/profile/id")?.as_str()?;
    id.strip_prefix(PROBE_PREFIX)?.parse().ok()
}

/// The interceptor's reply to a probe. It begins with a code of its own, so that no other
/// message that mentions the head passes for it.
pub fn probe_reply(revision: usize, head: &str) -> String {
    format!("PM003: revision {revision} has the head {head}")
}

/// The `openshell` command and the gateway it is to use, by the name that is registered with
/// `openshell gateway`. The name is always passed, since the active gateway could change
/// between two calls.
pub struct OpenshellCommand<'a> {
    pub path: &'a Path,
    pub gateway: &'a str,
}

impl OpenshellCommand<'_> {
    fn run(&self, args: &[&str]) -> Result<Output> {
        let mut command = Command::new(self.path);
        command.args(["--gateway", self.gateway]).args(args);
        let output = command.stdin(Stdio::null()).output();
        output.map_err(|error| Error::invalid(format!("{}: {error}", self.path.display())))
    }

    /// Fails unless the gateway asks the interceptor of the ledger that has this head at this
    /// revision.
    fn check_interceptor(&self, revision: usize, head: &str) -> Result<()> {
        let profile = format!("id: \"{PROBE_PREFIX}{revision}\"\ndisplay_name: Piecemeal\n");
        let failed = |error: io::Error| Error::invalid(format!("cannot write a probe: {error}"));
        let mut builder = tempfile::Builder::new();
        let mut file = builder.suffix(".yaml").tempfile().map_err(failed)?;
        file.write_all(profile.as_bytes()).map_err(failed)?;
        let path = file.path().to_string_lossy();
        let output = self.run(&["provider", "profile", "import", "-f", &path])?;
        // The command breaks long lines and draws a border before each, so only letters and
        // digits are compared. All heads are equally long, so none begins with another.
        let plain =
            |text: &str| -> String { text.chars().filter(char::is_ascii_alphanumeric).collect() };
        let message = plain(&String::from_utf8_lossy(&output.stderr));
        if !output.status.success() && message.contains(&plain(&probe_reply(revision, head))) {
            return Ok(());
        }
        error::invalid(format!(
            "the gateway {} does not ask the interceptor of this ledger, so its list of \
             sandboxes was not used. Check that it is the right gateway and that piecemeal serve is running",
            self.gateway
        ))
    }

    /// The sandboxes of the gateway that asks the interceptor of this ledger.
    fn list_checked(&self, ledger: &Snapshot) -> Result<Existing> {
        self.check_interceptor(ledger.revision, &ledger.head)?;
        let existing = self.list()?;
        // Once more, since the name may have been registered for another gateway meanwhile.
        self.check_interceptor(ledger.revision, &ledger.head)?;
        Ok(existing)
    }

    /// All sandboxes in all workspaces. The gateway lists those for a platform administrator
    /// only.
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
            // A page that is only partly understood would make sandboxes look deleted.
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

/// What `openshell sandbox list --output json` prints, as far as it is read.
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

/// The sandboxes a gateway has.
#[derive(Default)]
struct Existing {
    ids: BTreeSet<String>,
    /// By `WORKSPACE/NAME`.
    names: BTreeSet<String>,
}

fn is_plain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

#[derive(Debug, PartialEq, Eq)]
pub struct PruneReport {
    /// How many sandboxes the ledger held.
    pub known: usize,
    /// Those of them that no longer exist.
    pub deleted: Vec<DeletedSandbox>,
    /// Names that several creations were allowed for, or one that was never reported, and
    /// that no sandbox has. Each with the revision that ended the grants under it.
    pub freed_names: Vec<(String, usize)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DeletedSandbox {
    pub id: String,
    pub name: String,
    /// The revision that ended its grants. None if it had none, if another sandbox may have
    /// its name, or if its deletion was recorded meanwhile.
    pub grants_ended_at: Option<usize>,
}

/// Ends the grants of every sandbox the ledger holds and the gateway does not have.
///
/// If a creation is retried, or its report is lost, no single deletion ends the grants under
/// that name. They end once the gateway has no sandbox of that name, and has had time to
/// carry out every creation it was allowed. Only then `wait` is called, with that time.
pub fn prune(
    adapter: &Adapter,
    openshell: &OpenshellCommand,
    wait: impl FnOnce(Duration),
) -> Result<PruneReport> {
    // Read before the gateway is asked: a sandbox created in between is not looked for. The
    // gateway never uses an id twice, so one that is missing stays missing.
    let ledger = adapter.snapshot()?;
    let mut report = PruneReport {
        known: ledger.sandboxes.len(),
        deleted: Vec::new(),
        freed_names: Vec::new(),
    };
    if ledger.sandboxes.is_empty() && ledger.uncertain_names.is_empty() {
        return Ok(report);
    }
    let existing = openshell.list_checked(&ledger)?;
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
    let mut names = ledger.uncertain_names.keys();
    if names.any(|name| is_missing(&existing, name)) {
        wait(adapter.time_to_carry_out());
        let existing = openshell.list_checked(&ledger).map_err(|error| {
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

#[cfg(test)]
mod tests {
    use super::probed_revision;
    use serde_json::json;

    #[test]
    fn only_an_import_of_nothing_but_a_probe_is_one() {
        let import = |ids: &[&str]| {
            let item = |id: &&str| json!({"profile": {"id": id}});
            json!({"profiles": ids.iter().map(item).collect::<Vec<_>>()})
        };
        assert_eq!(probed_revision(&import(&["piecemeal:12"])), Some(12));
        for ids in [&["git"][..], &["piecemeal:"], &["piecemeal:x"], &[]] {
            assert_eq!(probed_revision(&import(ids)), None, "{ids:?}");
        }
        assert_eq!(probed_revision(&import(&["piecemeal:12", "git"])), None);
        assert_eq!(probed_revision(&json!({})), None);
    }
}
