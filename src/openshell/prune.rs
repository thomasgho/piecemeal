//! Asking the gateway which sandboxes it still has. It reports the deletion of a running
//! sandbox as accepted and says nothing once the sandbox is gone. Upstream has whoever needs
//! to know look for the sandbox's id until it is there no longer.
//!
//! A gateway that is not the one the ledger is of has none of its sandboxes, and believing
//! it would end every grant. A gateway has no name of its own to tell it by. So it is first
//! asked for something every gateway refuses, an import of a profile whose id is not one,
//! and only the interceptor of this ledger can refuse it with a head the ledger had.

use super::adapter::Adapter;
use crate::error::{self, Error, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// What the id of a probe starts with. No profile's does: a colon is not in one.
const PROBE: &str = "piecemeal:";

/// The revision a probe asks the head of, if the operation is one.
pub fn probed(operation: &Value) -> Option<usize> {
    let [item] = operation["profiles"].as_array()?.as_slice() else {
        return None;
    };
    let id = item["profile"]["id"].as_str()?;
    id.strip_prefix(PROBE)?.parse().ok()
}

/// A sandbox the gateway no longer has.
#[derive(Debug, PartialEq, Eq)]
pub struct Gone {
    pub id: String,
    pub sandbox: String,
    /// The revision that ended its grants. None if its name may stand for another sandbox,
    /// if it had none, or if they were ended meanwhile.
    pub ended: Option<usize>,
}

/// The gateway's own command, held to one gateway. It knows where that is and who asks.
pub struct Openshell<'a> {
    pub command: &'a Path,
    /// The name the gateway is registered under. Which one is active could change between
    /// two calls.
    pub gateway: &'a str,
}

impl Openshell<'_> {
    fn run(&self, args: &[&str]) -> Result<Output> {
        let mut command = Command::new(self.command);
        command.args(["--gateway", self.gateway]).args(args);
        let ran = command.stdin(Stdio::null()).output();
        ran.map_err(|error| Error::invalid(format!("{}: {error}", self.command.display())))
    }

    /// Fails unless the gateway asks the interceptor of the ledger that had this head at this
    /// revision.
    fn answers_for(&self, revision: usize, head: &str, scratch: &Path) -> Result<()> {
        let profile = format!("id: \"{PROBE}{revision}\"\ndisplay_name: Piecemeal\n");
        let file = scratch.join(format!(".probe-{}.yaml", std::process::id()));
        fs::write(&file, profile)
            .map_err(|error| Error::invalid(format!("{}: {error}", file.display())))?;
        let ran = self.run(&[
            "provider",
            "profile",
            "import",
            "-f",
            &file.to_string_lossy(),
        ]);
        let _ = fs::remove_file(&file);
        let ran = ran?;
        // The command breaks long lines and draws a border before each. A head has one length,
        // so no longer one can begin with it.
        let plain =
            |text: &str| -> String { text.chars().filter(char::is_ascii_alphanumeric).collect() };
        let said = plain(&String::from_utf8_lossy(&ran.stderr));
        if !ran.status.success() && said.contains(&plain(&answer(revision, head))) {
            return Ok(());
        }
        error::invalid(format!(
            "the gateway {} did not answer as one that asks the interceptor of this ledger, so \
             what it has says nothing. Nothing was changed. Check that it is the right gateway \
             and that piecemeal serve is running",
            self.gateway
        ))
    }

    /// The ids of every sandbox the gateway has, in all workspaces. The gateway lists those
    /// for a platform administrator only, and refuses anyone else.
    fn sandboxes(&self) -> Result<BTreeSet<String>> {
        let mut ids = BTreeSet::new();
        let mut pages = BTreeSet::from([String::new()]);
        let mut page = String::new();
        loop {
            let mut args = vec!["sandbox", "list", "--all-workspaces", "--output", "json"];
            args.extend(["--page-size", "1000"]);
            if !page.is_empty() {
                args.extend(["--page-token", &page]);
            }
            let ran = self.run(&args)?;
            if !ran.status.success() {
                let said = String::from_utf8_lossy(&ran.stderr);
                return error::invalid(format!("the sandboxes were not listed: {}", said.trim()));
            }
            // A list that is not understood whole would make sandboxes look gone.
            let unread = || Error::invalid("the list of sandboxes is not one this version reads");
            let listed: Value = serde_json::from_slice(&ran.stdout).map_err(|_| unread())?;
            for sandbox in listed["sandboxes"].as_array().ok_or_else(unread)? {
                let id = sandbox["id"].as_str().filter(|id| is_id(id));
                ids.insert(id.ok_or_else(unread)?.to_string());
            }
            let next = listed["next_page_token"].as_str().ok_or_else(unread)?;
            if next.is_empty() {
                return Ok(ids);
            }
            if !pages.insert(next.to_string()) {
                return error::invalid("the gateway lists its sandboxes in a circle");
            }
            page = next.to_string();
        }
    }
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

/// What the interceptor of a ledger says to a probe. The code is part of it, so that no
/// other message about the ledger passes for the answer.
pub fn answer(revision: usize, head: &str) -> String {
    format!("PM003: revision {revision} has the head {head}")
}

/// Ends the grants of the sandboxes the gateway no longer has. How many the ledger held, and
/// those that are gone. `scratch` is a directory only the caller can write to.
pub fn prune(
    adapter: &Adapter,
    openshell: &Openshell,
    scratch: &Path,
) -> Result<(usize, Vec<Gone>)> {
    // Only what was reported before the list is looked for in it. An id is given once, so
    // one that is not there now will not be there again.
    let standing = adapter.standing()?;
    let held = standing.sandboxes.len();
    if held == 0 {
        return Ok((0, Vec::new()));
    }
    let ours = || openshell.answers_for(standing.revision, &standing.head, scratch);
    ours()?;
    let there = openshell.sandboxes()?;
    // The name may have been given to another gateway meanwhile.
    ours()?;
    let mut gone = Vec::new();
    for (id, sandbox) in standing.sandboxes {
        if !there.contains(&id) {
            let ended = adapter.gone(&id)?;
            gone.push(Gone { id, sandbox, ended });
        }
    }
    Ok((held, gone))
}

#[cfg(test)]
mod tests {
    use super::probed;
    use serde_json::json;

    #[test]
    fn only_an_import_of_nothing_but_a_probe_is_one() {
        let import = |ids: &[&str]| {
            let item = |id: &&str| json!({"profile": {"id": id}});
            json!({"profiles": ids.iter().map(item).collect::<Vec<_>>()})
        };
        assert_eq!(probed(&import(&["piecemeal:12"])), Some(12));
        for ids in [&["git"][..], &["piecemeal:"], &["piecemeal:x"], &[]] {
            assert_eq!(probed(&import(ids)), None, "{ids:?}");
        }
        assert_eq!(probed(&import(&["piecemeal:12", "git"])), None);
        assert_eq!(probed(&json!({})), None);
    }
}
