//! Ending the grants of sandboxes that are gone.

use super::release::catalog;
use super::{LEDGER, named, print, private_directory};
use piecemeal::Kernel;
use piecemeal::admission::Gate;
use piecemeal::error::{self, Result};
use piecemeal::openshell::{self, Adapter, Gone, Openshell};
use std::path::Path;
use std::process::ExitCode;

pub(super) fn prune(state: &Path, config: &Path, gateway: &str) -> Result<ExitCode> {
    let ledger = state.join(LEDGER);
    if !ledger.exists() {
        return named(&ledger, error::invalid("there is no ledger here"));
    }
    let state = &private_directory(state)?;
    let gate = Gate::new(Kernel::bundled()?, catalog(config)?, ledger);
    let adapter = named(state, Adapter::resume(gate))?;
    let openshell = Openshell {
        command: Path::new("openshell"),
        gateway,
    };
    let (held, gone) = openshell::prune(&adapter, &openshell, state)?;
    let mut lines = vec![match held {
        0 => "The ledger holds no sandbox the gateway reported.".to_string(),
        _ => format!(
            "The gateway has {} of the {held} sandboxes the ledger holds.",
            held - gone.len()
        ),
    }];
    lines.extend(gone.iter().map(|Gone { id, sandbox, ended }| match ended {
        Some(revision) => {
            format!("{sandbox} ({id}) is gone · its grants ended at revision {revision}")
        }
        None => format!(
            "{sandbox} ({id}) is gone · no grants were ended: it had none left, or its name may \
             stand for another sandbox"
        ),
    }));
    print(lines.join("\n"))
}
