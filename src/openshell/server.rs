//! Serves the interceptor to a gateway: gRPC over a Unix socket.

use super::adapter::Snapshot;
use super::interceptor::Interceptor;
use super::proto::gateway_interceptor_server::{GatewayInterceptor, GatewayInterceptorServer};
use super::proto::{
    DescribeRequest, InterceptorEvaluation, InterceptorManifest, InterceptorResult,
    ProviderProfileSnapshot, ProviderProfileSnapshotRequest,
};
use crate::error::{Error, ErrorKind};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};

struct Service(Arc<Interceptor>);

#[tonic::async_trait]
impl GatewayInterceptor for Service {
    async fn describe(
        &self,
        request: Request<DescribeRequest>,
    ) -> Result<Response<InterceptorManifest>, Status> {
        self.0.describe(request.get_ref()).map(Response::new)
    }

    /// The manifest does not offer this, so a gateway does not call it.
    async fn snapshot_provider_profiles(
        &self,
        _request: Request<ProviderProfileSnapshotRequest>,
    ) -> Result<Response<ProviderProfileSnapshot>, Status> {
        Err(Status::unimplemented("this interceptor has no profiles"))
    }

    async fn evaluate(
        &self,
        request: Request<InterceptorEvaluation>,
    ) -> Result<Response<InterceptorResult>, Status> {
        let interceptor = Arc::clone(&self.0);
        // A decision waits for the kernel and the disk, so it runs on a thread of its own.
        let deciding = tokio::task::spawn_blocking(move || interceptor.evaluate(request.get_ref()));
        match deciding.await {
            Ok(result) => result.map(Response::new).map_err(|error| status(&error)),
            Err(_) => Err(Status::internal("the decision was abandoned")),
        }
    }
}

fn status(error: &Error) -> Status {
    let code = match error.kind() {
        ErrorKind::Invalid => tonic::Code::InvalidArgument,
        ErrorKind::Unresolved => tonic::Code::FailedPrecondition,
        ErrorKind::Ledger => tonic::Code::DataLoss,
        ErrorKind::Kernel => tonic::Code::Unavailable,
    };
    Status::new(code, error.to_string())
}

/// Serves the interceptor on a Unix socket until the process is told to stop, and returns
/// what the ledger holds then. `ready` runs once the socket accepts connections.
pub fn serve(
    interceptor: Interceptor,
    socket: &Path,
    ready: impl FnOnce(),
) -> crate::error::Result<Snapshot> {
    let interceptor = Arc::new(interceptor);
    let in_socket = |error: io::Error| Error::ledger(error).context(socket.display());
    // The caller holds the lock of the state directory, so a socket that is there is left over
    // from a process that was killed.
    match fs::remove_file(socket) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(in_socket(error)),
        _ => {}
    }
    let runtime = tokio::runtime::Runtime::new().map_err(Error::ledger)?;
    let served = runtime.block_on(async {
        let listener = UnixListener::bind(socket).map_err(in_socket)?;
        // Whoever can use the socket can write to the ledger.
        fs::set_permissions(socket, fs::Permissions::from_mode(0o600)).map_err(in_socket)?;
        let mut interrupt = signal(SignalKind::interrupt()).map_err(in_socket)?;
        let mut terminate = signal(SignalKind::terminate()).map_err(in_socket)?;
        let stop = async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
        };
        ready();
        tonic::transport::Server::builder()
            .add_service(GatewayInterceptorServer::new(Service(Arc::clone(
                &interceptor,
            ))))
            .serve_with_incoming_shutdown(UnixListenerStream::new(listener), stop)
            .await
            .map_err(Error::ledger)
    });
    let _ = fs::remove_file(socket);
    served?;
    interceptor.snapshot()
}
