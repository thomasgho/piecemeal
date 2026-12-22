#[allow(clippy::all)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/openshell.rs"));
}

pub use generated::openshell::extension::v1::*;
pub use generated::openshell::gateway_interceptor::v1::*;

use prost_types::value::Kind;
use serde_json::Value;

pub fn to_json(operation: &prost_types::Struct) -> Value {
    fn convert(value: &prost_types::Value) -> Value {
        match &value.kind {
            None | Some(Kind::NullValue(_)) => Value::Null,
            Some(Kind::NumberValue(number)) => (*number).into(),
            Some(Kind::StringValue(text)) => text.as_str().into(),
            Some(Kind::BoolValue(flag)) => (*flag).into(),
            Some(Kind::StructValue(fields)) => to_json(fields),
            Some(Kind::ListValue(list)) => list.values.iter().map(convert).collect(),
        }
    }
    operation
        .fields
        .iter()
        .map(|(name, value)| (name.clone(), convert(value)))
        .collect()
}

pub fn from_json(json: &Value) -> prost_types::Value {
    let kind = match json {
        Value::Null => Kind::NullValue(0),
        Value::Bool(flag) => Kind::BoolValue(*flag),
        Value::Number(number) => Kind::NumberValue(number.as_f64().unwrap_or_default()),
        Value::String(text) => Kind::StringValue(text.clone()),
        Value::Array(items) => Kind::ListValue(prost_types::ListValue {
            values: items.iter().map(from_json).collect(),
        }),
        Value::Object(fields) => {
            let fields = fields.iter();
            Kind::StructValue(prost_types::Struct {
                fields: fields
                    .map(|(name, value)| (name.clone(), from_json(value)))
                    .collect(),
            })
        }
    };
    prost_types::Value { kind: Some(kind) }
}
