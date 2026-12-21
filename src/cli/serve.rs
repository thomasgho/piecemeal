use super::{LEDGER, LOCK, REBASED, SOCKET, claim, named, print, private_directory};
use piecemeal::Kernel;
use piecemeal::admission::Gate;
use piecemeal::catalog::Catalog;
use piecemeal::error::{self, Error, Result};
use piecemeal::openshell::interceptor::{self, Interceptor};
use piecemeal::openshell::{Adapter, Mode};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;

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
    create: bool,
    trace: Option<&Path>,
) -> Result<ExitCode> {
    // What a fleet could have learned cannot be found out again, so a state that was lost
    // must not pass for one that is new.
    let was_served = state.join(LOCK).exists() || state.join(LEDGER).exists();
    match (was_served, create) {
        (false, false) => {
            return named(
                state,
                error::invalid(
                    "there is no history here. If this fleet was served before, its ledger is \
                     missing and what its sandboxes and stores may hold is not known. Pass \
                     --create to start a history, for a fleet whose sandboxes and stores are new",
                ),
            );
        }
        (true, true) => {
            return named(
                state,
                error::invalid("there is a history here already. Serve without --create"),
            );
        }
        _ => {}
    }
    let opened = File::open(config).map_err(Error::invalid);
    let catalog = named(config, opened.and_then(Catalog::read))?;
    // A kernel that cannot decide is found now, not by the gateway's first operation.
    let kernel = Kernel::bundled()?;
    kernel.probe()?;
    let state = private_directory(state)?;
    let _claimed = claim(&state)?;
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
    let (adapter, entries) = named(&state, Adapter::open(gate, mode))?;
    let recorded = match entries {
        0 => "not started".into(),
        entries => format!("revision {entries}"),
    };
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
