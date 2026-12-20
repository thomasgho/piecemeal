use super::{named, print};
use piecemeal::Kernel;
use piecemeal::admission::Gate;
use piecemeal::catalog::Catalog;
use piecemeal::openshell::interceptor::{self, Interceptor, Mode};
use piecemeal::openshell::routes;
use std::fs::{DirBuilder, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The directory that holds the ledger and the socket, open to its owner only.
fn private_directory(state: &Path) -> Result<PathBuf, String> {
    let made = DirBuilder::new().recursive(true).mode(0o700).create(state);
    let found = made.and_then(|()| state.canonicalize());
    named(state, found.map_err(|e| e.to_string()))
}

/// A trace holds every policy the gateway was asked to apply.
fn private_file(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    let opened = options.append(true).create(true).mode(0o600).open(path);
    named(path, opened.map_err(|e| e.to_string()))
}

/// What an operator adds to the gateway's configuration to have it ask this interceptor.
fn registration(socket: &Path, mode: Mode) -> String {
    let mut text = format!(
        "[[openshell.gateway.interceptors]]\n\
         name = \"piecemeal\"\n\
         grpc_endpoint = \"unix://{}\"\n\
         failure_policy = \"{}\"\n\
         binding_policy = \"exact\"\n\
         timeout = \"2s\"\n",
        socket.display(),
        mode.failure_policy()
    );
    for route in routes::bound() {
        text += &format!(
            "\n[[openshell.gateway.interceptors.bindings]]\n\
             rpc = \"{route}\"\n\
             phases = [\"validate\"]\n"
        );
    }
    text
}

pub(super) fn serve(
    config: &Path,
    state: &Path,
    mode: Mode,
    trace: Option<&Path>,
) -> Result<ExitCode, String> {
    let opened = File::open(config).map_err(|e| e.to_string());
    let catalog = named(config, opened.and_then(Catalog::read))?;
    // A kernel that cannot decide is found now, not by the gateway's first operation.
    let kernel = Kernel::bundled()?;
    kernel.probe()?;
    let state = private_directory(state)?;
    let ledger = state.join("ledger.sqlite");
    let socket = state.join("interceptor.sock");
    let gate = Gate::new(kernel, catalog, ledger.clone());
    // The recorded history is decided again now, so that a ledger that no longer replays
    // stops the interceptor before a gateway relies on it.
    let recorded = match named(&ledger, gate.open())? {
        Some(entries) => format!("revision {entries}"),
        None => "not started".into(),
    };
    let banner = format!(
        "Piecemeal interceptor · {} · fleet {}\n\
         Catalog  {}\n\
         Ledger   {} · {recorded}\n\
         Socket   {}\n\n\
         Add this to the gateway's configuration and restart the gateway:\n\n{}",
        mode.name(),
        gate.catalog().fleet(),
        config.display(),
        ledger.display(),
        socket.display(),
        registration(&socket, mode)
    );
    let trace = trace.map(private_file).transpose()?;
    interceptor::serve(Interceptor::new(gate, mode, trace), &socket, || {
        let _ = print(banner);
    })?;
    Ok(ExitCode::SUCCESS)
}
