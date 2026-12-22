use super::state::StateDirectory;
use super::{InFile, print, read_verified, report};
use piecemeal::error::{self, Result};
use std::path::Path;
use std::process::ExitCode;

pub(super) fn status(state: &Path, json: bool) -> Result<ExitCode> {
    let ledger = StateDirectory::ledger_in(state);
    let verified = read_verified(&ledger, None)?;
    print(if json {
        report::status_json(&verified)
    } else {
        report::status_text(&ledger, &verified)
    })
}

pub(super) fn explain(revision: usize, state: &Path, json: bool) -> Result<ExitCode> {
    let ledger = StateDirectory::ledger_in(state);
    let history = read_verified(&ledger, None)?.history;
    let Some(entry) = history.entry(revision) else {
        let last = history.entries.len();
        return error::invalid(format!("no revision {revision}, the last is {last}"))
            .in_file(&ledger);
    };
    let explanation = report::Explanation {
        revision,
        entry,
        history: &history,
    };
    print(if json {
        explanation.json()
    } else {
        explanation.text(&ledger)
    })
}
