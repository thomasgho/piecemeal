use super::args::Served;
use super::state::{Lock, StateDirectory, user};
use super::{InFile, print, read_catalog, read_verified};
use piecemeal::Kernel;
use piecemeal::error::{Error, Result};
use piecemeal::ledger::{self, History};
use piecemeal::openshell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub(super) fn rebase(served: &Served, expected_head: Option<String>) -> Result<ExitCode> {
    let state = StateDirectory::open(&served.state)?;
    let ledger = state.ledger();
    let _lock: Lock = state.lock_for_serving()?;
    let before = read_verified(&ledger, expected_head)?;
    let out = state.rebased_ledger();
    let _ = fs::remove_file(&out);
    let (by, _) = user()?;
    let catalog = read_catalog(&served.catalog)?;
    let count = openshell::rebase(Kernel::bundled()?, &before, catalog, &by, &out).in_file(&out)?;
    let backup =
        replace(&ledger, &before.history, &out).inspect_err(|_| _ = fs::remove_file(&out))?;
    print(format!(
        "Decided {count} entries again under {} · {}\n\
         {} that were rejected never took effect and are left out.\n\
         The ledger before is kept as {}",
        served.catalog.display(),
        ledger.display(),
        before.history.entries.len() - count,
        backup.display()
    ))
}

fn replace(ledger: &Path, history: &History, new: &Path) -> Result<PathBuf> {
    let name = format!("sqlite.{:.12}", history.head);
    let backup = ledger.with_extension(name);
    let swap = || {
        if let Err(error) = fs::hard_link(ledger, &backup) {
            let is_file = fs::symlink_metadata(&backup).is_ok_and(|found| found.is_file());
            if !is_file || read_verified(&backup, Some(history.head.clone())).is_err() {
                return Err(Error::ledger(error).context(backup.display()));
            }
        }
        fs::rename(new, ledger).map_err(Error::ledger)
    };
    ledger::with_lock_at_head(ledger, &history.head, swap).in_file(ledger)?;
    Ok(backup)
}
