//! Decides whether a change to what sandboxes may reach lets a secret out, and keeps the
//! history that the answer depends on.
//!
//! The words used throughout:
//!
//! - A **sandbox** runs an agent. A **place** is a host and port that a policy lets it reach.
//! - The **catalog** gives places their role: a **source** holds a secret, a **store** can be
//!   written and read back, a **sink** is outside, a **trusted** place passes nothing on, and
//!   a **release point** serves files that a person released for one sink. A place that is
//!   not listed is the sink `public`.
//! - The **fleet** is all of these as a graph. A **node** is a sandbox, source, store, sink or
//!   release point. An **edge** from one node to another means data can pass that way.
//! - A node is **exposed** once a secret could have reached it. It stays exposed.
//! - A **grant** asks to add edges for one node. It is **rejected** if a secret could then
//!   reach a sink, along a **route** of edges, and **unresolved** if the catalog cannot say
//!   what it reaches.
//! - The **ledger** is the history of decided changes, one **entry** each, numbered by
//!   **revision**. Its **head** is a hash of all of it.
//!
//! From the outside in, an adapter such as `openshell` turns requests of another system into
//! grants. The `decider` checks a grant against the ledger, has the `kernel`, a separate
//! program that is proved correct, decide it, and records the decision in the `ledger`.

#![cfg_attr(test, allow(clippy::string_slice, clippy::wildcard_enum_match_arm))]

pub mod catalog;
pub mod decider;
pub mod error;
pub mod export;
mod kernel;
pub mod ledger;
#[cfg(feature = "openshell")]
pub mod openshell;
mod plan;
mod yaml;

pub use error::{Error, ErrorKind};
pub use kernel::{Decision, Kernel, Outcome, PROTOCOL, ReplayAnswer, Session};
pub use plan::{Change, Edge, ExpectedNode, GrantContext, Plan};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
