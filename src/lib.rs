mod kernel;
pub mod ledger;
mod plan;

pub use kernel::{Answer, Decision, Kernel, Outcome, PROTOCOL};
pub use plan::{Change, Edge, Plan};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
