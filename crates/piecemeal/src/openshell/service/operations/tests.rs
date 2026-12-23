use super::{Coverage, OPERATIONS, asked_about, registration};
use crate::openshell::{Mode, Sockets, requests};
use prost_reflect::{
    DescriptorPool, DynamicMessage, ExtensionDescriptor, FieldDescriptor, Kind, MapKey,
    MessageDescriptor, Value as ReflectValue,
};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

const INTERCEPTABLE: &str =
    include_str!("../../../../../../third_party/openshell/v0.1.12/interceptable.txt");

#[test]
fn covers_all_operations() {
    let upstream: BTreeSet<&str> = INTERCEPTABLE.lines().collect();
    let classified: BTreeSet<&str> = OPERATIONS.iter().map(|(operation, _)| *operation).collect();
    assert_eq!(classified, upstream);
    assert_eq!(classified.len(), OPERATIONS.len());
    assert_eq!(
        OPERATIONS
            .iter()
            .filter(|(_, coverage)| *coverage == Coverage::Decided)
            .count(),
        6
    );
    assert_eq!(asked_about().count(), 10);
}

#[test]
fn matches_example() {
    let example = include_str!("../../../../tests/fixtures/openshell/gateway.toml");
    let sockets = Sockets::in_directory(Path::new("/var/lib/piecemeal"));
    assert_eq!(registration(&sockets, Mode::Enforcing), example);
}

const SCHEMA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../third_party/openshell/v0.1.12/proto"
);

fn schema() -> DescriptorPool {
    let mut compiler = protox::Compiler::new([SCHEMA]).unwrap();
    compiler.open_file("openshell.proto").unwrap();
    compiler.descriptor_pool()
}

#[test]
fn operations_are_upstreams() {
    let schema = schema();
    for (operation, _) in OPERATIONS {
        let (service, method) = operation.split_once('/').unwrap();
        let service = schema.get_service_by_name(service).unwrap();
        let found = service.methods().find(|found| found.name() == method);
        let found = found.unwrap_or_else(|| panic!("{operation}"));
        assert!(!found.is_client_streaming() && !found.is_server_streaming());
    }
}

/// A request for each field that upstream shows an interceptor, with that field set alone.
struct Requests {
    secret: ExtensionDescriptor,
}

impl Requests {
    fn of(&self, message: &MessageDescriptor, seen: &[String]) -> Vec<(String, DynamicMessage)> {
        let seen = [seen, &[message.full_name().to_string()]].concat();
        let shown = message.fields().filter(|field| {
            let secret = field.options().get_extension(&self.secret).as_bool();
            secret != Some(true)
        });
        let set = |field: FieldDescriptor| {
            let values = self.values(&field, &seen);
            values.into_iter().map(move |(path, value)| {
                let mut request = DynamicMessage::new(message.clone());
                request.set_field(&field, value);
                (format!("/{}{path}", field.json_name()), request)
            })
        };
        shown.flat_map(set).collect()
    }

    fn values(&self, field: &FieldDescriptor, seen: &[String]) -> Vec<(String, ReflectValue)> {
        let values = match field.kind() {
            Kind::Message(entry) if field.is_map() => {
                let key = match entry.map_entry_key_field().kind() {
                    Kind::String => MapKey::String("k".into()),
                    Kind::Bool => MapKey::Bool(true),
                    Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 => MapKey::I32(1),
                    Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 => MapKey::I64(1),
                    Kind::Uint32 | Kind::Fixed32 => MapKey::U32(1),
                    _ => MapKey::U64(1),
                };
                let values = self.values(&entry.map_entry_value_field(), seen);
                let entry = |(path, value)| {
                    let map = HashMap::from([(key.clone(), value)]);
                    (format!("/k{path}"), ReflectValue::Map(map))
                };
                return values.into_iter().map(entry).collect();
            }
            Kind::Message(message)
                if message.package_name() != "google.protobuf"
                    && !seen.contains(&message.full_name().to_string())
                    && message.fields().len() > 0 =>
            {
                let nested = self.of(&message, seen).into_iter();
                nested
                    .map(|(path, value)| (path, ReflectValue::Message(value)))
                    .collect()
            }
            kind => vec![(String::new(), set(&kind))],
        };
        if field.is_list() {
            let list = |(path, value)| (format!("/0{path}"), ReflectValue::List(vec![value]));
            values.into_iter().map(list).collect()
        } else {
            values
        }
    }
}

/// A value that is not the default, so that it is shown.
fn set(kind: &Kind) -> ReflectValue {
    match kind {
        Kind::Message(message) => ReflectValue::Message(DynamicMessage::new(message.clone())),
        Kind::Enum(values) => {
            let set = values.values().find(|value| value.number() != 0);
            ReflectValue::EnumNumber(set.map_or(1, |value| value.number()))
        }
        Kind::String => ReflectValue::String("set".into()),
        Kind::Bytes => ReflectValue::Bytes(vec![1].into()),
        Kind::Bool => ReflectValue::Bool(true),
        Kind::Double => ReflectValue::F64(1.0),
        Kind::Float => ReflectValue::F32(1.0),
        Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 => ReflectValue::I32(1),
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 => ReflectValue::I64(1),
        Kind::Uint32 | Kind::Fixed32 => ReflectValue::U32(1),
        Kind::Uint64 | Kind::Fixed64 => ReflectValue::U64(1),
    }
}

#[test]
fn reads_every_field_upstream_shows() {
    let schema = schema();
    let secret = schema.get_extension_by_name("openshell.options.v1.secret");
    let requests = Requests {
        secret: secret.unwrap(),
    };
    let service = schema
        .get_service_by_name("openshell.v1.OpenShell")
        .unwrap();
    let decided = OPERATIONS
        .iter()
        .filter(|(_, coverage)| *coverage == Coverage::Decided);
    let mut unread = Vec::new();
    let mut fields = 0;
    for (operation, _) in decided {
        let method = operation.rsplit('/').next().unwrap();
        let input = service.methods().find(|found| found.name() == method);
        for (path, request) in requests.of(&input.unwrap().input(), &[]) {
            fields += 1;
            let operation = serde_json::to_value(&request).unwrap();
            if let Err(error) = requests::read(method, &operation)
                && error.to_string().contains("is not understood")
            {
                unread.push(format!("{method}{path}: {error}"));
            }
        }
    }
    assert!(unread.is_empty(), "{}", unread.join("\n"));
    assert!(fields > 100, "{fields}");
}
