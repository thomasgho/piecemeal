//! OpenShell sandbox policy files, as `openshell policy set --policy FILE` takes them. The
//! fields of a policy, a rule and an endpoint are those of OpenShell v0.1.12, and another
//! field there is an error. What lies inside a field that is not read is not checked.

pub mod interceptor;
mod normalize;
mod rebase;
pub mod request;
pub mod routes;
mod sandboxes;
pub mod wire;

use crate::error;
use crate::yaml::{self, Text, counted, counted_map};
use serde::Deserialize;
use serde::de::{Deserializer, Error, IgnoredAny, MapAccess, Visitor};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;

use crate::admission::{Gate, Grant, Ruling};
use request::{Committed, Proposal};
use sandboxes::Sandboxes;
use serde_json::Value;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

pub use normalize::{edges, unlisted};
pub use rebase::rebase;

const MAX_INPUT: u64 = 4 * 1024 * 1024;

/// Why a policy was not turned into a grant.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The policy is not one this version reads.
    Invalid(String),
    /// The policy reaches something the catalog cannot classify. Nothing is assumed.
    Unresolved(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every operation is allowed. What would have been refused is logged and recorded.
    Advisory,
    /// An operation that is rejected or unresolved is denied.
    Enforcing,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Advisory => "advisory",
            Self::Enforcing => "enforcing",
        }
    }

    /// What the gateway should do when this service cannot answer.
    pub fn failure_policy(self) -> &'static str {
        match self {
            Self::Advisory => "fail_open",
            Self::Enforcing => "fail_closed",
        }
    }
}

/// Decides a gateway's operations and follows which sandbox each name stands for.
pub struct Adapter {
    gate: Gate,
    mode: Mode,
    /// Held for the whole of a decision or an observation. A sandbox's deletion and the
    /// creation of the next one under its name must not be taken in between each other.
    sandboxes: Mutex<Sandboxes>,
}

impl Adapter {
    /// `sandboxes` is the file that says which node each name stands for.
    pub fn new(gate: Gate, mode: Mode, sandboxes: &Path) -> error::Result<Self> {
        Ok(Self {
            gate,
            mode,
            sandboxes: Mutex::new(Sandboxes::open(sandboxes, mode == Mode::Enforcing)?),
        })
    }

    pub fn gate(&self) -> &Gate {
        &self.gate
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Decides one operation as a gateway hands it to an interceptor before committing it:
    /// reads it, works out what it would grant and puts that to the gate.
    pub fn decide(&self, method: &str, operation: &Value) -> error::Result<Ruling> {
        let unresolved = |failure| {
            let (Failure::Unresolved(reason) | Failure::Invalid(reason)) = failure;
            Ok(Ruling::Unresolved(reason))
        };
        let (sandbox, creating, presence, policy) = match request::read(method, operation) {
            Ok(Proposal::Unaffected) => return Ok(Ruling::Unaffected),
            Ok(Proposal::Grant {
                sandbox,
                creating,
                presence,
                policy,
            }) => (sandbox, creating, presence, policy),
            Err(failure) => return unresolved(failure),
        };
        let sandboxes = self
            .sandboxes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let subject = sandboxes.node(&sandbox)?;
        let ruling = match edges(self.gate.catalog(), &subject, &policy) {
            // The gateway keeps the sandbox's name, so it is taken exactly.
            Ok(edges) => self.gate.decide(&Grant {
                basis: Some(policy.basis(&subject)),
                subject,
                presence,
                typed: false,
                edges: edges.into_iter().collect(),
            })?,
            Err(failure) => return unresolved(failure),
        };
        // Only a creation the gateway is not told to deny can go ahead.
        let denied = matches!(ruling, Ruling::Rejected { .. } | Ruling::Unresolved(_));
        if creating && !(denied && self.mode == Mode::Enforcing) {
            sandboxes.creating(&sandbox)?;
        }
        Ok(ruling)
    }

    /// What `public` stands for in a route through the sandbox an operation is about: the
    /// sandbox's node and the destinations of the operation that the catalog does not list.
    pub fn unlisted(&self, method: &str, operation: &Value) -> Option<(String, Vec<String>)> {
        let Ok(Proposal::Grant {
            sandbox, policy, ..
        }) = request::read(method, operation)
        else {
            return None;
        };
        let sandboxes = self
            .sandboxes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let node = sandboxes.node(&sandbox).ok()?;
        Some((node, unlisted(self.gate.catalog(), &policy)))
    }

    /// Takes in what a gateway reports once it has committed an operation. The revision
    /// that ended a deleted sandbox's grants, if one did.
    pub fn observe(&self, method: &str, response: &Value) -> error::Result<Option<usize>> {
        let sandboxes = self
            .sandboxes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match request::committed(method, response) {
            Committed::Created { sandbox, id } => sandboxes.bind(&sandbox, &id).map(|()| None),
            Committed::Deleted { id } => {
                let Some(deleted) = sandboxes.deleted(&id)? else {
                    return Ok(None);
                };
                // The grants are ended first. If the name is not then moved on, the next
                // sandbox under it keeps the old node, which can only reject more.
                let basis = serde_json::json!({"node": deleted.node, "deleted": id});
                let revision = self.gate.retire(&deleted.node, basis)?;
                sandboxes.retire(&deleted.name)?;
                Ok(revision)
            }
            Committed::Other => Ok(None),
        }
    }
}

#[derive(Debug)]
pub struct Policy {
    endpoints: Vec<Endpoint>,
    /// Why the policy reaches further than its endpoints show, if it does.
    unmodelled: Option<String>,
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
    /// The policy a basis was written from, as far as it says where the policy leads.
    pub fn from_basis(basis: &Value) -> Option<Self> {
        let endpoint = |endpoint: &Value| {
            let ports = endpoint["ports"].as_array()?.iter();
            let ports: Option<Vec<u16>> = ports
                .map(|port| u16::try_from(port.as_u64()?).ok())
                .collect();
            Some(Endpoint {
                host: endpoint["host"].as_str()?.to_string(),
                ports: ports?,
                addresses: endpoint["allowed_ips"].as_bool()?,
            })
        };
        let endpoints: Option<Vec<Endpoint>> = basis["endpoints"]
            .as_array()?
            .iter()
            .map(endpoint)
            .collect();
        Some(Self {
            endpoints: endpoints?,
            unmodelled: basis["unmodelled"].as_str().map(String::from),
        })
    }

    /// What a grant to a node was decided from: the node and where the policy leads.
    pub fn basis(&self, node: &str) -> Value {
        let endpoint = |endpoint: &Endpoint| {
            let allowed_ips = endpoint.addresses;
            serde_json::json!({"host": endpoint.host, "ports": endpoint.ports, "allowed_ips": allowed_ips})
        };
        let endpoints: Vec<Value> = self.endpoints.iter().map(endpoint).collect();
        serde_json::json!({"node": node, "endpoints": endpoints, "unmodelled": self.unmodelled})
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
            unmodelled: (!document.network_middlewares.is_empty()).then(|| {
                "network_middlewares can pass traffic on and are not modelled".to_string()
            }),
        })
    }
}
