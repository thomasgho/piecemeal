//! The command line. Each command reads files, calls the library and prints the result.

mod args;
mod decide;
mod export;
mod history;
mod prune;
mod rebase;
mod report;
mod serve;
mod state;

use args::{Cli, Command, Example, ExportCommand};
use clap::Parser;
use piecemeal::catalog::Catalog;
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::{self, History, LedgerFile};
use piecemeal::openshell::Mode;
use piecemeal::{Kernel, Outcome, PROTOCOL};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

/// Runs the command in the process's arguments. If they are wrong, or ask for help, this
/// prints a message and ends the process.
pub fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Command::Init { example } => init(example),
        Command::Doctor => doctor(),
        Command::Check {
            input,
            ledger,
            json,
        } => decide::check(&input.input(), ledger.file(), json),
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
            decide::record(&input.input(), ledger, create, json)
        }
        Command::Status { ledger, json } => history::status(&ledger.file(), json),
        Command::Explain {
            revision,
            ledger,
            json,
        } => history::explain(revision as usize, &ledger.file(), json),
        Command::Audit(args::AuditCommand::Save { ledger, out }) => {
            history::save(&ledger.file(), &out)
        }
        Command::Audit(args::AuditCommand::Verify {
            file,
            expected_head,
        }) => history::verify(&file, &expected_head),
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
                mode: match enforce {
                    true => Mode::Enforcing,
                    false => Mode::Advisory,
                },
                expected_head: expected_head.as_deref(),
                trace: trace.as_deref(),
            };
            serve::serve(&served, &options)
        }
        Command::Prune { served, gateway } => prune::prune(&served, &gateway),
        Command::Export(ExportCommand::Prepare {
            store,
            from,
            at,
            path,
            served,
        }) => export::prepare(&served, &store, &from, &at, &path),
        Command::Export(ExportCommand::Inspect { export, state }) => {
            export::inspect(&state, &export)
        }
        Command::Export(ExportCommand::Release {
            export,
            digest,
            to,
            reason,
            served,
        }) => export::release(&served, &export, &digest, &to, &reason),
    }
}

fn print(text: impl AsRef<str>) -> Result<ExitCode> {
    writeln!(io::stdout().lock(), "{}", text.as_ref())
        .map_err(|error| Error::invalid(format!("cannot write the result: {error}")))?;
    Ok(ExitCode::SUCCESS)
}

/// Adds the file an error is about to its message.
fn in_file<T>(path: &Path, result: Result<T>) -> Result<T> {
    result.map_err(|error| error.context(path.display()))
}

fn read_catalog(path: &Path) -> Result<Catalog> {
    let opened = File::open(path).map_err(Error::invalid);
    in_file(path, opened.and_then(Catalog::read))
}

fn read_verified(ledger: &LedgerFile) -> Result<(History, Outcome)> {
    let read = ledger::read_verified(&Kernel::bundled()?, ledger);
    in_file(&ledger.path, read)
}

fn doctor() -> Result<ExitCode> {
    let kernel = Kernel::bundled()?;
    match kernel.self_test() {
        Ok(path) => {
            let note = match Kernel::has_pinned_digest() {
                true => "",
                false => "\nThis build did not record which kernel it belongs to.",
            };
            print(format!("Kernel OK  {PROTOCOL}  {}{note}", path.display()))
        }
        Err(error) => {
            eprintln!("Kernel check failed: {error}");
            Ok(ExitCode::FAILURE)
        }
    }
}

fn init(example: Option<Example>) -> Result<ExitCode> {
    let files: &[(&str, &str)] = match example {
        None => &[("plan.yaml", include_str!("../examples/starter.yaml"))],
        Some(Example::Release) => &[
            ("plan.yaml", include_str!("../examples/release/plan.yaml")),
            (
                "piecemeal.yaml",
                include_str!("../examples/release/piecemeal.yaml"),
            ),
            (
                "writer.yaml",
                include_str!("../examples/release/writer.yaml"),
            ),
            (
                "publisher.yaml",
                include_str!("../examples/release/publisher.yaml"),
            ),
        ],
    };
    let exists = |name: &str| Path::new(name).symlink_metadata().is_ok();
    if let Some((name, _)) = files.iter().find(|(name, _)| exists(name)) {
        return error::invalid(format!("{name} already exists"));
    }
    for (name, contents) in files {
        let written =
            File::create_new(name).and_then(|mut file| file.write_all(contents.as_bytes()));
        in_file(Path::new(name), written.map_err(Error::invalid))?;
    }
    let names: Vec<_> = files.iter().map(|(name, _)| *name).collect();
    let mut message = format!("Created {}. Run piecemeal check.", names.join(", "));
    if example.is_some() {
        message += "\nThe last step of the plan is refused, as it would publish a secret (exit 1).\n\
                    The same with OpenShell policies, recorded in a ledger:\n  \
                    piecemeal record --ledger try.sqlite --create --new-sandbox writer --policy writer.yaml\n  \
                    piecemeal check --ledger try.sqlite --new-sandbox publisher --policy publisher.yaml";
    }
    print(message)
}
