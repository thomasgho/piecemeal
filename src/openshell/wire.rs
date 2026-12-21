//! The gateway interceptor contract of OpenShell v0.1.12, written out by hand so that a
//! build needs no protobuf compiler. Upstream's `gateway_interceptor.proto` and
//! `extension.proto` are pinned in `integrations/openshell`, and a test holds every field
//! here to its number there. Messages and fields this adapter does not use are left out,
//! which protobuf reads as unset.

use prost_types::value::Kind;
use std::collections::BTreeMap;

pub const SERVICE: &str = "openshell.gateway_interceptor.v1.GatewayInterceptor";
/// `GATEWAY_INTERCEPTOR_PHASE_MODIFY_OPERATION`.
pub const MODIFY: i32 = 2;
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
    #[prost(message, repeated, tag = "4")]
    pub patches: Vec<JsonPatch>,
    #[prost(btree_map = "string, string", tag = "5")]
    pub log_annotations: BTreeMap<String, String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct JsonPatch {
    #[prost(string, tag = "1")]
    pub op: String,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(message, optional, tag = "3")]
    pub value: Option<prost_types::Value>,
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

/// A JSON value as protobuf carries one.
pub fn value(json: &serde_json::Value) -> prost_types::Value {
    use serde_json::Value as Json;
    let kind = match json {
        Json::Null => Kind::NullValue(0),
        Json::Bool(flag) => Kind::BoolValue(*flag),
        Json::Number(number) => Kind::NumberValue(number.as_f64().unwrap_or_default()),
        Json::String(text) => Kind::StringValue(text.clone()),
        Json::Array(items) => Kind::ListValue(prost_types::ListValue {
            values: items.iter().map(value).collect(),
        }),
        Json::Object(fields) => Kind::StructValue(prost_types::Struct {
            fields: fields
                .iter()
                .map(|(name, field)| (name.clone(), value(field)))
                .collect(),
        }),
    };
    prost_types::Value { kind: Some(kind) }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    const PINNED: [&str; 2] = [
        include_str!("../../integrations/openshell/v0.1.12/proto/gateway_interceptor.proto"),
        include_str!("../../integrations/openshell/v0.1.12/proto/extension.proto"),
    ];

    /// The number of every field and enum value upstream declares, by `Message.field`.
    fn pinned() -> BTreeMap<String, u32> {
        let mut numbers = BTreeMap::new();
        for proto in PINNED {
            let mut owner = String::new();
            for line in proto.lines().map(str::trim) {
                let words: Vec<&str> = line.split_whitespace().collect();
                match words.as_slice() {
                    ["message" | "enum", name, "{"] => owner = name.to_string(),
                    // A field or an enum value: its name, an equals sign and its number.
                    [.., name, "=", number] => {
                        if let Ok(number) = number.trim_end_matches(';').parse() {
                            numbers.insert(format!("{owner}.{name}"), number);
                        }
                    }
                    _ => {}
                }
            }
        }
        numbers
    }

    fn snake(name: &str) -> String {
        let mut snake = String::new();
        for letter in name.chars() {
            if letter.is_uppercase() && !snake.is_empty() {
                snake.push('_');
            }
            snake.extend(letter.to_lowercase());
        }
        snake
    }

    /// The number of every field this file declares, read from its own text.
    fn declared() -> Vec<(String, u32)> {
        let source = include_str!("wire.rs");
        let (mut owner, mut tag, mut declared) = (String::new(), None, Vec::new());
        for line in source.lines().map(str::trim) {
            if line == "#[cfg(test)]" {
                break;
            }
            if let Some(name) = line.strip_prefix("pub struct ") {
                owner = name.trim_end_matches(" {").to_string();
            } else if line.starts_with("pub enum Phase") {
                // The alternatives of the `phase` field are fields of the evaluation.
                owner = "InterceptorEvaluation".into();
            } else if let Some((_, rest)) = line.split_once("tag = \"") {
                tag = rest
                    .split('"')
                    .next()
                    .and_then(|number| number.parse().ok());
            } else if let Some(number) = tag.take() {
                let name = line.trim_start_matches("pub ");
                let name = name.split([':', '(']).next().unwrap();
                declared.push((format!("{owner}.{}", snake(name)), number));
            }
        }
        declared
    }

    #[test]
    fn every_field_has_the_number_upstream_gives_it() {
        let pinned = pinned();
        let declared = declared();
        assert!(declared.len() > 25, "{declared:?}");
        for (field, number) in declared {
            assert_eq!(pinned.get(&field), Some(&number), "{field}");
        }
        let phase = |name: &str| pinned[&format!("GatewayInterceptorPhase.{name}")] as i32;
        assert_eq!(
            phase("GATEWAY_INTERCEPTOR_PHASE_MODIFY_OPERATION"),
            super::MODIFY
        );
        assert_eq!(phase("GATEWAY_INTERCEPTOR_PHASE_VALIDATE"), super::VALIDATE);
        assert_eq!(
            phase("GATEWAY_INTERCEPTOR_PHASE_POST_COMMIT"),
            super::POST_COMMIT
        );
        assert_eq!(
            super::SERVICE,
            "openshell.gateway_interceptor.v1.GatewayInterceptor"
        );
    }
}
