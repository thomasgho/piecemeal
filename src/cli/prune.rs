use super::args::ServedArgs;
use super::state::StateDirectory;
use super::{in_file, print, read_catalog};
use piecemeal::Kernel;
use piecemeal::error::{self, Result};
use piecemeal::openshell::{self, Adapter, DeletedSandbox, OpenshellCommand};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

pub(super) fn prune(served: &ServedArgs, gateway: &str) -> Result<ExitCode> {
    let ledger = StateDirectory::ledger_in(&served.state);
    if !ledger.exists() {
        return in_file(&ledger, error::invalid("there is no ledger here"));
    }
    let state = StateDirectory::open(&served.state)?;
    let catalog = read_catalog(&served.catalog)?;
    let opened = Adapter::open(Kernel::bundled()?, catalog, state.ledger());
    let adapter = in_file(state.path(), opened)?;
    let openshell = OpenshellCommand {
        path: Path::new("openshell"),
        gateway,
    };
    let report = openshell::prune(&adapter, &openshell, state.path(), wait)?;
    let mut lines = vec![match report.known {
        0 => "The ledger holds no sandbox the gateway reported.".to_string(),
        known => format!(
            "The gateway has {} of the {known} sandboxes the ledger holds.",
            known - report.deleted.len()
        ),
    }];
    lines.extend(report.deleted.iter().map(describe));
    lines.extend(report.freed_names.iter().map(|(name, revision)| {
        format!(
            "no sandbox is named {name} · the grants under the name ended at revision {revision}"
        )
    }));
    print(lines.join("\n"))
}

fn wait(time: Duration) {
    let seconds = time.as_secs();
    eprintln!("Waiting {seconds} s, in case a sandbox is still being created");
    std::thread::sleep(time);
}

fn describe(sandbox: &DeletedSandbox) -> String {
    let DeletedSandbox { id, name, .. } = sandbox;
    match sandbox.grants_ended_at {
        Some(revision) => {
            format!("{name} ({id}) is gone · its grants ended at revision {revision}")
        }
        None => format!(
            "{name} ({id}) is gone · no grants were ended: it had none left, or another sandbox \
             may have its name"
        ),
    }
}
