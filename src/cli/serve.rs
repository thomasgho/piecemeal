use super::{LEDGER, NAMES, REBASED, SOCKET, named, print};
use piecemeal::Kernel;
use piecemeal::admission::Gate;
use piecemeal::catalog::Catalog;
use piecemeal::error::{Error, Result};
use piecemeal::openshell::interceptor::{self, Interceptor};
use piecemeal::openshell::{Adapter, Mode};
use std::fs::{DirBuilder, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The directory that holds the ledger and the socket, open to its owner only. One that
/// is there already and open to others is refused: they could put back an older ledger.
fn private_directory(state: &Path) -> Result<PathBuf> {
    let made = DirBuilder::new().recursive(true).mode(0o700).create(state);
    let found = made.and_then(|()| state.canonicalize());
    let directory = named(state, found.map_err(Error::invalid))?;
    let mode = std::fs::metadata(&directory).map(|found| found.permissions().mode());
    match named(state, mode.map_err(Error::invalid))? & 0o077 {
        0 => Ok(directory),
        _ => named(
            state,
            piecemeal::error::invalid("it is open to other users. Make it 0700"),
        ),
    }
}

/// A trace holds every policy the gateway was asked to apply.
fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    let opened = options.append(true).create(true).mode(0o600).open(path);
    named(path, opened.map_err(Error::invalid))
}

pub(super) fn serve(
    config: &Path,
    state: &Path,
    mode: Mode,
    trace: Option<&Path>,
) -> Result<ExitCode> {
    let opened = File::open(config).map_err(Error::invalid);
    let catalog = named(config, opened.and_then(Catalog::read))?;
    // A kernel that cannot decide is found now, not by the gateway's first operation.
    let kernel = Kernel::bundled()?;
    kernel.probe()?;
    let state = private_directory(state)?;
    let ledger = state.join(LEDGER);
    let socket = state.join(SOCKET);
    let gate = Gate::new(kernel, catalog, ledger.clone());
    // The recorded history is decided again now, so that a ledger that no longer replays
    // stops the interceptor before a gateway relies on it.
    if state.join(REBASED).exists() {
        return named(
            &state,
            piecemeal::error::invalid(
                "the ledger was being decided again under another catalog and that did not \
             finish. Run rebase --state again",
            ),
        );
    }
    let sandboxes = state.join(NAMES);
    let (adapter, entries) = named(&state, Adapter::open(gate, mode, &sandboxes))?;
    let recorded = match entries {
        Some(entries) => format!("revision {entries}"),
        None => "not started".into(),
    };
    if !named(&state, adapter.ends_grants())? {
        eprintln!(
            "piecemeal: the record of names in {} does not follow the ledger beside it. \
             Deletions will end no grants from this state",
            state.display()
        );
    }
    let banner = format!(
        "Piecemeal interceptor · {} · fleet {}\n\
         Catalog  {}\n\
         Ledger   {} · {recorded}\n\
         Socket   {}\n\n\
         Add this to the gateway's configuration and restart the gateway:\n\n{}",
        mode.name(),
        adapter.gate().catalog().fleet(),
        config.display(),
        ledger.display(),
        socket.display(),
        interceptor::registration(&socket, mode)
    );
    let trace = trace.map(private_file).transpose()?;
    interceptor::serve(Interceptor::new(adapter, trace), &socket, || {
        let _ = print(banner);
    })?;
    Ok(ExitCode::SUCCESS)
}
