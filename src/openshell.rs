//! The adapter for NVIDIA OpenShell.
//!
//! An OpenShell gateway creates sandboxes for agents and enforces a network policy on each.
//! It asks an interceptor before it carries out an operation. From the outside in:
//!
//! - `server`, `proto`, `registration`: the gRPC service and the gateway's configuration for it
//! - `interceptor`: which question of the gateway gets which answer
//! - `operations`: the list of operations, and which of them are decided
//! - `requests`, `reports`, `policy`: reading what the gateway sends, and policy files
//! - `adapter`: decides an operation, with the `state` the ledger's entries add up to
//! - `reachability`: the edges a policy gives a sandbox under a catalog
//! - `events`: what the ledger holds about each entry
//! - `prune`, `rebase`, `release`: what an operator does beside the gateway

mod adapter;
mod events;
mod interceptor;
mod operations;
mod policy;
pub mod proto;
mod providers;
mod prune;
mod reachability;
mod rebase;
mod registration;
mod release;
mod reports;
mod requests;
mod server;
mod state;

pub use adapter::{Adapter, Caller, Mode, Snapshot};
pub use events::{Basis, Event, places};
pub use interceptor::Interceptor;
pub(crate) use policy::Endpoint;
pub use policy::Policy;
pub use prune::{DeletedSandbox, OpenshellCommand, PruneReport, prune};
pub use reachability::{edges, unlisted_destinations};
pub use rebase::rebase;
pub use registration::registration;
pub use release::{Release, release};
pub use requests::import_annotations;
pub use server::serve;
pub use state::{NameUse, current_node};
