use super::interceptor::{Interceptor, Role};
use super::proto::gateway_interceptor_server::{GatewayInterceptor, GatewayInterceptorServer};
use super::proto::{
    DescribeRequest, InterceptorEvaluation, InterceptorManifest, InterceptorResult,
    ProviderProfileSnapshot, ProviderProfileSnapshotRequest,
};
use crate::error::{Error, ErrorKind};
use crate::openshell::{Adapter, OpenshellCommand, Snapshot, keep_pruning};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};

/// The gateway is asked on one socket and reports on the other: a binding that observes must fail
/// open, and each socket's manifest must match its registration exactly.
pub struct Sockets {
    pub deciding: PathBuf,
    pub observing: PathBuf,
}

impl Sockets {
    pub fn in_directory(directory: &Path) -> Self {
        Self {
            deciding: directory.join("interceptor.sock"),
            observing: directory.join("observer.sock"),
        }
    }
}

struct Service(Arc<Interceptor>, Role);

#[tonic::async_trait]
impl GatewayInterceptor for Service {
    async fn describe(
        &self,
        request: Request<DescribeRequest>,
    ) -> Result<Response<InterceptorManifest>, Status> {
        self.0
            .describe(request.get_ref(), self.1)
            .map(Response::new)
    }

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

pub fn serve(
    adapter: Adapter,
    trace: Option<File>,
    gateway: Option<OpenshellCommand>,
    sockets: &Sockets,
    ready: impl FnOnce(),
) -> crate::error::Result<Snapshot> {
    let (accepted, deletions) = mpsc::channel();
    let interceptor = Arc::new(Interceptor::new(adapter, trace, accepted));
    if let Some(gateway) = gateway {
        let interceptor = Arc::clone(&interceptor);
        std::thread::spawn(move || {
            let adapter = interceptor.adapter();
            keep_pruning(adapter, &gateway, interceptor.probes(), &deletions);
        });
    }
    let paths = [&sockets.deciding, &sockets.observing];
    for socket in paths {
        match fs::remove_file(socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(Error::ledger(error).context(socket.display()));
            }
            _ => {}
        }
    }

    let runtime = tokio::runtime::Runtime::new().map_err(Error::ledger)?;
    let served = runtime.block_on(async {
        // Before a socket exists, so that whoever sees one can stop serve: a signal tokio
        // receives before it listens for it is lost.
        let mut interrupt = signal(SignalKind::interrupt()).map_err(Error::ledger)?;
        let mut terminate = signal(SignalKind::terminate()).map_err(Error::ledger)?;
        let bind = |socket: &Path| {
            let in_socket = |error: io::Error| Error::ledger(error).context(socket.display());
            let listener = UnixListener::bind(socket).map_err(in_socket)?;
            fs::set_permissions(socket, fs::Permissions::from_mode(0o600)).map_err(in_socket)?;
            Ok::<_, Error>(UnixListenerStream::new(listener))
        };
        let (deciding, observing) = (bind(&sockets.deciding)?, bind(&sockets.observing)?);
        let stop = Arc::new(watch::channel(false).0);
        let signalled = Arc::clone(&stop);
        tokio::spawn(async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
            signalled.send_replace(true);
        });
        // Either stops both, so that one is never left serving alone.
        let serve = |incoming, role| {
            let mut stopping = stop.subscribe();
            let stop = Arc::clone(&stop);
            let service = Service(Arc::clone(&interceptor), role);
            async move {
                let served = tonic::transport::Server::builder()
                    .add_service(GatewayInterceptorServer::new(service))
                    .serve_with_incoming_shutdown(incoming, async move {
                        let _ = stopping.wait_for(|stopped| *stopped).await;
                    })
                    .await;
                stop.send_replace(true);
                served
            }
        };
        ready();
        let (deciding, observing) = tokio::join!(
            serve(deciding, Role::Deciding),
            serve(observing, Role::Observing)
        );
        deciding.and(observing).map_err(Error::ledger)
    });

    for socket in paths {
        let _ = fs::remove_file(socket);
    }
    served?;
    interceptor.snapshot()
}
