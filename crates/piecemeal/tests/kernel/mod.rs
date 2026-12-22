mod answers;
mod histories;
mod mutants;
mod protocol;
mod session;

use crate::support::KERNEL;
use std::process::Command;

fn kernel() -> Command {
    Command::new(KERNEL)
}
