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

use super::adapter::Adapter;
use crate::error::{self, Error, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// A profile id with a colon is not valid, so no real import starts with this.
const PROBE_PREFIX: &str = "piecemeal:";

/// The revision a probe asks the head of, if the operation is a probe.
pub fn probed_revision(operation: &Value) -> Option<usize> {
    let [item] = operation["profiles"].as_array()?.as_slice() else {
        return None;
    };
    let id = item["profile"]["id"].as_str()?;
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
    fn check_interceptor(&self, revision: usize, head: &str, scratch: &Path) -> Result<()> {
        let profile = format!("id: \"{PROBE_PREFIX}{revision}\"\ndisplay_name: Piecemeal\n");
        let file = scratch.join(format!(".probe-{}.yaml", std::process::id()));
        fs::write(&file, profile)
            .map_err(|error| Error::invalid(format!("{}: {error}", file.display())))?;
        let path = file.to_string_lossy();
        let output = self.run(&["provider", "profile", "import", "-f", &path]);
        let _ = fs::remove_file(&file);
        let output = output?;
        // The command breaks long lines and draws a border before each, so only letters and
        // digits are compared. All heads are equally long, so none begins with another.
        let plain =
            |text: &str| -> String { text.chars().filter(char::is_ascii_alphanumeric).collect() };
        let message = plain(&String::from_utf8_lossy(&output.stderr));
        if !output.status.success() && message.contains(&plain(&probe_reply(revision, head))) {
            return Ok(());
        }
        error::invalid(format!(
            "the gateway {} does not ask the interceptor of this ledger, so nothing was \
             changed. Check that it is the right gateway and that piecemeal serve is running",
            self.gateway
        ))
    }

    /// The ids of all sandboxes in all workspaces. The gateway lists those for a platform
    /// administrator only.
    fn sandbox_ids(&self) -> Result<BTreeSet<String>> {
        let mut ids = BTreeSet::new();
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
            let page: Value = serde_json::from_slice(&output.stdout).map_err(|_| unknown())?;
            for sandbox in page["sandboxes"].as_array().ok_or_else(unknown)? {
                let id = sandbox["id"].as_str().filter(|id| is_id(id));
                ids.insert(id.ok_or_else(unknown)?.to_string());
            }
            token = page["next_page_token"].as_str().ok_or_else(unknown)?.into();
            if token.is_empty() {
                return Ok(ids);
            }
            if !seen_tokens.insert(token.clone()) {
                return error::invalid("the gateway repeats a page of its list of sandboxes");
            }
        }
    }
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

#[derive(Debug, PartialEq, Eq)]
pub struct PruneReport {
    /// How many sandboxes the ledger held.
    pub known: usize,
    /// Those of them that no longer exist.
    pub deleted: Vec<DeletedSandbox>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DeletedSandbox {
    pub id: String,
    pub name: String,
    /// The revision that ended its grants. None if it had none, if another sandbox may have
    /// its name, or if its deletion was recorded meanwhile.
    pub grants_ended_at: Option<usize>,
}

/// Records the deletion of every sandbox the ledger holds and the gateway does not have.
/// `scratch` is a directory only the caller can write to.
pub fn prune(
    adapter: &Adapter,
    openshell: &OpenshellCommand,
    scratch: &Path,
) -> Result<PruneReport> {
    // Read before the gateway is asked: a sandbox created in between is not looked for. The
    // gateway never uses an id twice, so one that is missing stays missing.
    let snapshot = adapter.snapshot()?;
    let known = snapshot.sandboxes.len();
    let mut deleted = Vec::new();
    if known > 0 {
        let check = || openshell.check_interceptor(snapshot.revision, &snapshot.head, scratch);
        check()?;
        let existing = openshell.sandbox_ids()?;
        // Once more, since the name may have been registered for another gateway meanwhile.
        check()?;
        for (id, name) in snapshot.sandboxes {
            if !existing.contains(&id) {
                let grants_ended_at = adapter.sandbox_deleted(&id)?;
                deleted.push(DeletedSandbox {
                    id,
                    name,
                    grants_ended_at,
                });
            }
        }
    }
    Ok(PruneReport { known, deleted })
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
