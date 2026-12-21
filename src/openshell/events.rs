use super::policy::{Endpoint, Policy};
use crate::catalog::{Place, normalize_host};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Advisory,
    Enforcing,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Advisory => "advisory",
            Self::Enforcing => "enforcing",
        }
    }

    pub fn failure_policy(self) -> &'static str {
        match self {
            Self::Advisory => "fail_open",
            Self::Enforcing => "fail_closed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedEndpoint {
    pub host: String,
    pub ports: Vec<u16>,
}

impl RecordedEndpoint {
    pub(super) fn to_endpoint(&self) -> Endpoint {
        Endpoint {
            host: self.host.clone(),
            ports: self.ports.clone(),
            sets_allowed_ips: false,
        }
    }
}

pub fn places(endpoints: &[RecordedEndpoint]) -> impl Iterator<Item = Place> {
    endpoints.iter().flat_map(|endpoint| {
        endpoint
            .ports
            .iter()
            .map(|port| (endpoint.host.clone(), *port))
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    LedgerStarted {
        mode: Mode,
        id: String,
    },
    LedgerRebased {
        previous_head: String,
        by: String,
        exposed: Vec<RecordedEndpoint>,
    },
    AccessRequested {
        creating: bool,
        endpoints: Vec<RecordedEndpoint>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        providers: Vec<String>,
    },
    SandboxCreated {
        id: String,
    },
    SandboxDeleted {
        id: String,
        name_shared: bool,
    },
    NameFreed,
    ProfileAllowed {
        profile: String,
        endpoints: Vec<RecordedEndpoint>,
    },
    ProfileImported {
        profile: String,
    },
    ProviderAllowed {
        provider: String,
        profile: String,
    },
    ProviderCreated {
        provider: String,
    },
    ExportReleased {
        export: String,
        digest: String,
        sink_address: String,
        served_from: String,
        by: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Basis {
    pub node: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sandbox_name: String,
    #[serde(flatten)]
    pub event: Event,
}

impl Basis {
    pub fn read(value: &Value) -> Option<Self> {
        let basis: Self = serde_json::from_value(value.clone()).ok()?;
        (basis.to_value() == *value).then_some(basis)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a basis is plain data")
    }

    pub fn endpoints(&self) -> &[RecordedEndpoint] {
        if let Event::AccessRequested { endpoints, .. } = &self.event {
            return endpoints;
        }
        &[]
    }

    pub fn providers(&self) -> &[String] {
        if let Event::AccessRequested { providers, .. } = &self.event {
            return providers;
        }
        &[]
    }

    pub fn policy(&self) -> Policy {
        Policy::from_endpoints(
            self.endpoints()
                .iter()
                .map(RecordedEndpoint::to_endpoint)
                .collect(),
        )
    }

    pub fn for_policy(policy: &Policy, node: &str, sandbox_name: &str, creating: bool) -> Self {
        Self {
            node: node.to_string(),
            sandbox_name: sandbox_name.to_string(),
            event: Event::AccessRequested {
                creating,
                endpoints: recorded_endpoints(policy),
                providers: policy.providers.clone(),
            },
        }
    }
}

pub(super) fn recorded_endpoints(policy: &Policy) -> Vec<RecordedEndpoint> {
    let mut endpoints: Vec<RecordedEndpoint> = policy
        .endpoints
        .iter()
        .map(|endpoint| RecordedEndpoint {
            host: normalize_host(&endpoint.host, true).unwrap_or_else(|| endpoint.host.clone()),
            ports: endpoint.ports.clone(),
        })
        .collect();
    endpoints.sort();
    endpoints.dedup();
    endpoints
}

fn list(endpoints: &[RecordedEndpoint]) -> String {
    if endpoints.is_empty() {
        "no endpoint".to_string()
    } else {
        endpoints
            .iter()
            .map(|endpoint| {
                let ports: Vec<String> = endpoint.ports.iter().map(u16::to_string).collect();
                format!("{}:{}", endpoint.host, ports.join(","))
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl fmt::Display for Basis {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let text = match &self.event {
            Event::LedgerStarted { mode, .. } => {
                format!("the start of the ledger, {}", mode.name())
            }
            Event::LedgerRebased {
                previous_head, by, ..
            } => format!(
                "a rebase by {by}: the entries before are those of the ledger with the head \
                 {previous_head}, decided again under this catalog"
            ),
            Event::AccessRequested {
                creating,
                endpoints,
                providers,
            } => {
                let what = match creating {
                    true => "a new sandbox with",
                    false => "a change to",
                };
                let providers = if providers.is_empty() {
                    String::new()
                } else {
                    format!(", with the provider {}", providers.join(", "))
                };
                format!("{what} a policy for {}{providers}", list(endpoints))
            }
            Event::SandboxCreated { id } => {
                format!("the gateway's report that it created sandbox {id}")
            }
            Event::SandboxDeleted {
                id,
                name_shared: false,
            } => format!("the deletion of sandbox {id}"),
            Event::SandboxDeleted { id, .. } => format!(
                "the deletion of sandbox {id}. Another may have its name, so no grant was ended"
            ),
            Event::NameFreed => {
                format!(
                    "that the gateway has no sandbox named {}",
                    self.sandbox_name
                )
            }
            Event::ProfileAllowed { profile, endpoints } => {
                format!("the provider profile {profile}: {}", list(endpoints))
            }
            Event::ProfileImported { profile } => {
                format!("the gateway's report that it imported the provider profile {profile}")
            }
            Event::ProviderAllowed { provider, profile } => {
                format!("the provider {provider} with the profile {profile}")
            }
            Event::ProviderCreated { provider } => {
                format!("the gateway's report that it created the provider {provider}")
            }
            Event::ExportReleased {
                export,
                digest,
                sink_address,
                by,
                reason,
                ..
            } => format!("the release of {export} ({digest}) to {sink_address} by {by}: {reason}"),
        };
        formatter.write_str(&text)
    }
}
