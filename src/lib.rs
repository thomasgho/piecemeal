pub mod admission;
pub mod catalog;
mod kernel;
pub mod ledger;
#[cfg(feature = "openshell")]
pub mod openshell;
mod plan;
mod yaml;

pub use kernel::{Answer, Decision, Kernel, Outcome, PROTOCOL, Session};
pub use plan::{Change, Edge, Origin, Plan, Presence};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
