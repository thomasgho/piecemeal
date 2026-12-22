use super::{in_file, print, read_verified, report};
use piecemeal::error::{self, Result};
use piecemeal::ledger::{self, Entry, LedgerFile};
use piecemeal::openshell::{self, Basis, Remedies, bare_name};
use piecemeal::{Decision, Kernel, openclaw};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::ExitCode;

pub(super) fn status(ledger: &LedgerFile, json: bool) -> Result<ExitCode> {
    let verified = read_verified(ledger)?;
    print(if json {
        report::status_json(&verified)
    } else {
        report::status_text(&ledger.path, &verified)
    })
}

pub(super) fn explain(
    revision: usize,
    ledger: &LedgerFile,
    json: bool,
    openclaw: bool,
) -> Result<ExitCode> {
    let kernel = Kernel::bundled()?;
    let history = in_file(&ledger.path, ledger::read_verified(&kernel, ledger))?.history;
    let Some(entry) = history.entry(revision) else {
        let last = history.entries.len();
        let missing = error::invalid(format!("no revision {revision}, the last is {last}"));
        return in_file(&ledger.path, missing);
    };
    let remedies = openshell::remedies(&kernel, &ledger.path, &history, revision);
    let remedies = in_file(&ledger.path, remedies)?;
    let sessions = openclaw.then(|| openclaw_sessions(entry, remedies.as_ref()));
    let sessions = sessions.transpose()?;
    let (remedies, sessions) = (remedies.as_ref(), sessions.as_ref());
    print(if json {
        report::entry_json(revision, entry, &history, remedies, sessions)
    } else {
        report::entry_text(revision, entry, &ledger.path, &history, remedies, sessions)
    })
}

fn openclaw_sessions(
    entry: &Entry,
    remedies: Option<&Remedies>,
) -> Result<BTreeMap<String, String>> {
    let route = match &entry.decision {
        Decision::Reject(route) => route.as_slice(),
        Decision::Approve(_) => &[],
    };
    let deleted = remedies.iter().flat_map(|remedies| &remedies.once_deleted);
    let subject = entry
        .basis
        .as_ref()
        .and_then(Basis::read)
        .map(|basis| basis.node);
    let named: BTreeSet<&str> = (entry.change.names().chain(route).chain(deleted))
        .map(String::as_str)
        .chain(subject.as_deref())
        .collect();
    eprintln!("Asking openclaw for its sandboxes. This takes some seconds.");
    let sessions = openclaw::sessions(Path::new("openclaw"))?;
    let session = |node: &str| Some((node.to_string(), sessions.get(bare_name(node))?.clone()));
    Ok(named.into_iter().filter_map(session).collect())
}
