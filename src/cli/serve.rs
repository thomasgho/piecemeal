use super::args::ServedArgs;
use super::state::StateDirectory;
use super::{in_file, print, read_catalog};
use piecemeal::Kernel;
use piecemeal::error::{self, Error, Result};
use piecemeal::openshell::{self, Adapter, Mode};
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
    let kernel = Kernel::bundled()?;
    kernel.self_test()?;
    let state = if options.create {
        StateDirectory::create(&served.state)?
    } else {
        StateDirectory::open(&served.state)?
    };
    let _lock = state.lock_for_serving()?;
    let (ledger, socket) = (state.ledger(), state.socket());
    let adapter = if options.create {
        Adapter::start(kernel, catalog, ledger.clone(), options.mode)
    } else {
        Adapter::open(kernel, catalog, ledger.clone())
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
         Socket   {}\n\
         Gateway  configured with: piecemeal gateway-config --state {}{}",
        options.mode.name(),
        adapter.catalog().fleet(),
        served.catalog.display(),
        ledger.display(),
        started.revision,
        started.head,
        socket.display(),
        state.path().display(),
        match options.mode {
            Mode::Advisory => "",
            Mode::Enforcing => " --enforce",
        }
    );
    let trace = options.trace.map(open_trace).transpose()?;
    let stopped = openshell::serve(adapter, trace, &socket, || _ = print(banner))?;
    print(format!(
        "Stopped at revision {} · head {}",
        stopped.revision, stopped.head
    ))
}

pub(super) fn gateway_config(state: &Path, mode: Mode) -> Result<ExitCode> {
    let path = state
        .canonicalize()
        .or_else(|_| std::path::absolute(state))
        .map_err(Error::invalid);
    let socket = StateDirectory::socket_in(&in_file(state, path)?);
    print(openshell::registration(&socket, mode).trim_end())
}

fn check_history(state: &Path, create: bool) -> Result<()> {
    let ledger = StateDirectory::ledger_in(state);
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

fn open_trace(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    let file = in_file(
        path,
        options
            .append(true)
            .create(true)
            .mode(0o600)
            .open(path)
            .map_err(Error::invalid),
    )?;
    match in_file(
        path,
        file.metadata()
            .map(|found| found.permissions().mode())
            .map_err(Error::invalid),
    )? & 0o077
    {
        0 => Ok(file),
        _ => in_file(
            path,
            error::invalid("it is open to other users. Make it 0600"),
        ),
    }
}
