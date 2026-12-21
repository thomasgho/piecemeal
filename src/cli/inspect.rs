use super::{in_file, print, read_verified, report};
use piecemeal::Kernel;
use piecemeal::error::{self, Result};
use piecemeal::ledger::{self, LedgerFile};
use piecemeal::openshell;
use std::process::ExitCode;

pub(super) fn status(ledger: &LedgerFile, json: bool) -> Result<ExitCode> {
    let verified = read_verified(ledger)?;
    print(if json {
        report::status_json(&verified)
    } else {
        report::status_text(&ledger.path, &verified)
    })
}

pub(super) fn explain(revision: usize, ledger: &LedgerFile, json: bool) -> Result<ExitCode> {
    let kernel = Kernel::bundled()?;
    let history = in_file(&ledger.path, ledger::read_verified(&kernel, ledger))?.history;
    let Some(entry) = history.entry(revision) else {
        let last = history.entries.len();
        let missing = error::invalid(format!("no revision {revision}, the last is {last}"));
        return in_file(&ledger.path, missing);
    };
    let remedies = openshell::remedies(&kernel, &ledger.path, &history, revision);
    let remedies = in_file(&ledger.path, remedies)?;
    print(if json {
        report::entry_json(revision, entry, &history, remedies.as_ref())
    } else {
        report::entry_text(revision, entry, &ledger.path, &history, remedies.as_ref())
    })
}
