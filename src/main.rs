mod cli;

use piecemeal::Kind;
use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run(env::args_os().skip(1)) {
        Ok(code) => code,
        Err(error) if error.kind() == Kind::Unresolved => {
            eprintln!("piecemeal: unresolved: {error}");
            ExitCode::from(3)
        }
        Err(error) => {
            eprintln!("piecemeal: {error}");
            ExitCode::from(2)
        }
    }
}
