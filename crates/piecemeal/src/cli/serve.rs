use super::args::Served;
use super::state::StateDirectory;
use super::{InFile, print, read_catalog};
use piecemeal::Kernel;
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::LedgerFile;
use piecemeal::openshell::{self, Adapter, Mode, OpenshellCommand, Sockets};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::ExitCode;

pub(super) struct Options<'a> {
    pub(super) create: Option<Mode>,
    pub(super) gateway: Option<String>,
    pub(super) expected_head: Option<String>,
    pub(super) trace: Option<&'a Path>,
}

pub(super) fn serve(served: &Served, options: &Options) -> Result<ExitCode> {
    check_history(&served.state, options.create.is_some()).in_file(&served.state)?;
    let catalog = read_catalog(&served.catalog)?;
    let kernel = Kernel::bundled()?;
    kernel.self_test()?;

    let state = match options.create {
        Some(_) => StateDirectory::create(&served.state)?,
        None => StateDirectory::open(&served.state)?,
    };
    let _lock = state.lock_for_serving()?;
    let sockets = Sockets::in_directory(state.path());
    let ledger = LedgerFile {
        path: state.ledger(),
        expected_head: options.expected_head.clone(),
    };

    let adapter = match options.create {
        Some(mode) => Adapter::start(kernel, catalog, ledger.path.clone(), mode),
        None => Adapter::open(kernel, catalog, ledger.path.clone()),
    };
    let adapter = adapter.in_file(state.path())?;
    let started = adapter.snapshot()?;
    ledger.check_head(&started.head).in_file(&ledger.path)?;
    let config = state.path().join("gateway.toml");
    let registration = openshell::registration(&sockets, adapter.mode());
    write_private(&config, registration.as_bytes()).in_file(&config)?;

    let banner = format!(
        "Piecemeal interceptor · {} · fleet {}\n\
         Catalog  {}\n\
         Ledger   {} · revision {} · head {}\n\
         Sockets  {} · {}\n\
         Deleted  {}\n\
         Gateway  configured with {}",
        adapter.mode().name(),
        adapter.catalog().fleet(),
        served.catalog.display(),
        ledger.path.display(),
        started.revision,
        started.head,
        sockets.deciding.display(),
        sockets.observing.display(),
        match &options.gateway {
            Some(name) => format!("as reported, and as listed by openshell --gateway {name}"),
            None => "as reported. Some deletions are not: see --gateway".to_string(),
        },
        config.display(),
    );

    let trace = options.trace.map(open_trace).transpose()?;
    let gateway = options.gateway.clone().map(OpenshellCommand::new);
    let stopped = openshell::serve(adapter, trace, gateway, &sockets, || _ = print(banner))?;
    print(format!(
        "Stopped at revision {} · head {}",
        stopped.revision, stopped.head
    ))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let directory = path.parent().unwrap_or(Path::new("."));
    let mut builder = tempfile::Builder::new();
    let private = fs::Permissions::from_mode(0o600);
    let mut file = builder
        .permissions(private)
        .tempfile_in(directory)
        .map_err(Error::invalid)?;
    file.write_all(bytes).map_err(Error::invalid)?;
    file.persist(path).map_err(Error::invalid)?;
    Ok(())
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

fn open_trace(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    let file = options
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
        .map_err(Error::invalid)
        .in_file(path)?;
    match file
        .metadata()
        .map(|found| found.permissions().mode())
        .map_err(Error::invalid)
        .in_file(path)?
        & 0o077
    {
        0 => Ok(file),
        _ => error::invalid("it is open to other users. Make it 0600").in_file(path),
    }
}
