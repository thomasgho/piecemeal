#![cfg_attr(test, allow(clippy::string_slice, clippy::wildcard_enum_match_arm))]

//! Decides whether a change to what sandboxes may reach could let a secret out.
//!
//! Sandboxes, sources (secrets), stores and sinks are nodes; what a policy lets a sandbox reach
//! adds edges. A node is exposed once a secret could have reached it, and stays exposed.

pub mod catalog;
pub mod decider;
pub mod error;
mod graph;
mod kernel;
pub mod ledger;
pub mod openclaw;
#[cfg(feature = "openshell")]
pub mod openshell;
mod plan;
mod yaml;

pub use error::{Error, ErrorKind};
pub use graph::{Change, Edge};
pub use kernel::{Decision, Kernel, PROTOCOL, Session};
pub use plan::Plan;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
