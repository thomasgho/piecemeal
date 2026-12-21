use super::export::user;
use super::state::{Lock, StateDirectory};
use super::{in_file, print, read_catalog, read_verified};
use piecemeal::Kernel;
use piecemeal::error::{Error, Result};
use piecemeal::ledger::{self, History, LedgerFile};
use piecemeal::openshell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Writes a new ledger beside one that is not served.
pub(super) fn to_file(ledger: &LedgerFile, catalog: &Path, out: &Path) -> Result<ExitCode> {
    let (history, _) = read_verified(ledger)?;
    let count = decide_again(&history, catalog, out)?;
    report(&history, count, catalog, out)
}

/// Replaces the ledger of a gateway, which must not be served meanwhile.
pub(super) fn in_state(
    state: &Path,
    catalog: &Path,
    expected_head: Option<String>,
) -> Result<ExitCode> {
    let state = StateDirectory::open(state)?;
    let ledger = LedgerFile {
        path: state.ledger(),
        expected_head,
    };
    let _lock: Lock = state.lock_for_serving()?;
    let (history, _) = read_verified(&ledger)?;
    let out = state.rebased_ledger();
    // It may be there from a rebase that was killed.
    let _ = fs::remove_file(&out);
    let count = decide_again(&history, catalog, &out)?;
    let backup = replace(&ledger, &history, &out).inspect_err(|_| _ = fs::remove_file(&out))?;
    println!("The ledger before is kept as {}", backup.display());
    report(&history, count, catalog, &ledger.path)
}

fn decide_again(history: &History, catalog: &Path, out: &Path) -> Result<usize> {
    let (by, _) = user()?;
    let catalog = read_catalog(catalog)?;
    in_file(
        out,
        openshell::rebase(Kernel::bundled()?, history, catalog, &by, out),
    )
}

/// Puts the new ledger in the place of the old one, which is kept under the start of its
/// head. There is a ledger at the path at every moment.
fn replace(ledger: &LedgerFile, history: &History, new: &Path) -> Result<PathBuf> {
    let name = format!("sqlite.{:.12}", history.head);
    let backup = ledger.path.with_extension(name);
    let swap = || {
        if let Err(error) = fs::hard_link(&ledger.path, &backup) {
            // Fine if it is a copy of this very history, from an earlier rebase.
            let same = LedgerFile {
                path: backup.clone(),
                expected_head: Some(history.head.clone()),
            };
            // A link would lead to the new ledger from here on.
            let is_file = fs::symlink_metadata(&backup).is_ok_and(|found| found.is_file());
            if !is_file || ledger::read_unverified(&same).is_err() {
                return Err(Error::ledger(error).context(backup.display()));
            }
        }
        fs::rename(new, &ledger.path).map_err(Error::ledger)
    };
    // A release may be recorded while this runs, which the new ledger would then lack.
    let swapped = ledger::with_lock_at_head(&ledger.path, &history.head, swap);
    in_file(&ledger.path, swapped)?;
    Ok(backup)
}

fn report(history: &History, count: usize, catalog: &Path, ledger: &Path) -> Result<ExitCode> {
    print(format!(
        "Decided {count} entries again under {} · {}\n\
         {} that were rejected never took effect and are left out.",
        catalog.display(),
        ledger.display(),
        history.entries.len() - count
    ))
}
