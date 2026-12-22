use crate::error::{self, Result};
use crate::yaml;
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::collections::BTreeMap;
use std::io::Read;

const MAX_INPUT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub(super) endpoints: Vec<Endpoint>,
    pub(super) providers: Vec<String>,
    pub(super) unknown_reach: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Endpoint {
    pub(crate) host: String,
    pub(crate) ports: Vec<u16>,
    pub(crate) sets_allowed_ips: bool,
}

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

/// Accepted but not relied on.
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
        if let Some(name) = self
            .other
            .keys()
            .find(|name| !LIMITING_FIELDS.contains(&name.as_str()))
        {
            return error::invalid(format!("an endpoint has the unknown field {name}"));
        }
        let ports = self.port.into_iter().chain(self.ports);
        Endpoint::new(self.host, ports, !self.allowed_ips.is_empty())
    }
}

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
        if ports.is_empty() {
            error::invalid(format!("the endpoint for {host:?} names no port"))
        } else {
            Ok(Self {
                host,
                ports,
                sets_allowed_ips,
            })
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
        let mut policy = Self::from_endpoints(
            rules
                .flat_map(|rule| rule.endpoints)
                .map(EndpointEntry::endpoint)
                .collect::<Result<_>>()?,
        );
        if !file.network_middlewares.is_empty() {
            let reason = "network_middlewares can pass traffic on, and are not modelled";
            policy.unknown_reach = Some(reason.to_string());
        }
        Ok(policy)
    }
}
