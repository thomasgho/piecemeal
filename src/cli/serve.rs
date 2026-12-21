use super::args::ServedArgs;
use super::state::StateDirectory;
use super::{in_file, print, read_catalog};
use piecemeal::Kernel;
use piecemeal::error::{self, Error, Result};
use piecemeal::openshell::{self, Adapter, Interceptor, Mode};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::ExitCode;

pub(super) struct Options<'a> {
    pub(super) create: bool,
    pub(super) mode: Mode,
    pub(super) expected_head: Option<&'a str>,
    pub(super) trace: Option<&'a Path>,
}

pub(super) fn serve(served: &ServedArgs, options: &Options) -> Result<ExitCode> {
    in_file(&served.state, check_history(&served.state, options.create))?;
    let catalog = read_catalog(&served.catalog)?;
    // A kernel that does not work is noticed now and not at the gateway's first operation.
    let kernel = Kernel::bundled()?;
    kernel.self_test()?;
    let state = match options.create {
        true => StateDirectory::create(&served.state)?,
        false => StateDirectory::open(&served.state)?,
    };
    let _lock = state.lock_for_serving()?;
    let (ledger, socket) = (state.ledger(), state.socket());
    let adapter = match options.create {
        true => Adapter::start(kernel, catalog, ledger.clone(), options.mode),
        false => Adapter::open(kernel, catalog, ledger.clone()),
    };
    let adapter = in_file(state.path(), adapter)?;
    in_file(state.path(), check_mode(adapter.mode(), options.mode))?;
    let started = adapter.snapshot()?;
    if options
        .expected_head
        .is_some_and(|head| head != started.head)
    {
        return in_file(
            &ledger,
            error::ledger(format!(
                "the ledger has head {}, not the expected one",
                started.head
            )),
        );
    }
    let banner = format!(
        "Piecemeal interceptor · {} · fleet {}\n\
         Catalog  {}\n\
         Ledger   {} · revision {} · head {}\n\
         Socket   {}\n\n\
         Add this to the gateway's configuration and restart the gateway:\n\n{}",
        options.mode.name(),
        adapter.catalog().fleet(),
        served.catalog.display(),
        ledger.display(),
        started.revision,
        started.head,
        socket.display(),
        openshell::registration(&socket, options.mode)
    );
    let trace = options.trace.map(open_trace).transpose()?;
    let interceptor = Interceptor::new(adapter, trace);
    let stopped = openshell::serve(interceptor, &socket, || _ = print(banner))?;
    // With --expected-head this shows at the next start that the ledger is still the same.
    print(format!(
        "Stopped at revision {} · head {}",
        stopped.revision, stopped.head
    ))
}

/// What a fleet could have learned cannot be found out again. So a ledger that is missing is
/// an error, and does not pass for that of a new fleet.
fn check_history(state: &Path, create: bool) -> Result<()> {
    let ledger = StateDirectory::ledger_in(state);
    // An empty file is left if a ledger was being created and the process was killed.
    let exists = fs::metadata(ledger).is_ok_and(|file| file.len() > 0);
    match (exists, create) {
        (false, false) => error::invalid(
            "there is no history here. If this fleet was served before, its ledger is missing \
             and what its sandboxes and stores may hold is not known. Pass --create to start a \
             history, for a fleet whose sandboxes and stores are new",
        ),
        (true, true) => error::invalid("there is a history here already. Serve without --create"),
        _ => Ok(()),
    }
}

fn check_mode(started_in: Mode, requested: Mode) -> Result<()> {
    match (started_in, requested) {
        (Mode::Advisory, Mode::Enforcing) => error::invalid(
            "this ledger was started in advisory mode, when operations that were refused went \
             ahead. Enforce from an empty state directory, on a fleet whose sandboxes are new. \
             List a store that may hold a secret by now as a secret",
        ),
        (Mode::Enforcing, Mode::Advisory) => error::invalid(
            "this ledger was started with --enforce, and without it operations would go ahead \
             that the ledger does not hold. Serve without --enforce from an empty state \
             directory",
        ),
        _ => Ok(()),
    }
}

/// A trace holds every policy the gateway was given, so only its owner may read it.
fn open_trace(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    let opened = options.append(true).create(true).mode(0o600).open(path);
    let file = in_file(path, opened.map_err(Error::invalid))?;
    let mode = file.metadata().map(|found| found.permissions().mode());
    match in_file(path, mode.map_err(Error::invalid))? & 0o077 {
        0 => Ok(file),
        _ => in_file(
            path,
            error::invalid("it is open to other users. Make it 0600"),
        ),
    }
}
