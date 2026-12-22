use super::in_file;
use piecemeal::error::{self, Error, Result};
use std::env;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const LEDGER: &str = "ledger.sqlite";

pub(super) struct StateDirectory(PathBuf);

pub(super) struct Lock {
    _file: File,
}

/// Where the user service keeps its files: XDG_STATE_HOME or XDG_CONFIG_HOME, then a place in HOME.
fn service_home(variable: &str, in_home: &str) -> Result<PathBuf> {
    let set = env::var_os(variable).map(PathBuf::from);
    let home = || env::var_os("HOME").map(|home| Path::new(&home).join(in_home));
    let home = set.filter(|path| path.is_absolute()).or_else(home);
    let home = home.ok_or_else(|| Error::invalid(format!("neither {variable} nor HOME is set")))?;
    Ok(home.join("piecemeal"))
}

pub(super) fn catalog_or_default(given: Option<PathBuf>) -> Result<PathBuf> {
    given.map_or_else(
        || Ok(service_home("XDG_CONFIG_HOME", ".config")?.join("piecemeal.yaml")),
        Ok,
    )
}

impl StateDirectory {
    pub(super) fn or_default(given: Option<PathBuf>) -> Result<PathBuf> {
        given.map_or_else(|| service_home("XDG_STATE_HOME", ".local/state"), Ok)
    }

    pub(super) fn ledger_in(directory: &Path) -> PathBuf {
        directory.join(LEDGER)
    }

    pub(super) fn socket_in(directory: &Path) -> PathBuf {
        directory.join("interceptor.sock")
    }

    pub(super) fn create(path: &Path) -> Result<Self> {
        let created = DirBuilder::new().recursive(true).mode(0o700).create(path);
        in_file(path, created.map_err(Error::invalid))?;
        Self::open(path)
    }

    pub(super) fn open(path: &Path) -> Result<Self> {
        let directory = in_file(path, path.canonicalize().map_err(Error::invalid))?;
        if in_file(
            path,
            fs::metadata(&directory)
                .map(|found| found.permissions().mode())
                .map_err(Error::invalid),
        )? & 0o077
            != 0
        {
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
        Self::socket_in(&self.0)
    }

    pub(super) fn rebased_ledger(&self) -> PathBuf {
        self.0.join("ledger.sqlite.rebased")
    }

    pub(super) fn released_for(&self, sink: &str) -> PathBuf {
        self.0.join("released").join(sink)
    }

    pub(super) fn lock_for_serving(&self) -> Result<Lock> {
        let path = self.0.join("lock");
        let mut options = File::options();
        let file = in_file(
            &path,
            options
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .map_err(Error::ledger),
        )?;
        match file.try_lock() {
            Ok(()) => Ok(Lock { _file: file }),
            Err(TryLockError::WouldBlock) => {
                let busy = "an interceptor is serving this state. Stop it first";
                in_file(&self.0, error::ledger(busy))
            }
            Err(TryLockError::Error(error)) => in_file(&path, error::ledger(error)),
        }
    }
}

pub(super) fn user() -> Result<(String, u32)> {
    let process = fs::metadata("/proc/self").map_err(Error::invalid)?;
    let name = std::env::var("USER").unwrap_or_else(|_| "unnamed".into());
    Ok((format!("{name} (uid {})", process.uid()), process.uid()))
}

pub(super) fn owner(state: &Path) -> Result<String> {
    let owner = in_file(state, fs::metadata(state).map_err(Error::invalid))?.uid();
    let (name, uid) = user()?;
    if uid == owner {
        Ok(name)
    } else {
        in_file(
            state,
            error::invalid("only the owner of the state may release"),
        )
    }
}
