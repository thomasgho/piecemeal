use super::adapter::{Adapter, Snapshot};
use crate::error::{self, Error, Result};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// Marks an import that only this ledger's interceptor can answer. It proves which gateway was
/// asked, since the wrong one would list no sandboxes at all.
const PROBE_PREFIX: &str = "piecemeal:";

pub fn probed_revision(operation: &Value) -> Option<usize> {
    let [item] = operation.get("profiles")?.as_array()?.as_slice() else {
        return None;
    };
    let id = item.pointer("/profile/id")?.as_str()?;
    id.strip_prefix(PROBE_PREFIX)?.parse().ok()
}

pub fn probe_reply(revision: usize, head: &str) -> String {
    format!("PM003: revision {revision} has the head {head}")
}

pub struct OpenshellCommand<'a> {
    pub path: &'a Path,
    pub gateway: &'a str,
}

impl OpenshellCommand<'_> {
    fn run(&self, args: &[&str]) -> Result<Output> {
        let mut command = Command::new(self.path);
        command.args(["--gateway", self.gateway]).args(args);
        command
            .stdin(Stdio::null())
            .output()
            .map_err(|error| Error::invalid(format!("{}: {error}", self.path.display())))
    }

    fn check_interceptor(&self, revision: usize, head: &str) -> Result<()> {
        let profile = format!("id: \"{PROBE_PREFIX}{revision}\"\ndisplay_name: Piecemeal\n");
        let failed = |error: io::Error| Error::invalid(format!("cannot write a probe: {error}"));
        let mut builder = tempfile::Builder::new();
        let mut file = builder.suffix(".yaml").tempfile().map_err(failed)?;
        file.write_all(profile.as_bytes()).map_err(failed)?;
        let path = file.path().to_string_lossy();
        let output = self.run(&["provider", "profile", "import", "-f", &path])?;
        // The CLI wraps and indents its error output.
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

    fn list_checked(&self, ledger: &Snapshot) -> Result<Existing> {
        self.check_interceptor(ledger.revision, &ledger.head)?;
        let existing = self.list()?;
        self.check_interceptor(ledger.revision, &ledger.head)?;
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

pub fn prune(
    adapter: &Adapter,
    openshell: &OpenshellCommand,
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
    if ledger
        .uncertain_names
        .keys()
        .any(|name| is_missing(&existing, name))
    {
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
        let import = |ids: &[&str]| json!({"profiles": ids.iter().map(|id| json!({"profile": {"id": id}})).collect::<Vec<_>>()});
        assert_eq!(probed_revision(&import(&["piecemeal:12"])), Some(12));
        for ids in [&["git"][..], &["piecemeal:"], &["piecemeal:x"], &[]] {
            assert_eq!(probed_revision(&import(ids)), None, "{ids:?}");
        }
        assert_eq!(probed_revision(&import(&["piecemeal:12", "git"])), None);
        assert_eq!(probed_revision(&json!({})), None);
    }
}
