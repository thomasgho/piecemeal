mod histories;
mod mutants;
mod protocol;
mod session;

use std::process::Command;

fn kernel() -> Command {
    Command::new("target/libexec/piecemeal/kernel")
}
