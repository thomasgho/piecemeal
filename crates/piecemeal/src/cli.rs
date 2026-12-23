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
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::{self, LedgerFile, Verified};
use piecemeal::openshell::Mode;
use piecemeal::{Kernel, PROTOCOL};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

pub fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Command::Init => init(),
        Command::Doctor => doctor(),
        Command::Check {
            policy,
            sandbox,
            served,
            json,
        } => decide::check(&policy, sandbox.named(), &served.resolve()?, json),
        Command::Status { state, json } => inspect::status(&state.resolve()?, json),
        Command::Explain {
            revision,
            state,
            json,
        } => inspect::explain(revision as usize, &state.resolve()?, json),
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

fn init() -> Result<ExitCode> {
    let files = [
        (
            "catalog.yaml",
            include_str!("../../../examples/shared-store/catalog.yaml"),
        ),
        (
            "writer-policy.yaml",
            include_str!("../../../examples/shared-store/writer-policy.yaml"),
        ),
        (
            "publisher-policy.yaml",
            include_str!("../../../examples/shared-store/publisher-policy.yaml"),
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
         Neither leaks alone:\n  \
         piecemeal check writer-policy.yaml --new-sandbox writer --catalog catalog.yaml\n  \
         piecemeal check publisher-policy.yaml --new-sandbox publisher --catalog catalog.yaml\n\
         Once a gateway served with this catalog runs the writer, the publisher is refused.",
    )
}
