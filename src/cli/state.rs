//! The directory with everything that is kept for one served gateway.

use super::in_file;
use piecemeal::error::{self, Error, Result};
use std::fs::{self, DirBuilder, File, TryLockError};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const LEDGER: &str = "ledger.sqlite";

pub(super) struct StateDirectory(PathBuf);

/// A lock that is held until this is dropped or the process ends, however it ends.
pub(super) struct Lock {
    _file: File,
}

impl StateDirectory {
    /// The ledger of a directory that need not exist.
    pub(super) fn ledger_in(directory: &Path) -> PathBuf {
        directory.join(LEDGER)
    }

    /// Creates the directory, if it is not there, and opens it.
    pub(super) fn create(path: &Path) -> Result<Self> {
        let created = DirBuilder::new().recursive(true).mode(0o700).create(path);
        in_file(path, created.map_err(Error::invalid))?;
        Self::open(path)
    }

    /// Opens the directory. It must be closed to other users: they could put back an older
    /// ledger. Links in the path are followed now and not again, so that all that is used of it
    /// is in one place.
    pub(super) fn open(path: &Path) -> Result<Self> {
        let directory = in_file(path, path.canonicalize().map_err(Error::invalid))?;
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
        self.lock(
            "lock",
            "an interceptor is serving this state. Stop it first",
        )
    }

    pub(super) fn lock_for_release(&self) -> Result<Lock> {
        self.lock("release.lock", "another release is being made. Try again")
    }

    fn lock(&self, name: &str, busy: &str) -> Result<Lock> {
        let path = self.0.join(name);
        // Never cut to nothing: whatever the name leads to may be of use.
        let mut options = File::options();
        let opened = options.write(true).create(true).truncate(false).open(&path);
        let file = in_file(&path, opened.map_err(Error::ledger))?;
        match file.try_lock() {
            Ok(()) => Ok(Lock { _file: file }),
            Err(TryLockError::WouldBlock) => in_file(&self.0, error::ledger(busy)),
            Err(TryLockError::Error(error)) => in_file(&path, error::ledger(error)),
        }
    }
}
