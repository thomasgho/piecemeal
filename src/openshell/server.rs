//! Serves the interceptor to a gateway: gRPC over a Unix socket.

use super::adapter::Snapshot;
use super::interceptor::Interceptor;
use super::wire::{
    DescribeRequest, InterceptorEvaluation, InterceptorManifest, InterceptorResult, SERVICE,
};
use crate::error::{Error, ErrorKind, Result as PiecemealResult};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use tokio::net::{UnixListener, UnixStream as Connection};
use tokio::signal::unix::{SignalKind, signal};
use tonic::codegen::tokio_stream::Stream;
use tonic::codegen::{Body, BoxFuture, Context, Poll, StdError, http};
use tonic::server::{NamedService, UnaryService};

/// The connections a Unix socket accepts.
struct Incoming(UnixListener);

impl Stream for Incoming {
    type Item = std::io::Result<Connection>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let accepted = self.0.poll_accept(context);
        accepted.map(|result| Some(result.map(|(connection, _)| connection)))
    }
}

/// Serves the interceptor on a Unix socket until the process is told to stop. `ready` runs
/// once the socket accepts connections.
pub fn serve(
    interceptor: Interceptor,
    socket: &Path,
    ready: impl FnOnce(),
) -> PiecemealResult<Snapshot> {
    let interceptor = Arc::new(interceptor);
    let named = |error: std::io::Error| Error::ledger(format!("{}: {error}", socket.display()));
    // Whoever serves a state holds it alone, so a socket file here is left over from a run
    // that was killed.
    match fs::remove_file(socket) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(named(error)),
        _ => {}
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(Error::ledger)?;
    let served = runtime.block_on(async {
        let listener = UnixListener::bind(socket).map_err(named)?;
        // Whoever can reach the socket can ask for decisions and so write to the ledger.
        fs::set_permissions(socket, fs::Permissions::from_mode(0o600)).map_err(named)?;
        let mut interrupt = signal(SignalKind::interrupt()).map_err(named)?;
        let mut terminate = signal(SignalKind::terminate()).map_err(named)?;
        let stop = async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
        };
        ready();
        tonic::transport::Server::builder()
            .add_service(Service(Arc::clone(&interceptor)))
            .serve_with_incoming_shutdown(Incoming(listener), stop)
            .await
            .map_err(Error::ledger)
    });
    let _ = fs::remove_file(socket);
    served?;
    interceptor.snapshot()
}

struct Describe(Arc<Interceptor>);

impl UnaryService<DescribeRequest> for Describe {
    type Response = InterceptorManifest;
    type Future = BoxFuture<tonic::Response<Self::Response>, tonic::Status>;

    fn call(&mut self, request: tonic::Request<DescribeRequest>) -> Self::Future {
        let described = self.0.describe(request.get_ref());
        Box::pin(async move { described.map(tonic::Response::new) })
    }
}

struct Evaluate(Arc<Interceptor>);

impl UnaryService<InterceptorEvaluation> for Evaluate {
    type Response = InterceptorResult;
    type Future = BoxFuture<tonic::Response<Self::Response>, tonic::Status>;

    fn call(&mut self, request: tonic::Request<InterceptorEvaluation>) -> Self::Future {
        let interceptor = Arc::clone(&self.0);
        Box::pin(async move {
            // A decision runs the kernel and writes the ledger, neither of which may hold
            // up the other connections.
            let deciding =
                tokio::task::spawn_blocking(move || interceptor.evaluate(&request.into_inner()));
            match deciding.await {
                Ok(Ok(answer)) => Ok(tonic::Response::new(answer)),
                Ok(Err(error)) => Err(status(&error)),
                Err(_) => Err(tonic::Status::internal("the decision was abandoned")),
            }
        })
    }
}

/// What the gateway is told when no decision could be made, by what went wrong.
fn status(error: &Error) -> tonic::Status {
    match error.kind() {
        ErrorKind::Invalid => tonic::Status::invalid_argument(error.to_string()),
        ErrorKind::Unresolved => tonic::Status::failed_precondition(error.to_string()),
        ErrorKind::Ledger => tonic::Status::data_loss(error.to_string()),
        ErrorKind::Kernel => tonic::Status::unavailable(error.to_string()),
    }
}

/// Routes the two calls of the interceptor contract, as generated code for it would.
#[derive(Clone)]
struct Service(Arc<Interceptor>);

impl NamedService for Service {
    const NAME: &'static str = SERVICE;
}

impl<B> tonic::codegen::Service<http::Request<B>> for Service
where
    B: Body + Send + 'static,
    B::Error: Into<StdError> + Send + 'static,
{
    type Response = http::Response<tonic::body::Body>;
    type Error = std::convert::Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, _context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<B>) -> Self::Future {
        let interceptor = Arc::clone(&self.0);
        let call = request.uri().path().strip_prefix('/').and_then(|path| {
            let (service, method) = path.split_once('/')?;
            (service == SERVICE).then(|| method.to_string())
        });
        Box::pin(async move {
            Ok(match call.as_deref() {
                Some("Describe") => {
                    let mut grpc = tonic::server::Grpc::new(tonic_prost::ProstCodec::default());
                    grpc.unary(Describe(interceptor), request).await
                }
                Some("Evaluate") => {
                    let mut grpc = tonic::server::Grpc::new(tonic_prost::ProstCodec::default());
                    grpc.unary(Evaluate(interceptor), request).await
                }
                _ => {
                    let mut response = http::Response::new(tonic::body::Body::default());
                    let headers = response.headers_mut();
                    let unimplemented = tonic::Code::Unimplemented as i32;
                    headers.insert(tonic::Status::GRPC_STATUS, unimplemented.into());
                    headers.insert(
                        http::header::CONTENT_TYPE,
                        tonic::metadata::GRPC_CONTENT_TYPE,
                    );
                    response
                }
            })
        })
    }
}
