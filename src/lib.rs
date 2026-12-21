#![cfg_attr(test, allow(clippy::string_slice, clippy::wildcard_enum_match_arm))]

//! Decides whether a change to what sandboxes may reach could let a secret out.
//!
//! Sandboxes, sources (secrets), stores and sinks are nodes; what a policy lets a sandbox reach
//! adds edges. A node is exposed once a secret could have reached it, and stays exposed.

pub mod catalog;
pub mod decider;
pub mod error;
pub mod export;
mod kernel;
pub mod ledger;
mod node;
#[cfg(feature = "openshell")]
pub mod openshell;
mod plan;
mod yaml;

pub use error::{Error, ErrorKind};
pub use kernel::{Decision, Kernel, Outcome, PROTOCOL, ReplayAnswer, Session};
pub use node::Edge;
pub use plan::{Change, ExpectedNode, GrantContext, Plan};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
