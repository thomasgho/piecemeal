//! The directory with everything that is kept for one served gateway.

use super::in_file;
use piecemeal::error::{self, Error, Result};
use rusqlite::{Connection, ErrorCode};
use std::fs::{self, DirBuilder};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LEDGER: &str = "ledger.sqlite";

pub(super) struct StateDirectory(PathBuf);

/// A lock that is held until this is dropped or the process ends, however it ends.
pub(super) struct Lock(#[expect(dead_code, reason = "closing it releases the lock")] Connection);

impl StateDirectory {
    /// The ledger of a directory that need not exist.
    pub(super) fn ledger_in(directory: &Path) -> PathBuf {
        directory.join(LEDGER)
    }

    /// Opens the directory, or creates it. It must be closed to other users: they could put
    /// back an older ledger.
    pub(super) fn open(path: &Path) -> Result<Self> {
        let created = DirBuilder::new().recursive(true).mode(0o700).create(path);
        let found = created.and_then(|()| path.canonicalize());
        let directory = in_file(path, found.map_err(Error::invalid))?;
        let mode = fs::metadata(&directory).map(|found| found.permissions().mode());
        if in_file(path, mode.map_err(Error::invalid))? & 0o077 != 0 {
            let open = error::invalid("it is open to other users. Make it 0700");
            return in_file(path, open);
        }
        Ok(Self(directory))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    pub(super) fn ledger(&self) -> PathBuf {
        Self::ledger_in(&self.0)
    }

    pub(super) fn socket(&self) -> PathBuf {
        self.0.join("interceptor.sock")
    }

    /// Where a rebase writes the new ledger before it replaces the old one.
    pub(super) fn rebased_ledger(&self) -> PathBuf {
        self.0.join("ledger.sqlite.rebased")
    }

    pub(super) fn exports(&self) -> PathBuf {
        self.0.join("exports")
    }

    /// Where the files that were released for a sink are put.
    pub(super) fn released_for(&self, sink: &str) -> PathBuf {
        self.0.join("released").join(sink)
    }

    /// Makes this process the only interceptor of the ledger, or the only one to replace it.
    /// Which change of a sandbox may still be on its way is known to one interceptor alone.
    pub(super) fn lock_for_serving(&self) -> Result<Lock> {
        let busy = "an interceptor is serving this state. Stop it first";
        self.lock("lock", Duration::ZERO, busy)
    }

    pub(super) fn lock_for_release(&self) -> Result<Lock> {
        let busy = "another release is being made. Try again";
        self.lock("release.lock", Duration::from_secs(10), busy)
    }

    /// Takes a lock, which is SQLite's on a database that stays empty.
    fn lock(&self, name: &str, wait: Duration, busy: &str) -> Result<Lock> {
        let path = self.0.join(name);
        let locked = Connection::open(&path).and_then(|connection| {
            connection.busy_timeout(wait)?;
            connection.execute_batch("BEGIN EXCLUSIVE")?;
            Ok(connection)
        });
        locked
            .map(Lock)
            .map_err(|error| match error.sqlite_error_code() {
                Some(ErrorCode::DatabaseBusy) => Error::ledger(busy).context(self.0.display()),
                _ => Error::ledger(error).context(path.display()),
            })
    }
}
