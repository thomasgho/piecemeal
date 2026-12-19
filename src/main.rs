mod cli;

use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run(env::args_os().skip(1)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("piecemeal: {error}");
            ExitCode::from(2)
        }
    }
}
