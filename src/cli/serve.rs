use super::{named, print};
use piecemeal::Kernel;
use piecemeal::admission::Gate;
use piecemeal::catalog::Catalog;
use piecemeal::error::{Error, Result};
use piecemeal::openshell::interceptor::{self, Interceptor};
use piecemeal::openshell::routes;
use piecemeal::openshell::{Adapter, Mode};
use std::fs::{DirBuilder, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The directory that holds the ledger and the socket, open to its owner only.
fn private_directory(state: &Path) -> Result<PathBuf> {
    let made = DirBuilder::new().recursive(true).mode(0o700).create(state);
    let found = made.and_then(|()| state.canonicalize());
    named(state, found.map_err(Error::invalid))
}

/// A trace holds every policy the gateway was asked to apply.
fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    let opened = options.append(true).create(true).mode(0o600).open(path);
    named(path, opened.map_err(Error::invalid))
}

/// What an operator adds to the gateway's configuration: one registration to be asked
/// before an operation is committed, and one to be told once it is. The gateway takes one
/// failure policy for each, and being told cannot be allowed to fail an operation.
fn registration(socket: &Path, mode: Mode) -> String {
    let service = |name: &str, failure_policy: &str| {
        format!(
            "[[openshell.gateway.interceptors]]\n\
             name = \"{name}\"\n\
             grpc_endpoint = \"unix://{}\"\n\
             failure_policy = \"{failure_policy}\"\n\
             binding_policy = \"allowlist\"\n\
             timeout = \"2s\"\n",
            socket.display()
        )
    };
    let binding = |route: &str, phase: &str| {
        format!(
            "\n[[openshell.gateway.interceptors.bindings]]\n\
             rpc = \"{route}\"\n\
             phases = [\"{phase}\"]\n"
        )
    };
    let asked: String = routes::bound()
        .map(|route| binding(route, "validate"))
        .collect();
    let told: String = routes::OBSERVED
        .map(|route| binding(route, "post_commit"))
        .concat();
    let asking = service("piecemeal", mode.failure_policy());
    let observing = service("piecemeal-observer", "fail_open");
    format!("{asking}{asked}\n{observing}{told}")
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
    let ledger = state.join("ledger.sqlite");
    let socket = state.join("interceptor.sock");
    let gate = Gate::new(kernel, catalog, ledger.clone());
    let sandboxes = state.join("sandboxes.sqlite");
    let adapter = named(&state, Adapter::new(gate, mode, &sandboxes))?;
    // The recorded history is decided again now, so that a ledger that no longer replays
    // stops the interceptor before a gateway relies on it.
    let recorded = match named(&ledger, adapter.gate().open())? {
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
        adapter.gate().catalog().fleet(),
        config.display(),
        ledger.display(),
        socket.display(),
        registration(&socket, mode)
    );
    let trace = trace.map(private_file).transpose()?;
    interceptor::serve(Interceptor::new(adapter, trace), &socket, || {
        let _ = print(banner);
    })?;
    Ok(ExitCode::SUCCESS)
}
