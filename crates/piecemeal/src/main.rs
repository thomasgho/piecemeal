#![cfg_attr(test, allow(clippy::wildcard_enum_match_arm))]

mod cli;

use piecemeal::ErrorKind;
use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run() {
        Ok(code) => code,
        Err(error) if error.kind() == ErrorKind::Unresolved => {
            eprintln!("piecemeal: unresolved: {error}");
            ExitCode::from(3)
        }
        Err(error) => {
            eprintln!("piecemeal: {error}");
            ExitCode::from(2)
        }
    }
}
