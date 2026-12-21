//! Commands that read a recorded history.

use super::{in_file, print, read_verified, report};
use piecemeal::Kernel;
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::{self, History, LedgerFile, Replay};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;

pub(super) fn status(ledger: &LedgerFile, json: bool) -> Result<ExitCode> {
    let (history, outcome) = read_verified(ledger)?;
    print(match json {
        true => report::status_json(&history, &outcome),
        false => report::status_text(&ledger.path, &history, &outcome),
    })
}

pub(super) fn explain(revision: usize, ledger: &LedgerFile, json: bool) -> Result<ExitCode> {
    let (history, _) = read_verified(ledger)?;
    let index = revision.checked_sub(1);
    let Some(entry) = index.and_then(|index| history.entries.get(index)) else {
        let last = history.entries.len();
        let missing = error::invalid(format!("no revision {revision}, the last is {last}"));
        return in_file(&ledger.path, missing);
    };
    print(match json {
        true => report::entry_json(revision, entry, &history),
        false => report::entry_text(revision, entry, &ledger.path, &history),
    })
}

pub(super) fn save(ledger: &LedgerFile, out: &Path) -> Result<ExitCode> {
    let (history, _) = read_verified(ledger)?;
    let mut options = OpenOptions::new();
    let created = options.write(true).create_new(true).mode(0o600).open(out);
    let file = in_file(out, created.map_err(Error::invalid))?;
    let written = write(&history, file);
    if written.is_err() {
        let _ = std::fs::remove_file(out);
    }
    in_file(out, written)?;
    let count = history.entries.len();
    print(format!(
        "Saved {count} decisions to {}\nHead  {}",
        out.display(),
        history.head
    ))
    .map_err(|error| Error::invalid(format!("the history was saved, but {error}")))
}

fn write(history: &History, file: File) -> Result<()> {
    let mut writer = BufWriter::new(file);
    serde_json::to_writer(&mut writer, history).map_err(Error::invalid)?;
    writer.flush().map_err(Error::invalid)?;
    let size = writer.get_ref().metadata().map_err(Error::invalid)?.len();
    match size > ledger::MAX_BUNDLE {
        true => error::invalid("the history is too long to be verified from a file"),
        false => Ok(()),
    }
}

pub(super) fn verify(path: &Path, expected_head: &str) -> Result<ExitCode> {
    let file = in_file(path, File::open(path).map_err(Error::invalid))?;
    let history = in_file(path, History::read(file))?;
    let mismatch = if history.head != expected_head {
        Some(format!("the file has head {}", history.head))
    } else {
        match in_file(path, history.replay(&Kernel::bundled()?))? {
            Replay::Consistent(_) => None,
            Replay::Invalid(reason) => Some(reason),
        }
    };
    if let Some(reason) = mismatch {
        eprintln!("piecemeal: {}: {reason}", path.display());
        return Ok(ExitCode::FAILURE);
    }
    let count = history.entries.len();
    print(format!(
        "Verified {count} decisions against head {expected_head}"
    ))
}
