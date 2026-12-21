//! What the ledger of an OpenShell gateway holds as the basis of each entry: what happened,
//! to which sandbox. The core hashes a basis with its entry and does not interpret it. Only
//! this module writes and reads them.

use super::adapter::Mode;
use super::policy::{Endpoint, Policy};
use crate::catalog::{Place, normalize_host};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// A host and its ports as the ledger keeps them. An endpoint that sets `allowed_ips` is
/// refused under every catalog, so there is no need to say here whether one does.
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

/// Every host and port the endpoints name.
pub fn places(endpoints: &[RecordedEndpoint]) -> impl Iterator<Item = Place> {
    endpoints.iter().flat_map(|endpoint| {
        let ports = endpoint.ports.iter();
        ports.map(|port| (endpoint.host.clone(), *port))
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The ledger was created, for a gateway served in this mode.
    LedgerStarted {
        mode: Mode,
        /// Random, so that no two ledgers have a head in common.
        id: String,
    },
    /// The ledger was made by deciding another one, with this head, under a new catalog. The
    /// entries before this one are from there.
    LedgerRebased {
        previous_head: String,
        by: String,
        /// The places that may have held a secret by then. The catalog may list one as a secret
        /// of its own now, which nothing else shows to have been a store.
        exposed: Vec<RecordedEndpoint>,
    },
    /// Someone asked to create a sandbox with a policy, or to add to a sandbox's policy. The
    /// entry's decision says whether that was allowed.
    AccessRequested {
        creating: bool,
        /// Those of the policy and those its providers add.
        endpoints: Vec<RecordedEndpoint>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        providers: Vec<String>,
    },
    /// The gateway reported that it created a sandbox, with this id.
    SandboxCreated { id: String },
    /// The sandbox with this id is gone.
    SandboxDeleted {
        id: String,
        /// Whether another sandbox may exist or still be created under the same name. The
        /// node then keeps its grants, since they may be the other sandbox's.
        name_shared: bool,
    },
    /// The gateway has no sandbox under the name, and none can still be created from an earlier
    /// request. This frees a name that several creations were allowed for.
    NameFreed,
    /// A provider profile was allowed to be imported, or to replace the one of that name.
    ProfileAllowed {
        profile: String,
        endpoints: Vec<RecordedEndpoint>,
    },
    /// The gateway reported that it imported the profile.
    ProfileImported { profile: String },
    /// A provider was allowed to be created with this profile.
    ProviderAllowed { provider: String, profile: String },
    /// The gateway reported that it created the provider.
    ProviderCreated { provider: String },
    /// An operator released a reviewed export for one sink.
    ExportReleased {
        export: String,
        digest: String,
        /// The host and port of the sink at the time.
        sink_address: String,
        /// The host and port that releases for the sink were served from at the time.
        served_from: String,
        by: String,
        reason: String,
    },
}

/// The basis of one entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Basis {
    /// The node the entry is about: a sandbox's, a release point or, for what concerns the
    /// whole fleet, the fleet's name.
    pub node: String,
    /// `WORKSPACE/NAME` of the sandbox, if the entry is about one. The gateway may later give
    /// the name to another sandbox, which is then another node.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sandbox_name: String,
    #[serde(flatten)]
    pub event: Event,
}

impl Basis {
    /// None if this version would not write exactly this value. A field it does not know
    /// could change what the rest means.
    pub fn read(value: &Value) -> Option<Self> {
        let basis: Self = serde_json::from_value(value.clone()).ok()?;
        (basis.to_value() == *value).then_some(basis)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a basis is plain data")
    }

    /// The endpoints of an access request.
    pub fn endpoints(&self) -> &[RecordedEndpoint] {
        if let Event::AccessRequested { endpoints, .. } = &self.event {
            return endpoints;
        }
        &[]
    }

    /// The providers of an access request.
    pub fn providers(&self) -> &[String] {
        if let Event::AccessRequested { providers, .. } = &self.event {
            return providers;
        }
        &[]
    }

    /// A policy with the endpoints of an access request, to be decided under another catalog.
    /// Those that providers added are among them.
    pub fn policy(&self) -> Policy {
        let endpoints = self.endpoints().iter().map(RecordedEndpoint::to_endpoint);
        Policy::from_endpoints(endpoints.collect())
    }

    /// The basis for deciding a policy. Policies that name the same places have the same
    /// basis, however they are written.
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

/// The endpoints of a policy, sorted, each once and with its host in one spelling.
pub(super) fn recorded_endpoints(policy: &Policy) -> Vec<RecordedEndpoint> {
    let record = |endpoint: &Endpoint| RecordedEndpoint {
        host: normalize_host(&endpoint.host, true).unwrap_or_else(|| endpoint.host.clone()),
        ports: endpoint.ports.clone(),
    };
    let mut endpoints: Vec<RecordedEndpoint> = policy.endpoints.iter().map(record).collect();
    endpoints.sort();
    endpoints.dedup();
    endpoints
}

fn list(endpoints: &[RecordedEndpoint]) -> String {
    let text = |endpoint: &RecordedEndpoint| {
        let ports: Vec<String> = endpoint.ports.iter().map(u16::to_string).collect();
        format!("{}:{}", endpoint.host, ports.join(","))
    };
    match endpoints.is_empty() {
        true => "no endpoint".to_string(),
        false => endpoints.iter().map(text).collect::<Vec<_>>().join(", "),
    }
}

/// What `explain` prints.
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
                let providers = match providers.is_empty() {
                    true => String::new(),
                    false => format!(", with the provider {}", providers.join(", ")),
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
