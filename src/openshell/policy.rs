//! OpenShell sandbox policy files, as `openshell policy set --policy FILE` takes them. The
//! fields of a policy, a rule and an endpoint are those of OpenShell v0.1.12, and another
//! field there is an error. What lies inside a field that is not read is not checked.

use crate::error;
use crate::yaml::{self, Text, counted, counted_map};
use serde::Deserialize;
use serde::de::{Deserializer, Error, IgnoredAny, MapAccess, Visitor};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;

const MAX_INPUT: u64 = 4 * 1024 * 1024;

/// Why a policy was not turned into a grant.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The policy is not one this version reads.
    Invalid(String),
    /// The policy reaches something the catalog cannot classify. Nothing is assumed.
    Unresolved(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub(super) endpoints: Vec<Endpoint>,
    /// The providers whose endpoints the sandbox gets as well, by workspace and name.
    pub(super) providers: Vec<String>,
    /// Why the policy reaches further than its endpoints show, if it does.
    pub(super) unmodelled: Option<String>,
}

/// The part of an endpoint that says where it leads. The rest limits what may be sent
/// there, which is not relied on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Endpoint {
    pub(crate) host: String,
    pub(crate) ports: Vec<u16>,
    /// Whether `allowed_ips` is set, which lets the name resolve to private addresses.
    pub(crate) addresses: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    #[serde(default, rename = "filesystem_policy")]
    _filesystem_policy: IgnoredAny,
    #[serde(default, rename = "landlock")]
    _landlock: IgnoredAny,
    #[serde(default, rename = "process")]
    _process: IgnoredAny,
    #[serde(default, deserialize_with = "counted_map")]
    network_policies: BTreeMap<String, Rule>,
    #[serde(default, deserialize_with = "counted_map")]
    network_middlewares: BTreeMap<String, IgnoredAny>,
    #[serde(default, deserialize_with = "counted")]
    endpoint_settings: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    #[serde(default, rename = "name")]
    _name: IgnoredAny,
    #[serde(default, deserialize_with = "counted")]
    endpoints: Vec<Endpoint>,
    // A rule applies to the binaries it lists. It is counted for the whole sandbox.
    #[serde(default, rename = "binaries")]
    _binaries: IgnoredAny,
}

const LIMITING: [&str; 20] = [
    "path",
    "protocol",
    "tls",
    "enforcement",
    "access",
    "rules",
    "deny_rules",
    "allow_encoded_slash",
    "websocket_credential_rewrite",
    "request_body_credential_rewrite",
    "allow_uninspected_credentials",
    "persisted_queries",
    "graphql_persisted_queries",
    "graphql_max_body_bytes",
    "credential_signing",
    "signing_service",
    "signing_region",
    "credential_binding",
    "json_rpc",
    "mcp",
];

impl<'de> Deserialize<'de> for Endpoint {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Fields;

        #[derive(Deserialize)]
        struct Ports(#[serde(deserialize_with = "counted")] Vec<u16>);

        #[derive(Deserialize)]
        struct Addresses(#[serde(deserialize_with = "counted")] Vec<IgnoredAny>);

        impl<'de> Visitor<'de> for Fields {
            type Value = Endpoint;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("an endpoint")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Endpoint, A::Error> {
                let mut endpoint = Endpoint {
                    host: String::new(),
                    ports: Vec::new(),
                    addresses: false,
                };
                let mut seen = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    if seen.contains(&key) {
                        return Err(A::Error::custom(format!("{key} appears twice")));
                    }
                    match key.as_str() {
                        "host" => endpoint.host = map.next_value::<Text>()?.0,
                        // OpenShell reads `ports` when both are set. Both are counted here.
                        "port" => endpoint.ports.push(map.next_value()?),
                        "ports" => endpoint.ports.extend(map.next_value::<Ports>()?.0),
                        "allowed_ips" => {
                            endpoint.addresses = !map.next_value::<Addresses>()?.0.is_empty();
                        }
                        key if LIMITING.contains(&key) => {
                            map.next_value::<IgnoredAny>()?;
                        }
                        _ => return Err(A::Error::custom(format!("unknown field `{key}`"))),
                    }
                    seen.push(key);
                }
                endpoint.ports.retain(|port| *port != 0);
                endpoint.ports.sort();
                endpoint.ports.dedup();
                if endpoint.ports.is_empty() {
                    return Err(A::Error::custom("an endpoint names no port"));
                }
                Ok(endpoint)
            }
        }

        deserializer.deserialize_map(Fields)
    }
}

impl Policy {
    pub(super) fn of(endpoints: Vec<Endpoint>) -> Self {
        Self {
            endpoints,
            providers: Vec::new(),
            unmodelled: None,
        }
    }

    pub fn read(input: impl Read) -> error::Result<Self> {
        let document: Document = yaml::read(input, MAX_INPUT)?;
        if document.version != 1 {
            return error::invalid(format!("unsupported policy version {}", document.version));
        }
        if !document.endpoint_settings.is_empty() {
            return error::invalid("endpoint_settings belongs in a middleware file");
        }
        let rules = document.network_policies.into_values();
        Ok(Self {
            endpoints: rules.flat_map(|rule| rule.endpoints).collect(),
            providers: Vec::new(),
            unmodelled: (!document.network_middlewares.is_empty()).then(|| {
                "network_middlewares can pass traffic on and are not modelled".to_string()
            }),
        })
    }
}
