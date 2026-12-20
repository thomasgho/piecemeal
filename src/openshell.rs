//! The adapter for NVIDIA OpenShell: its policy files, the operations its gateway asks an
//! interceptor about, and the service that answers them.

mod adapter;
pub mod interceptor;
mod normalize;
mod policy;
mod rebase;
pub mod request;
pub mod routes;
mod sandboxes;
pub mod wire;

pub use adapter::{Adapter, Mode, follow_rebase};
pub use normalize::{edges, unlisted};
pub(crate) use policy::Endpoint;
pub use policy::{Failure, Policy};
pub use rebase::rebase;
