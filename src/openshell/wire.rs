//! The gateway interceptor contract of OpenShell v0.1.12, from its
//! `proto/gateway_interceptor.proto` and `proto/extension.proto`, written out by hand so
//! that a build needs no protobuf compiler. Field numbers are upstream's. Messages and
//! fields this adapter does not use are left out, which protobuf reads as unset.

use prost_types::value::Kind;
use std::collections::BTreeMap;

pub const SERVICE: &str = "openshell.gateway_interceptor.v1.GatewayInterceptor";
/// `GATEWAY_INTERCEPTOR_PHASE_VALIDATE`.
pub const VALIDATE: i32 = 3;
/// `GATEWAY_INTERCEPTOR_PHASE_POST_COMMIT`.
pub const POST_COMMIT: i32 = 4;

#[derive(Clone, PartialEq, prost::Message)]
pub struct ProtocolVersion {
    #[prost(uint32, tag = "1")]
    pub major: u32,
    #[prost(uint32, tag = "2")]
    pub minor: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PeerMetadata {
    #[prost(message, optional, tag = "1")]
    pub protocol_version: Option<ProtocolVersion>,
    #[prost(string, tag = "2")]
    pub implementation_name: String,
    #[prost(string, tag = "3")]
    pub implementation_version: String,
    #[prost(string, repeated, tag = "4")]
    pub supported_capabilities: Vec<String>,
    #[prost(string, repeated, tag = "5")]
    pub required_capabilities: Vec<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct DescribeRequest {
    #[prost(message, optional, tag = "1")]
    pub gateway: Option<PeerMetadata>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct InterceptorEvaluation {
    #[prost(string, tag = "1")]
    pub interceptor_name: String,
    #[prost(string, tag = "2")]
    pub binding_id: String,
    #[prost(string, tag = "3")]
    pub service: String,
    #[prost(string, tag = "4")]
    pub method: String,
    #[prost(btree_map = "string, string", tag = "5")]
    pub principal: BTreeMap<String, String>,
    #[prost(oneof = "Phase", tags = "6, 7, 8")]
    pub phase: Option<Phase>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum Phase {
    #[prost(message, tag = "6")]
    ModifyOperation(ModifyOperationEvaluation),
    #[prost(message, tag = "7")]
    Validate(ValidateEvaluation),
    #[prost(message, tag = "8")]
    PostCommit(PostCommitEvaluation),
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ModifyOperationEvaluation {
    #[prost(message, optional, tag = "1")]
    pub proposed_operation: Option<prost_types::Struct>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ValidateEvaluation {
    #[prost(message, optional, tag = "1")]
    pub proposed_operation: Option<prost_types::Struct>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PostCommitEvaluation {
    #[prost(message, optional, tag = "1")]
    pub committed_response: Option<prost_types::Struct>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct InterceptorResult {
    #[prost(bool, tag = "1")]
    pub allowed: bool,
    #[prost(string, tag = "2")]
    pub reason: String,
    #[prost(string, tag = "3")]
    pub status_code: String,
    #[prost(btree_map = "string, string", tag = "5")]
    pub log_annotations: BTreeMap<String, String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct InterceptorManifest {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(message, repeated, tag = "2")]
    pub bindings: Vec<InterceptorBinding>,
    #[prost(string, tag = "3")]
    pub failure_policy: String,
    #[prost(message, optional, tag = "6")]
    pub extension: Option<PeerMetadata>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct InterceptorBinding {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(message, optional, tag = "2")]
    pub selector: Option<InterceptorSelector>,
    /// `GatewayInterceptorPhase` values.
    #[prost(int32, repeated, tag = "3")]
    pub phases: Vec<i32>,
    #[prost(string, tag = "4")]
    pub failure_policy: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct InterceptorSelector {
    #[prost(string, tag = "1")]
    pub rpc: String,
}

/// An operation as JSON. A number that JSON cannot hold becomes null, which no field reads
/// as a value.
pub fn json(operation: &prost_types::Struct) -> serde_json::Value {
    fn value(field: &prost_types::Value) -> serde_json::Value {
        match &field.kind {
            None | Some(Kind::NullValue(_)) => serde_json::Value::Null,
            Some(Kind::NumberValue(number)) => serde_json::Number::from_f64(*number)
                .map_or(serde_json::Value::Null, serde_json::Value::Number),
            Some(Kind::StringValue(text)) => serde_json::Value::String(text.clone()),
            Some(Kind::BoolValue(flag)) => serde_json::Value::Bool(*flag),
            Some(Kind::StructValue(fields)) => json(fields),
            Some(Kind::ListValue(list)) => list.values.iter().map(value).collect(),
        }
    }
    let fields = operation.fields.iter();
    serde_json::Value::Object(
        fields
            .map(|(name, field)| (name.clone(), value(field)))
            .collect(),
    )
}
