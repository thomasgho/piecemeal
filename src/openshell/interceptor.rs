//! Answers what an OpenShell gateway asks its interceptor about an operation.
//!
//! The gateway asks in up to three phases: `modify_operation`, in which the interceptor may
//! change the operation, `validate`, in which it may refuse it, and `post_commit`, in which
//! it is told the response after the operation was carried out.

use super::proto::interceptor_evaluation::Phase;
use super::proto::{
    DescribeRequest, GatewayInterceptorPhase, InterceptorBinding, InterceptorEvaluation,
    InterceptorManifest, InterceptorResult, InterceptorSelector, JsonPatch, PeerMetadata,
    ProtocolVersion, from_json, to_json,
};
use super::{Adapter, Caller, Mode, Snapshot, operations, prune, requests};
use crate::catalog::PUBLIC;
use crate::decider::{Ruling, UNSAFE_FLOW};
use crate::error;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, PoisonError};

/// The only gRPC service with operations this version decides.
const OPENSHELL_SERVICE: &str = "openshell.v1.OpenShell";
const CONTRACT: &str = "openshell.gateway-interceptor.contract";
/// The code of a refusal because the operation cannot be decided.
const UNRESOLVED: &str = "PM002";

/// What was done with an evaluation, as the log, the trace and the gateway's log name it.
#[derive(Clone, Copy)]
enum Outcome {
    Approve,
    Reject,
    Unresolved,
    /// Nothing the ledger does not hold already.
    Unaffected,
    /// A report of the gateway was read.
    Observed,
    /// The profiles of an import were annotated.
    Annotated,
    /// A probe of `piecemeal prune` was answered.
    Probed,
    /// The gateway asked about something the manifest does not ask for.
    NotAsked,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::Unresolved => "unresolved",
            Self::Unaffected => "unaffected",
            Self::Observed => "observed",
            Self::Annotated => "annotated",
            Self::Probed => "probed",
            Self::NotAsked => "not-asked",
        }
    }
}

pub struct Interceptor {
    adapter: Adapter,
    trace: Option<Mutex<File>>,
}

impl Interceptor {
    /// If there is a trace file, every evaluation and its answer is added to it as a line of
    /// JSON.
    pub fn new(adapter: Adapter, trace: Option<File>) -> Self {
        Self {
            adapter,
            trace: trace.map(Mutex::new),
        }
    }

    pub fn snapshot(&self) -> error::Result<Snapshot> {
        self.adapter.snapshot()
    }

    /// The manifest, if the gateway speaks version 1 of the contract and requires nothing that
    /// is not offered.
    pub fn describe(
        &self,
        request: &DescribeRequest,
    ) -> Result<InterceptorManifest, tonic::Status> {
        let Some(gateway) = &request.gateway else {
            return Ok(self.manifest());
        };
        let version = gateway.protocol_version.as_ref();
        let major = version.map_or(1, |version| version.major);
        let mut required = gateway.required_capabilities.iter();
        match (major, required.find(|required| *required != CONTRACT)) {
            (1, None) => Ok(self.manifest()),
            (1, Some(missing)) => Err(tonic::Status::failed_precondition(format!(
                "the gateway requires {missing}, which this interceptor does not offer"
            ))),
            _ => Err(tonic::Status::failed_precondition(format!(
                "the gateway speaks version {major} of the contract and this interceptor version 1"
            ))),
        }
    }

    /// Which operations to ask about, and in which phases.
    fn manifest(&self) -> InterceptorManifest {
        let asked_about: Vec<&str> = operations::asked_about().collect();
        let only_reported = operations::REPORTED
            .iter()
            .filter(|operation| !asked_about.contains(operation));
        // The gateway takes one binding for an operation, with all of its phases. Its own
        // configuration says which of them each of the two registrations uses.
        let binding = |operation: &&str| {
            let is_asked_about = asked_about.contains(operation);
            let modify = (*operation == operations::IMPORT_PROFILES)
                .then_some(GatewayInterceptorPhase::ModifyOperation);
            let validate = is_asked_about.then_some(GatewayInterceptorPhase::Validate);
            let post_commit = operations::REPORTED
                .contains(operation)
                .then_some(GatewayInterceptorPhase::PostCommit);
            InterceptorBinding {
                id: operation
                    .rsplit('/')
                    .next()
                    .unwrap_or(operation)
                    .to_string(),
                selector: Some(InterceptorSelector {
                    rpc: operation.to_string(),
                    ..Default::default()
                }),
                phases: [modify, validate, post_commit]
                    .into_iter()
                    .flatten()
                    .map(i32::from)
                    .collect(),
                failure_policy: match is_asked_about {
                    true => self.adapter.mode().failure_policy().into(),
                    // A report comes too late to refuse anything.
                    false => "fail_open".into(),
                },
            }
        };
        InterceptorManifest {
            name: "piecemeal".into(),
            bindings: asked_about
                .iter()
                .chain(only_reported)
                .map(binding)
                .collect(),
            failure_policy: self.adapter.mode().failure_policy().into(),
            extension: Some(PeerMetadata {
                protocol_version: Some(ProtocolVersion { major: 1, minor: 0 }),
                implementation_name: "piecemeal".into(),
                implementation_version: env!("CARGO_PKG_VERSION").into(),
                supported_capabilities: vec![CONTRACT.into()],
                required_capabilities: Vec::new(),
            }),
            ..Default::default()
        }
    }

    /// Answers one evaluation, and logs it. An error means that no decision could be made. The
    /// gateway then goes by the failure policy.
    pub fn evaluate(&self, evaluation: &InterceptorEvaluation) -> error::Result<InterceptorResult> {
        let (phase, body) = match &evaluation.phase {
            Some(Phase::ModifyOperation(phase)) => {
                ("modify_operation", phase.proposed_operation.as_ref())
            }
            Some(Phase::Validate(phase)) => ("validate", phase.proposed_operation.as_ref()),
            Some(Phase::PostCommit(phase)) => ("post_commit", phase.committed_response.as_ref()),
            None => ("", None),
        };
        let body = body.map_or_else(|| serde_json::json!({}), to_json);
        let result = self.answer(evaluation, &body);
        self.log(evaluation, phase, &body, &result);
        result
    }

    fn answer(
        &self,
        evaluation: &InterceptorEvaluation,
        body: &Value,
    ) -> error::Result<InterceptorResult> {
        let (service, method) = (evaluation.service.as_str(), evaluation.method.as_str());
        let is_import = format!("{service}/{method}") == operations::IMPORT_PROFILES;
        match &evaluation.phase {
            Some(Phase::ModifyOperation(_) | Phase::Validate(_)) if is_import => {
                if let Some(revision) = prune::probed_revision(body) {
                    return self.answer_probe(revision);
                }
            }
            _ => {}
        }
        match &evaluation.phase {
            Some(Phase::Validate(_)) => self.decide(service, method, body, &evaluation.principal),
            Some(Phase::ModifyOperation(_)) if is_import => Ok(self.annotate_import(body)),
            Some(Phase::PostCommit(_)) if service == OPENSHELL_SERVICE => {
                let revision = self.adapter.observe(method, body)?;
                Ok(self.allow(Outcome::Observed, revision))
            }
            Some(Phase::PostCommit(_)) => Ok(self.allow(Outcome::NotAsked, None)),
            _ if self.adapter.mode() == Mode::Advisory => Ok(self.allow(Outcome::NotAsked, None)),
            // An error, so that a gateway that expects a decision here does not go on.
            _ => error::invalid("this interceptor does not answer in this phase"),
        }
    }

    fn decide(
        &self,
        service: &str,
        method: &str,
        operation: &Value,
        principal: &BTreeMap<String, String>,
    ) -> error::Result<InterceptorResult> {
        let field = |name: &str| principal.get(name).map_or("", String::as_str);
        let caller = match field("kind") {
            "user" | "operator" => Caller::Person,
            _ => Caller::Sandbox(field("sandbox_id")),
        };
        let ruling = if let Some(reason) = operations::never_approved(service, method) {
            Ruling::Unresolved(reason.to_string())
        } else if service == OPENSHELL_SERVICE {
            self.adapter.decide(method, operation, caller)?
        } else {
            Ruling::Unresolved(format!("{service} is not a service this version decides"))
        };
        Ok(match ruling {
            Ruling::Unaffected => self.allow(Outcome::Unaffected, None),
            Ruling::Approved { revision, .. } => self.allow(Outcome::Approve, Some(revision)),
            Ruling::Rejected { revision, route } => {
                let explanation = match caller {
                    Caller::Person => self.explain_route(method, operation, &route),
                    // A sandbox is not told what else there is.
                    Caller::Sandbox(_) => "refused by the fleet's information-flow rules".into(),
                };
                let reason = format!("{UNSAFE_FLOW}: {explanation}");
                self.refuse(Outcome::Reject, Some(revision), "PERMISSION_DENIED", reason)
            }
            Ruling::Unresolved(reason) => {
                let explanation = match caller {
                    Caller::Person => reason,
                    Caller::Sandbox(_) => "the change cannot be classified".into(),
                };
                let reason = format!("{UNRESOLVED}: {explanation}");
                self.refuse(Outcome::Unresolved, None, "FAILED_PRECONDITION", reason)
            }
        })
    }

    /// Why an operation is rejected, for the person who asked for it.
    fn explain_route(&self, method: &str, operation: &Value, route: &[String]) -> String {
        let [source, .., last, sink] = route else {
            return "refused by the fleet's information-flow rules".into();
        };
        let found = self.adapter.unlisted_destinations(method, operation);
        let (node, unlisted) = found.unwrap_or_default();
        // If the sandbox itself reaches `public`, say by which of its destinations.
        let public = match sink == PUBLIC && node == *last {
            true => format!(". {PUBLIC} here is {}", unlisted.join(", ")),
            false => String::new(),
        };
        let route = self.redact_route(&node, route).join(" → ");
        format!("this would let {source} reach {sink}: {route}{public}")
    }

    /// The route without the names of sandboxes in other workspaces than that of `node`, which
    /// the caller may not know about. The ledger has them, at the revision the caller is told.
    fn redact_route(&self, node: &str, route: &[String]) -> Vec<String> {
        let catalog = self.adapter.catalog();
        let listed = [catalog.sources(), catalog.nodes(), catalog.sinks()].concat();
        let workspace = node
            .split_once('/')
            .map_or(node, |(workspace, _)| workspace);
        let prefix = format!("{workspace}/");
        let redact = |node: &String| {
            let may_be_named = listed.contains(node) || node == PUBLIC || node.starts_with(&prefix);
            match may_be_named {
                true => node.clone(),
                false => "a sandbox of another workspace".to_string(),
            }
        };
        route.iter().map(redact).collect()
    }

    /// Refused in either mode. The gateway would refuse a probe itself, since the profile's id
    /// is not valid.
    fn answer_probe(&self, revision: usize) -> error::Result<InterceptorResult> {
        let head = self.adapter.head_at(revision)?;
        let head = head.unwrap_or_else(|| "of another ledger".to_string());
        Ok(InterceptorResult {
            allowed: false,
            reason: prune::probe_reply(revision, &head),
            status_code: "ABORTED".into(),
            ..self.allow(Outcome::Probed, None)
        })
    }

    fn annotate_import(&self, operation: &Value) -> InterceptorResult {
        let annotations = requests::import_annotations(operation).unwrap_or_default();
        let patch = |(index, annotations): (usize, Value)| JsonPatch {
            op: "add".into(),
            path: format!("/profiles/{index}/profile/annotations"),
            value: Some(from_json(&annotations)),
            ..Default::default()
        };
        InterceptorResult {
            patches: annotations.into_iter().enumerate().map(patch).collect(),
            ..self.allow(Outcome::Annotated, None)
        }
    }

    fn allow(&self, outcome: Outcome, revision: Option<usize>) -> InterceptorResult {
        let mode = self.adapter.mode().name();
        let mut log_annotations = BTreeMap::from([
            ("piecemeal.decision".to_string(), outcome.name().to_string()),
            ("piecemeal.mode".to_string(), mode.to_string()),
        ]);
        if let Some(revision) = revision {
            log_annotations.insert("piecemeal.revision".into(), revision.to_string());
        }
        InterceptorResult {
            allowed: true,
            reason: String::new(),
            status_code: String::new(),
            patches: Vec::new(),
            log_annotations,
        }
    }

    /// Refuses an operation. In advisory mode it is allowed, and only the logs say why it
    /// would have been refused.
    fn refuse(
        &self,
        outcome: Outcome,
        revision: Option<usize>,
        status_code: &str,
        reason: String,
    ) -> InterceptorResult {
        let mut result = self.allow(outcome, revision);
        result
            .log_annotations
            .insert("piecemeal.reason".into(), reason.clone());
        if self.adapter.mode() == Mode::Enforcing {
            result.allowed = false;
            result.status_code = status_code.to_string();
            result.reason = reason;
        }
        result
    }

    /// Prints a line for the operator and adds the whole evaluation to the trace.
    fn log(
        &self,
        evaluation: &InterceptorEvaluation,
        phase: &str,
        body: &Value,
        result: &error::Result<InterceptorResult>,
    ) {
        let noted = result.as_ref().map(|result| &result.log_annotations);
        let annotation = |name: &str| {
            let found = noted.as_ref().ok().and_then(|noted| noted.get(name));
            found.map_or("", String::as_str)
        };
        let error = result.as_ref().err().map(ToString::to_string);
        let decision = match error {
            Some(_) => "failed",
            None => annotation("piecemeal.decision"),
        };
        let reason = error.as_deref().unwrap_or(annotation("piecemeal.reason"));
        let revision = match annotation("piecemeal.revision") {
            "" => String::new(),
            revision => format!("revision {revision}"),
        };
        let parts = [
            "piecemeal:",
            &evaluation.method,
            decision,
            &subject(body),
            &revision,
            reason,
        ];
        let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        eprintln!("{}", parts.join(" "));

        let Some(trace) = &self.trace else { return };
        let line = serde_json::json!({
            "service": evaluation.service,
            "method": evaluation.method,
            "principal": evaluation.principal,
            "phase": phase,
            "operation": body,
            "decision": decision,
            "detail": reason,
            "allowed": result.as_ref().map(|result| result.allowed).ok(),
        });
        let mut trace = trace.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = writeln!(trace, "{line}") {
            eprintln!("piecemeal: cannot write the trace: {error}");
        }
    }
}

/// `WORKSPACE/NAME` of the sandbox a request or response is about, for the log. Empty if it
/// does not name one plainly.
fn subject(body: &Value) -> String {
    let text = |pointer: &str| body.pointer(pointer).and_then(Value::as_str);
    let is_plain = |text: &&str| {
        let is_allowed = |c: u8| c.is_ascii_alphanumeric() || c == b'-';
        !text.is_empty() && text.bytes().all(is_allowed)
    };
    let candidates = [
        ("/workspaceScope/workspace", "/sandbox"),
        ("/workspaceScope/workspace", "/name"),
        ("/sandbox/metadata/workspace", "/sandbox/metadata/name"),
    ];
    let found = candidates.into_iter().find_map(|(workspace, name)| {
        let workspace = text(workspace).filter(is_plain)?;
        let name = text(name).filter(is_plain)?;
        Some(format!("{workspace}/{name}"))
    });
    found.unwrap_or_default()
}
