//! OpenShell's policy files, as `openshell policy set --policy FILE` takes them.

use crate::error::{self, Result};
use crate::yaml;
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::collections::BTreeMap;
use std::io::Read;

const MAX_INPUT: usize = 4 * 1024 * 1024;

/// What a policy lets a sandbox reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub(super) endpoints: Vec<Endpoint>,
    /// The providers that are attached with the policy, by `WORKSPACE/NAME`. They add
    /// endpoints of their own.
    pub(super) providers: Vec<String>,
    /// Why the policy may reach more than its endpoints, if it may.
    pub(super) unknown_reach: Option<String>,
}

/// A host and its ports, as a policy names them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Endpoint {
    pub(crate) host: String,
    /// Sorted, each once, and none of them 0.
    pub(crate) ports: Vec<u16>,
    /// Whether `allowed_ips` is set, which lets the name resolve to private addresses.
    pub(crate) sets_allowed_ips: bool,
}

/// The fields are those of OpenShell v0.1.12, and any other is an error. Of a field that is
/// not used here only the name is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    version: u32,
    #[serde(default)]
    network_policies: BTreeMap<String, Rule>,
    #[serde(default)]
    network_middlewares: BTreeMap<String, IgnoredAny>,
    #[serde(default)]
    endpoint_settings: Vec<IgnoredAny>,
    #[serde(default, rename = "filesystem_policy")]
    _filesystem_policy: IgnoredAny,
    #[serde(default, rename = "landlock")]
    _landlock: IgnoredAny,
    #[serde(default, rename = "process")]
    _process: IgnoredAny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    #[serde(default)]
    endpoints: Vec<EndpointEntry>,
    #[serde(default, rename = "name")]
    _name: IgnoredAny,
    // A rule applies only to these programs. It is counted for the whole sandbox.
    #[serde(default, rename = "binaries")]
    _binaries: IgnoredAny,
}

#[derive(Deserialize)]
struct EndpointEntry {
    #[serde(default)]
    host: String,
    port: Option<u16>,
    #[serde(default)]
    ports: Vec<u16>,
    #[serde(default)]
    allowed_ips: Vec<IgnoredAny>,
    #[serde(flatten)]
    other: BTreeMap<String, IgnoredAny>,
}

/// Fields that limit what may be sent to an endpoint. That is not relied on: an endpoint
/// counts as if everything could be sent and received.
const LIMITING_FIELDS: [&str; 20] = [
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

impl EndpointEntry {
    fn endpoint(self) -> Result<Endpoint> {
        let is_unknown = |name: &&String| !LIMITING_FIELDS.contains(&name.as_str());
        if let Some(name) = self.other.keys().find(is_unknown) {
            return error::invalid(format!("an endpoint has the unknown field {name}"));
        }
        // OpenShell reads only `ports` if both are set. Both are counted here.
        let ports = self.port.into_iter().chain(self.ports);
        Endpoint::new(self.host, ports, !self.allowed_ips.is_empty())
    }
}

/// No host name is longer.
const MAX_HOST_LENGTH: usize = 253;

impl Endpoint {
    pub(super) fn new(
        host: String,
        ports: impl Iterator<Item = u16>,
        sets_allowed_ips: bool,
    ) -> Result<Self> {
        if host.len() > MAX_HOST_LENGTH {
            return error::invalid(format!("a host is longer than {MAX_HOST_LENGTH} bytes"));
        }
        let mut ports: Vec<u16> = ports.filter(|port| *port != 0).collect();
        ports.sort();
        ports.dedup();
        match ports.is_empty() {
            true => error::invalid(format!("the endpoint for {host:?} names no port")),
            false => Ok(Self {
                host,
                ports,
                sets_allowed_ips,
            }),
        }
    }
}

impl Policy {
    pub(super) fn from_endpoints(endpoints: Vec<Endpoint>) -> Self {
        Self {
            endpoints,
            providers: Vec::new(),
            unknown_reach: None,
        }
    }

    /// Whether the policy reaches nothing, under any catalog.
    pub fn is_empty(&self) -> bool {
        self.endpoints.is_empty() && self.unknown_reach.is_none()
    }

    pub fn read(input: impl Read) -> Result<Self> {
        let file: PolicyFile = yaml::read(input, MAX_INPUT)?;
        if file.version != 1 {
            return error::invalid(format!("unsupported policy version {}", file.version));
        }
        if !file.endpoint_settings.is_empty() {
            return error::invalid("endpoint_settings belongs in a middleware file");
        }
        let rules = file.network_policies.into_values();
        let endpoints = rules.flat_map(|rule| rule.endpoints);
        let endpoints = endpoints.map(EndpointEntry::endpoint);
        let mut policy = Self::from_endpoints(endpoints.collect::<Result<_>>()?);
        if !file.network_middlewares.is_empty() {
            let reason = "network_middlewares can pass traffic on, and are not modelled";
            policy.unknown_reach = Some(reason.to_string());
        }
        Ok(policy)
    }
}
