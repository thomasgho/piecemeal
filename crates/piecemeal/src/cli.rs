mod args;
mod decide;
mod inspect;
mod prune;
mod rebase;
mod release;
mod report;
mod serve;
mod state;

use args::{Cli, Command};
use clap::Parser;
use piecemeal::catalog::Catalog;
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::{self, LedgerFile, Verified};
use piecemeal::openclaw::Installation;
use piecemeal::openshell::Mode;
use piecemeal::{Kernel, PROTOCOL};
use state::{StateDirectory, catalog_or_default};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

pub fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Command::Init => init(),
        Command::Doctor => doctor(),
        Command::Check {
            input,
            ledger,
            json,
        } => decide::check(input.input(), ledger.file().as_ref(), json),
        Command::Record {
            input,
            ledger,
            create,
            expected_head,
            json,
        } => {
            let ledger = LedgerFile {
                path: ledger,
                expected_head,
            };
            decide::record(input.input(), &ledger, create, json)
        }
        Command::Status { ledger, json } => inspect::status(&ledger.file()?, json),
        Command::Explain {
            revision,
            ledger,
            json,
            openclaw,
        } => inspect::explain(revision as usize, &ledger.file()?, json, openclaw),
        Command::Rebase {
            ledger,
            state,
            catalog,
            out,
            expected_head,
        } => match (ledger, out, state) {
            (Some(path), Some(out), None) => {
                let ledger = LedgerFile {
                    path,
                    expected_head,
                };
                rebase::to_file(&ledger, &catalog, &out)
            }
            (None, None, Some(state)) => rebase::in_state(&state, &catalog, expected_head),
            _ => error::invalid("give --ledger and --out, or --state"),
        },
        Command::Serve {
            served,
            create,
            enforce,
            expected_head,
            trace,
        } => {
            let options = serve::Options {
                create,
                mode: mode(enforce),
                expected_head,
                trace: trace.as_deref(),
            };
            serve::serve(&served.resolve()?, &options)
        }
        Command::GatewayConfig { state, enforce } => {
            serve::gateway_config(&StateDirectory::or_default(state)?, mode(enforce))
        }
        Command::Prune { served, gateway } => prune::prune(&served.resolve()?, &gateway),
        Command::OpenclawCheck { catalog } => openclaw_check(&catalog_or_default(catalog)?),
        Command::Release {
            file,
            digest,
            to,
            reason,
            served,
        } => release::release(&served.resolve()?, &file, digest.as_deref(), &to, &reason),
    }
}

fn mode(enforce: bool) -> Mode {
    if enforce {
        Mode::Enforcing
    } else {
        Mode::Advisory
    }
}

fn print(text: impl AsRef<str>) -> Result<ExitCode> {
    writeln!(io::stdout().lock(), "{}", text.as_ref())
        .map_err(|error| Error::invalid(format!("cannot write the result: {error}")))?;
    Ok(ExitCode::SUCCESS)
}

trait InFile<T> {
    fn in_file(self, path: &Path) -> Result<T>;
}

impl<T> InFile<T> for Result<T> {
    fn in_file(self, path: &Path) -> Result<T> {
        self.map_err(|error| error.context(path.display()))
    }
}

fn read_catalog(path: &Path) -> Result<Catalog> {
    let opened = File::open(path).map_err(Error::invalid);
    opened.and_then(Catalog::read).in_file(path)
}

fn read_verified(ledger: &LedgerFile) -> Result<Verified> {
    ledger::read_verified(&Kernel::bundled()?, ledger).in_file(&ledger.path)
}

fn doctor() -> Result<ExitCode> {
    let kernel = Kernel::bundled()?;
    match kernel.self_test() {
        Ok(path) => {
            let note = if Kernel::has_pinned_digest() {
                ""
            } else {
                "\nThis build did not record which kernel it belongs to."
            };
            print(format!("Kernel OK  {PROTOCOL}  {}{note}", path.display()))
        }
        Err(error) => {
            eprintln!("Kernel check failed: {error}");
            Ok(ExitCode::FAILURE)
        }
    }
}

fn openclaw_check(catalog: &Path) -> Result<ExitCode> {
    let catalog = read_catalog(catalog)?;
    eprintln!("Asking openclaw how its agents are set up. This takes some seconds.");
    let warnings = Installation::read(Path::new("openclaw"))?.warnings(&catalog);
    if warnings.is_empty() {
        return print("Nothing was found that goes past the gateway.");
    }
    print(warnings.join("\n\n"))?;
    Ok(ExitCode::FAILURE)
}

fn init() -> Result<ExitCode> {
    let files = [
        (
            "catalog.yaml",
            include_str!("../../../examples/catalog.yaml"),
        ),
        (
            "writer-policy.yaml",
            include_str!("../../../examples/writer-policy.yaml"),
        ),
        (
            "publisher-policy.yaml",
            include_str!("../../../examples/publisher-policy.yaml"),
        ),
    ];
    let exists = |name: &str| Path::new(name).symlink_metadata().is_ok();
    if let Some((name, _)) = files.iter().find(|(name, _)| exists(name)) {
        return error::invalid(format!("{name} already exists"));
    }
    for (name, contents) in files {
        File::create_new(name)
            .and_then(|mut file| file.write_all(contents.as_bytes()))
            .map_err(Error::invalid)
            .in_file(Path::new(name))?;
    }
    print(
        "Created catalog.yaml, which says what each place is, and two sandbox policies.\n\
         Neither leaks alone. After the first, the second is refused (exit 1):\n  \
         piecemeal record --ledger try.sqlite --create --new-sandbox writer --policy writer-policy.yaml\n  \
         piecemeal check --ledger try.sqlite --new-sandbox publisher --policy publisher-policy.yaml",
    )
}
