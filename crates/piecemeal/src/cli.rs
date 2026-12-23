mod args;
mod decide;
mod inspect;
mod rebase;
mod release;
mod report;
mod serve;
mod state;

use args::{Cli, Command};
use clap::Parser;
use piecemeal::catalog::Catalog;
use piecemeal::error::{Error, Result};
use piecemeal::ledger::{self, LedgerFile, Verified};
use piecemeal::openshell::Mode;
use piecemeal::{Kernel, PROTOCOL};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

pub fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Command::Doctor => doctor(),
        Command::Check {
            policy,
            sandbox,
            served,
            json,
        } => {
            // Only the default state may hold no ledger yet: a named one is likely a slip.
            let empty_allowed = !served.names_state();
            decide::check(
                &policy,
                sandbox.named(),
                &served.resolve()?,
                empty_allowed,
                json,
            )
        }
        Command::Status { state, json } => inspect::status(&state.resolve()?, json),
        Command::Explain { entry, state, json } => {
            inspect::explain(entry as usize, &state.resolve()?, json)
        }
        Command::Rebase {
            served,
            expected_head,
        } => rebase::rebase(&served.resolve()?, expected_head),
        Command::Serve {
            served,
            create,
            advisory,
            gateway,
            expected_head,
            trace,
        } => {
            let options = serve::Options {
                create: create.then_some(if advisory {
                    Mode::Advisory
                } else {
                    Mode::Enforcing
                }),
                gateway,
                expected_head,
                trace: trace.as_deref(),
            };
            serve::serve(&served.resolve()?, &options)
        }
        Command::Release {
            file,
            digest,
            to,
            reason,
            served,
        } => release::release(&served.resolve()?, &file, digest.as_deref(), &to, &reason),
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

fn read_verified(path: &Path, expected_head: Option<String>) -> Result<Verified> {
    let ledger = LedgerFile {
        path: path.to_path_buf(),
        expected_head,
    };
    ledger::read_verified(&Kernel::bundled()?, &ledger).in_file(path)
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
