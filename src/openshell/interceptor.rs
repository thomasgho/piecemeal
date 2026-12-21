//! The service an OpenShell gateway asks before it commits an operation.

use super::wire::{
    DescribeRequest, InterceptorBinding, InterceptorEvaluation, InterceptorManifest,
    InterceptorResult, InterceptorSelector, JsonPatch, MODIFY, POST_COMMIT, PeerMetadata, Phase,
    ProtocolVersion, SERVICE, VALIDATE, json, value,
};
use super::{Adapter, Mode};
use super::{prune, request, routes};
use crate::admission::Ruling;
use crate::catalog::PUBLIC;
use crate::error;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::net::{UnixListener, UnixStream as Connection};
use tokio::signal::unix::{SignalKind, signal};
use tonic::codegen::tokio_stream::Stream;
use tonic::codegen::{Body, BoxFuture, Context, Poll, StdError, http};
use tonic::server::{NamedService, UnaryService};

/// The service whose operations are decided.
const DECIDED: &str = "openshell.v1.OpenShell";
const CONTRACT: &str = "openshell.gateway-interceptor.contract";
/// How many profiles one import may bring: each is labelled by a patch.
const MAX_PATCHES: usize = 256;
const UNSAFE_FLOW: &str = "PM001";
const UNRESOLVED: &str = "PM002";
const PROBED: &str = "PM003";

pub struct Interceptor {
    adapter: Adapter,
    trace: Option<Mutex<File>>,
}

impl Interceptor {
    /// With a trace, every evaluation and its answer is appended to it as a line of JSON.
    pub fn new(adapter: Adapter, trace: Option<File>) -> Self {
        Self {
            adapter,
            trace: trace.map(Mutex::new),
        }
    }

    /// Notes what was asked and answered: a line for the operator, and the whole of it in
    /// the trace, where an operation that was not understood can be read.
    fn note(&self, evaluation: &InterceptorEvaluation, result: &error::Result<InterceptorResult>) {
        let (decision, detail) = match result {
            Ok(answer) => {
                let noted = &answer.log_annotations;
                let reason = noted.get("piecemeal.reason").cloned().unwrap_or_default();
                (noted["piecemeal.decision"].clone(), reason)
            }
            Err(error) => ("failed".to_string(), error.to_string()),
        };
        eprintln!("piecemeal: {} {decision} {detail}", evaluation.method);
        let Some(trace) = &self.trace else { return };
        let (phase, operation) = match &evaluation.phase {
            Some(Phase::Validate(asked)) => ("validate", asked.proposed_operation.as_ref()),
            Some(Phase::ModifyOperation(asked)) => {
                ("modify_operation", asked.proposed_operation.as_ref())
            }
            Some(Phase::PostCommit(seen)) => ("post_commit", seen.committed_response.as_ref()),
            None => ("", None),
        };
        let line = serde_json::json!({
            "service": evaluation.service,
            "method": evaluation.method,
            "principal": evaluation.principal,
            "phase": phase,
            "operation": operation.map(json),
            "decision": decision,
            "detail": detail,
            "allowed": result.as_ref().map(|answer| answer.allowed).ok(),
        });
        let mut trace = trace.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = writeln!(trace, "{line}") {
            eprintln!("piecemeal: cannot write the trace: {error}");
        }
    }

    /// A route as the caller of an operation on one sandbox may see it. The sandboxes of
    /// other workspaces are not the caller's to know of. The ledger names them, under the
    /// revision the caller is given.
    fn shown(&self, asked: &str, route: &[String]) -> Vec<String> {
        let catalog = self.adapter.gate().catalog();
        let mut listed = [catalog.sources(), catalog.nodes(), catalog.sinks()].concat();
        listed.push(PUBLIC.to_string());
        let workspace = asked
            .split_once('/')
            .map_or(asked, |(workspace, _)| workspace);
        let own = format!("{workspace}/");
        let shown = |node: &String| match listed.contains(node) || node.starts_with(&own) {
            true => node.clone(),
            false => "a sandbox of another workspace".to_string(),
        };
        route.iter().map(shown).collect()
    }

    /// The manifest, for a gateway this interceptor can serve: one that speaks the first
    /// version of the contract and needs nothing of it that is not offered.
    pub fn describe(
        &self,
        request: &DescribeRequest,
    ) -> Result<InterceptorManifest, tonic::Status> {
        let Some(gateway) = &request.gateway else {
            return Ok(self.manifest());
        };
        let major = gateway
            .protocol_version
            .as_ref()
            .map_or(1, |version| version.major);
        let unmet = (gateway.required_capabilities.iter()).find(|needed| *needed != CONTRACT);
        match (major, unmet) {
            (1, None) => Ok(self.manifest()),
            (1, Some(needed)) => Err(tonic::Status::failed_precondition(format!(
                "the gateway requires {needed}, which this interceptor does not offer"
            ))),
            _ => Err(tonic::Status::failed_precondition(format!(
                "the gateway speaks version {major} of the contract and this interceptor version 1"
            ))),
        }
    }

    pub fn manifest(&self) -> InterceptorManifest {
        let failure_policy = self.adapter.mode().failure_policy().to_string();
        // The gateway takes one binding for each operation. Its own configuration says
        // which of the phases named here each of its two registrations uses.
        let bound: Vec<&str> = routes::bound().collect();
        let mut named = bound.clone();
        for route in routes::OBSERVED {
            if !named.contains(&route) {
                named.push(route);
            }
        }
        let binding = |route: &&str| {
            let labelled = (*route == routes::LABELLED).then_some(MODIFY);
            let asked = bound.contains(route).then_some(VALIDATE);
            let told = routes::OBSERVED.contains(route).then_some(POST_COMMIT);
            InterceptorBinding {
                id: route.rsplit('/').next().unwrap_or(route).to_string(),
                selector: Some(InterceptorSelector {
                    rpc: route.to_string(),
                }),
                phases: labelled.into_iter().chain(asked).chain(told).collect(),
                // An observation alone cannot refuse what is already committed.
                failure_policy: match asked {
                    Some(_) => failure_policy.clone(),
                    None => "fail_open".into(),
                },
            }
        };
        let bindings = named.iter().map(binding).collect();
        InterceptorManifest {
            name: "piecemeal".into(),
            bindings,
            failure_policy: failure_policy.clone(),
            extension: Some(PeerMetadata {
                protocol_version: Some(ProtocolVersion { major: 1, minor: 0 }),
                implementation_name: "piecemeal".into(),
                implementation_version: env!("CARGO_PKG_VERSION").into(),
                supported_capabilities: vec![CONTRACT.into()],
                required_capabilities: Vec::new(),
            }),
        }
    }

    /// Answers one evaluation. An error means no decision could be made, which the gateway
    /// treats by its failure policy.
    pub fn evaluate(&self, evaluation: &InterceptorEvaluation) -> error::Result<InterceptorResult> {
        let (service, method) = (evaluation.service.as_str(), evaluation.method.as_str());
        if let Some(answer) = self.probed(evaluation)? {
            return Ok(answer);
        }
        let asked = match &evaluation.phase {
            Some(Phase::Validate(asked)) => asked,
            Some(Phase::PostCommit(seen)) if service == DECIDED => {
                let response = seen.committed_response.clone().unwrap_or_default();
                let revision = self.adapter.observe(method, &json(&response))?;
                return Ok(self.answer("observed", revision, None));
            }
            // A report of something else changes nothing here.
            Some(Phase::PostCommit(_)) => return Ok(self.answer("not-asked", None, None)),
            Some(Phase::ModifyOperation(asked))
                if routes::LABELLED == format!("{service}/{method}") =>
            {
                let operation = asked.proposed_operation.clone().unwrap_or_default();
                return Ok(self.labelled(&json(&operation)));
            }
            // No other phase is bound. A gateway that asks in one all the same is not
            // answered while enforcing, so that its failure policy applies.
            _ if self.adapter.mode() == Mode::Enforcing => {
                return error::invalid("this phase of the operation is not answered");
            }
            _ => return Ok(self.answer("not-asked", None, None)),
        };
        // A sandbox that asks is known by the id the gateway gave it. Whoever is not known to
        // be a person, such as a supervisor, is taken for a sandbox, without an id for none.
        let principal = &evaluation.principal;
        let kind = principal.get("kind").map_or("", String::as_str);
        let by_sandbox = !["user", "operator"].contains(&kind);
        let id = principal.get("sandbox_id").map_or("", String::as_str);
        let asking = by_sandbox.then_some(id);
        let ruling = match routes::unresolved(service, method) {
            Some(reason) => Ruling::Unresolved(reason.to_string()),
            None if service == DECIDED => {
                let operation = asked.proposed_operation.clone().unwrap_or_default();
                self.adapter.decide(method, &json(&operation), asking)?
            }
            None => Ruling::Unresolved(format!("{service} is not a service this version decides")),
        };
        // A sandbox asking about itself learns that it was refused, not what else exists.
        let detailed = !by_sandbox;
        Ok(match ruling {
            Ruling::Unaffected => self.answer("unaffected", None, None),
            Ruling::Approved { revision, .. } => self.answer("approve", Some(revision), None),
            Ruling::Rejected { revision, route } => {
                let reason = match (detailed, route.as_slice()) {
                    (true, [source, .., last, sink]) => {
                        // Where the sandbox asked about is the one that reaches public,
                        // the caller is told which of its destinations nobody listed.
                        let operation = asked.proposed_operation.clone().unwrap_or_default();
                        let (asked, hosts) = (self.adapter)
                            .unlisted(method, &json(&operation))
                            .unwrap_or_default();
                        let public = match sink == PUBLIC && asked == *last {
                            true => format!(". {PUBLIC} here is {}", hosts.join(", ")),
                            false => String::new(),
                        };
                        let route = self.shown(&asked, &route).join(" → ");
                        format!(
                            "{UNSAFE_FLOW}: this would let {source} reach {sink}: {route}{public}"
                        )
                    }
                    _ => format!("{UNSAFE_FLOW}: refused by the fleet's information-flow rules"),
                };
                self.answer(
                    "reject",
                    Some(revision),
                    Some(("PERMISSION_DENIED", reason)),
                )
            }
            Ruling::Unresolved(reason) => {
                let reason = match detailed {
                    true => format!("{UNRESOLVED}: {reason}"),
                    false => format!("{UNRESOLVED}: the change cannot be classified"),
                };
                self.answer("unresolved", None, Some(("FAILED_PRECONDITION", reason)))
            }
        })
    }

    /// Answers a probe, which asks whether this interceptor is the one of a ledger. It is
    /// refused in either mode, as the gateway itself would refuse it.
    fn probed(
        &self,
        evaluation: &InterceptorEvaluation,
    ) -> error::Result<Option<InterceptorResult>> {
        let operation = match &evaluation.phase {
            Some(Phase::ModifyOperation(asked)) => &asked.proposed_operation,
            Some(Phase::Validate(asked)) => &asked.proposed_operation,
            _ => return Ok(None),
        };
        let route = format!("{}/{}", evaluation.service, evaluation.method);
        let operation = operation.as_ref().filter(|_| route == routes::LABELLED);
        let Some(revision) = operation.and_then(|operation| prune::probed(&json(operation))) else {
            return Ok(None);
        };
        let head = self.adapter.head_at(revision)?;
        let head = head.unwrap_or_else(|| "of another ledger".to_string());
        Ok(Some(InterceptorResult {
            allowed: false,
            reason: format!("{PROBED}: {}", prune::answer(revision, &head)),
            status_code: "ABORTED".into(),
            ..self.answer("probed", None, None)
        }))
    }

    /// Has an import name the profiles it is of. The gateway reports it back.
    fn labelled(&self, operation: &serde_json::Value) -> InterceptorResult {
        let labels = request::labels(operation).unwrap_or_default();
        let patch = |(index, annotations): (usize, serde_json::Value)| JsonPatch {
            op: "add".into(),
            path: format!("/profiles/{index}/profile/annotations"),
            value: Some(value(&annotations)),
        };
        InterceptorResult {
            patches: labels.into_iter().enumerate().map(patch).collect(),
            ..self.answer("labelled", None, None)
        }
    }

    fn answer(
        &self,
        decision: &str,
        revision: Option<usize>,
        refusal: Option<(&str, String)>,
    ) -> InterceptorResult {
        let mut log_annotations = BTreeMap::from([
            ("piecemeal.decision".to_string(), decision.to_string()),
            (
                "piecemeal.mode".to_string(),
                self.adapter.mode().name().to_string(),
            ),
        ]);
        if let Some(revision) = revision {
            log_annotations.insert("piecemeal.revision".into(), revision.to_string());
        }
        let (status_code, reason) = refusal.unwrap_or_default();
        let allowed = reason.is_empty() || self.adapter.mode() == Mode::Advisory;
        if !reason.is_empty() {
            log_annotations.insert("piecemeal.reason".into(), reason.clone());
        }
        InterceptorResult {
            allowed,
            // The gateway shows these to the caller only with a denial.
            reason: if allowed { String::new() } else { reason },
            status_code: if allowed {
                String::new()
            } else {
                status_code.to_string()
            },
            patches: Vec::new(),
            log_annotations,
        }
    }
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
            let deciding = tokio::task::spawn_blocking(move || {
                let evaluation = request.into_inner();
                let result = interceptor.evaluate(&evaluation);
                interceptor.note(&evaluation, &result);
                result
            });
            match deciding.await {
                Ok(Ok(answer)) => Ok(tonic::Response::new(answer)),
                Ok(Err(error)) => Err(status(&error)),
                Err(_) => Err(tonic::Status::internal("the decision was abandoned")),
            }
        })
    }
}

/// What the gateway is told when no decision could be made, by what went wrong.
fn status(error: &error::Error) -> tonic::Status {
    match error.kind() {
        error::Kind::Invalid => tonic::Status::invalid_argument(error.to_string()),
        error::Kind::Unresolved => tonic::Status::failed_precondition(error.to_string()),
        error::Kind::Ledger => tonic::Status::data_loss(error.to_string()),
        error::Kind::Kernel => tonic::Status::unavailable(error.to_string()),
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

/// What an operator adds to the gateway's configuration: one registration to be asked
/// before an operation is committed, and one to be told once it is. The gateway takes one
/// failure policy for each, and being told cannot be allowed to fail an operation.
pub fn registration(socket: &Path, mode: Mode) -> String {
    let service = |name: &str, failure_policy: &str| {
        format!(
            "[[openshell.gateway.interceptors]]\n\
             name = \"{name}\"\n\
             grpc_endpoint = \"unix://{}\"\n\
             failure_policy = \"{failure_policy}\"\n\
             binding_policy = \"allowlist\"\n\
             max_patches = {MAX_PATCHES}\n\
             timeout = \"2s\"\n",
            socket.display()
        )
    };
    let binding = |route: &str, phases: &str| {
        format!(
            "\n[[openshell.gateway.interceptors.bindings]]\n\
             rpc = \"{route}\"\n\
             phases = [{phases}]\n"
        )
    };
    let asked: String = routes::bound()
        .map(|route| match route == routes::LABELLED {
            true => binding(route, "\"modify_operation\", \"validate\""),
            false => binding(route, "\"validate\""),
        })
        .collect();
    let told: String = routes::OBSERVED
        .map(|route| binding(route, "\"post_commit\""))
        .concat();
    let asking = service("piecemeal", mode.failure_policy());
    let observing = service("piecemeal-observer", "fail_open");
    format!("{asking}{asked}\n{observing}{told}")
}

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
pub fn serve(interceptor: Interceptor, socket: &Path, ready: impl FnOnce()) -> error::Result<()> {
    let named =
        |error: std::io::Error| error::Error::ledger(format!("{}: {error}", socket.display()));
    // Whoever serves a state holds it alone, so a socket file here is left over from a run
    // that was killed.
    match fs::remove_file(socket) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(named(error)),
        _ => {}
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(error::Error::ledger)?;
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
            .add_service(Service(Arc::new(interceptor)))
            .serve_with_incoming_shutdown(Incoming(listener), stop)
            .await
            .map_err(error::Error::ledger)
    });
    let _ = fs::remove_file(socket);
    served
}

#[cfg(test)]
mod tests {
    use super::{Mode, registration};
    use std::path::Path;

    /// The example an operator can copy is what `serve` prints.
    #[test]
    fn the_example_registration_is_the_one_printed() {
        let example = include_str!("../../integrations/openshell/v0.1.12/gateway.toml");
        let socket = Path::new("/var/lib/piecemeal/interceptor.sock");
        assert_eq!(registration(socket, Mode::Enforcing), example);
    }
}
