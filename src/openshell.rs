//! The adapter for NVIDIA OpenShell: its policy files, the operations its gateway asks an
//! interceptor about, and the service that answers them.

mod adapter;
pub mod interceptor;
mod names;
mod normalize;
mod policy;
mod providers;
mod prune;
mod rebase;
mod record;
mod release;
pub mod request;
pub mod routes;
pub mod wire;

pub use adapter::{Adapter, Mode};
pub use names::node;
pub use normalize::{edges, unlisted};
pub(crate) use policy::Endpoint;
pub use policy::{Failure, Policy};
pub use prune::{Gone, Openshell, prune};
pub use rebase::rebase;
pub use record::Record;
pub use release::{Release, release};
