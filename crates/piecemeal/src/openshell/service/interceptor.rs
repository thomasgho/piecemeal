use super::operations;
use super::proto::interceptor_evaluation::Phase;
use super::proto::{
    DescribeRequest, GatewayInterceptorPhase, InterceptorBinding, InterceptorEvaluation,
    InterceptorManifest, InterceptorResult, InterceptorSelector, JsonPatch, PeerMetadata,
    ProtocolVersion, from_json, to_json,
};
use crate::catalog::PUBLIC;
use crate::decider::{Ruling, UNSAFE_FLOW};
use crate::error;
use crate::openshell::{Adapter, Caller, Mode, Snapshot, requests, responses};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::Sender;

const OPENSHELL_SERVICE: &str = "openshell.v1.OpenShell";
const CONTRACT: &str = "openshell.gateway-interceptor.contract";
const UNRESOLVED: &str = "PM002";
const REFUSED: &str = "refused by the fleet's information-flow rules";
const UNCLASSIFIED: &str = "the change cannot be classified";
const TESTED_GATEWAY: &str = "0.1.12";

#[derive(Clone, Copy)]
enum Outcome {
    Approve,
    Reject,
    Unresolved,
    Unaffected,
    Observed,
    Annotated,
    Probed,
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
    accepted_deletions: Sender<String>,
}

impl Interceptor {
    pub fn new(adapter: Adapter, trace: Option<File>, accepted_deletions: Sender<String>) -> Self {
        Self {
            adapter,
            trace: trace.map(Mutex::new),
            accepted_deletions,
        }
    }

    pub fn adapter(&self) -> &Adapter {
        &self.adapter
    }

    pub fn snapshot(&self) -> error::Result<Snapshot> {
        self.adapter.snapshot()
    }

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
            (1, None) => {
                let version = gateway.implementation_version.trim_start_matches('v');
                if version != TESTED_GATEWAY {
                    eprintln!(
                        "piecemeal: warning: the gateway is OpenShell {version:?} and this was \
                         tested with {TESTED_GATEWAY}. Operations with fields it does not know \
                         are unresolved"
                    );
                }
                Ok(self.manifest())
            }
            (1, Some(missing)) => Err(tonic::Status::failed_precondition(format!(
                "the gateway requires {missing}, which this interceptor does not offer"
            ))),
            _ => Err(tonic::Status::failed_precondition(format!(
                "the gateway speaks version {major} of the contract and this interceptor version 1"
            ))),
        }
    }

    fn manifest(&self) -> InterceptorManifest {
        let asked_about: Vec<&str> = operations::asked_about().collect();
        let only_reported = operations::REPORTED
            .iter()
            .filter(|operation| !asked_about.contains(operation));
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
                failure_policy: if is_asked_about {
                    self.adapter.mode().failure_policy().into()
                } else {
                    "fail_open".into()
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
                if let Some(revision) = requests::probed_revision(body) {
                    return self.answer_probe(revision);
                }
            }
            _ => {}
        }
        match &evaluation.phase {
            Some(Phase::Validate(_)) => self.decide(service, method, body, &evaluation.principal),
            Some(Phase::ModifyOperation(_)) if is_import => Ok(self.annotate_import(body)),
            Some(Phase::PostCommit(_)) if service == OPENSHELL_SERVICE => {
                if let Some(id) = responses::accepted_deletion(method, body) {
                    // Nobody may be listening: the gateway was not named.
                    let _ = self.accepted_deletions.send(id);
                }
                let revision = self.adapter.observe(method, body)?;
                Ok(self.allow(Outcome::Observed, revision))
            }
            Some(Phase::PostCommit(_)) => Ok(self.allow(Outcome::NotAsked, None)),
            _ if self.adapter.mode() == Mode::Advisory => Ok(self.allow(Outcome::NotAsked, None)),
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
                    Caller::Person => format!(
                        "{}. Asking again changes nothing. An operator can see where each step \
                         came from, with piecemeal explain {revision}",
                        self.explain_route(method, operation, &route)
                    ),
                    // A sandbox learns nothing about the rest of the fleet.
                    Caller::Sandbox(_) => REFUSED.into(),
                };
                let reason = format!("{UNSAFE_FLOW}: {explanation}");
                self.refuse(Outcome::Reject, Some(revision), "PERMISSION_DENIED", reason)
            }
            Ruling::Unresolved(reason) => {
                let explanation = match caller {
                    Caller::Person => reason,
                    Caller::Sandbox(_) => UNCLASSIFIED.into(),
                };
                let reason = format!("{UNRESOLVED}: {explanation}");
                self.refuse(Outcome::Unresolved, None, "FAILED_PRECONDITION", reason)
            }
        })
    }

    fn explain_route(&self, method: &str, operation: &Value, route: &[String]) -> String {
        let [source, .., last, sink] = route else {
            return REFUSED.into();
        };
        let found = self.adapter.unlisted_destinations(method, operation);
        let (node, unlisted) = found.unwrap_or_default();
        let public = if sink == PUBLIC && node == *last && !unlisted.is_empty() {
            format!(". {PUBLIC} here is {}", unlisted.join(", "))
        } else {
            String::new()
        };
        let route = self.redact_route(&node, route).join(" → ");
        format!("this would let {source} reach {sink}: {route}{public}")
    }

    fn redact_route(&self, node: &str, route: &[String]) -> Vec<String> {
        let listed = self.adapter.catalog().names();
        let workspace = node
            .split_once('/')
            .map_or(node, |(workspace, _)| workspace);
        let prefix = format!("{workspace}/");
        route
            .iter()
            .map(|node| {
                if listed.contains(node.as_str()) || node.starts_with(&prefix) {
                    node.clone()
                } else {
                    "a sandbox of another workspace".to_string()
                }
            })
            .collect()
    }

    fn answer_probe(&self, revision: usize) -> error::Result<InterceptorResult> {
        let head = self.adapter.head_at(revision)?;
        let head = head.unwrap_or_else(|| "of another ledger".to_string());
        Ok(InterceptorResult {
            allowed: false,
            reason: requests::probe_reply(revision, &head),
            status_code: "ABORTED".into(),
            ..self.allow(Outcome::Probed, None)
        })
    }

    fn annotate_import(&self, operation: &Value) -> InterceptorResult {
        let annotations = requests::import_annotations(operation).unwrap_or_default();
        InterceptorResult {
            patches: annotations
                .into_iter()
                .enumerate()
                .map(|(index, annotations)| JsonPatch {
                    op: "add".into(),
                    path: format!("/profiles/{index}/profile/annotations"),
                    value: Some(from_json(&annotations)),
                    ..Default::default()
                })
                .collect(),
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

    fn log(
        &self,
        evaluation: &InterceptorEvaluation,
        phase: &str,
        body: &Value,
        result: &error::Result<InterceptorResult>,
    ) {
        let noted = result.as_ref().map(|result| &result.log_annotations);
        let annotation = |name: &str| {
            noted
                .as_ref()
                .ok()
                .and_then(|noted| noted.get(name))
                .map_or("", String::as_str)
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
        let mut trace = trace.lock();
        if let Err(error) = writeln!(trace, "{line}") {
            eprintln!("piecemeal: cannot write the trace: {error}");
        }
    }
}

fn subject(body: &Value) -> String {
    let text = |pointer: &str| body.pointer(pointer).and_then(Value::as_str);
    let is_plain = |text: &&str| {
        !text.is_empty() && text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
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

#[cfg(test)]
mod tests {
    use super::{REFUSED, UNCLASSIFIED, UNRESOLVED, UNSAFE_FLOW};

    const SKILL: &str = include_str!("../../../../../skills/piecemeal/SKILL.md");

    #[test]
    fn skill_quotes_refusals() {
        for text in [
            format!("{UNSAFE_FLOW}: {REFUSED}"),
            format!("{UNSAFE_FLOW}: this would let"),
            "Asking again changes nothing. An operator can see where each step came from, with \
             piecemeal explain"
                .into(),
            format!("## {UNRESOLVED}: {UNCLASSIFIED}"),
        ] {
            assert!(SKILL.contains(&text), "{text}");
        }
    }

    #[test]
    fn skill_frontmatter_is_portable() {
        let rest = SKILL.strip_prefix("---\n").unwrap();
        let (frontmatter, body) = rest.split_once("\n---\n").unwrap();
        assert!(!body.trim().is_empty());
        let lines: Vec<&str> = frontmatter.lines().collect();
        assert_eq!(lines.len(), 2, "{frontmatter}");
        assert_eq!(lines[0], "name: piecemeal");

        let description = lines[1].strip_prefix("description: ").unwrap();
        assert!(!description.is_empty() && description.len() <= 1024);
        assert!(!description.contains(": "), "{description}");
        assert!(!description.contains("Read it before"), "{description}");
        for required in ["PM001", "PM002", "skills_read", "skill_view"] {
            assert!(description.contains(required), "{required}");
        }
    }
}
