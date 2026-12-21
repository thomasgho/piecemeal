//! What an entry of a ledger kept for an OpenShell gateway was decided from. The ledger
//! chains it with the entry and does not read it. It is written and read here.

use super::policy::{Endpoint, Policy};
use crate::catalog::hostname;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// Where an endpoint of a policy leads. An endpoint that sets `allowed_ips` is refused
/// under every catalog, so none is recorded.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reached {
    pub host: String,
    pub ports: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// A policy was put to the ledger for the sandbox, at its creation or as a change.
    Granted {
        creating: bool,
        endpoints: Vec<Reached>,
    },
    /// The gateway reported the sandbox it created under the name.
    Reported { id: String },
    /// The gateway reported the sandbox gone, and its name stood for no other.
    Deleted { id: String },
    /// The gateway reported a sandbox gone whose name may stand for another.
    Gone { id: String },
    /// The ledger was started without enforcing. The gateway then goes on with what is
    /// refused here and with what it could not ask, so the ledger holds less than the
    /// fleet does.
    Unenforced,
    /// An operator released a reviewed export for the sink the node serves releases for.
    Released {
        export: String,
        digest: String,
        by: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The node the entry is about.
    pub node: String,
    /// The name the gateway knows the sandbox by, which stands for a new node once the
    /// sandbox is deleted. Empty where the entry is not about a sandbox.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sandbox: String,
    #[serde(flatten)]
    pub event: Event,
}

impl Record {
    /// The record an entry was decided from, if this version of the adapter would write it.
    /// One that says more than is read here could mean something else.
    pub fn read(basis: &Value) -> Option<Self> {
        let record: Self = serde_json::from_value(basis.clone()).ok()?;
        (record.basis() == *basis).then_some(record)
    }

    pub fn basis(&self) -> Value {
        serde_json::to_value(self).expect("a record is plain data")
    }

    /// The endpoints of the policy a grant was recorded from.
    pub fn endpoints(&self) -> &[Reached] {
        match &self.event {
            Event::Granted { endpoints, .. } => endpoints,
            _ => &[],
        }
    }

    /// The policy a grant was recorded from, as far as it says where the policy leads.
    pub fn policy(&self) -> Policy {
        let endpoint = |reached: &Reached| Endpoint {
            host: reached.host.clone(),
            ports: reached.ports.clone(),
            addresses: false,
        };
        Policy {
            endpoints: self.endpoints().iter().map(endpoint).collect(),
            unmodelled: None,
        }
    }
}

impl Policy {
    /// What a decision about this policy for a sandbox is recorded from. Policies that lead
    /// to the same places are recorded the same, however they are written.
    pub fn record(&self, node: &str, sandbox: &str, creating: bool) -> Record {
        let reached = |endpoint: &Endpoint| Reached {
            host: hostname(&endpoint.host, true).unwrap_or_else(|| endpoint.host.clone()),
            ports: endpoint.ports.clone(),
        };
        let mut endpoints: Vec<Reached> = self.endpoints.iter().map(reached).collect();
        endpoints.sort();
        endpoints.dedup();
        Record {
            node: node.to_string(),
            sandbox: sandbox.to_string(),
            event: Event::Granted {
                creating,
                endpoints,
            },
        }
    }

    /// Whether the policy leads nowhere under any catalog.
    pub fn is_idle(&self) -> bool {
        self.endpoints.is_empty() && self.unmodelled.is_none()
    }
}

impl fmt::Display for Record {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match &self.event {
            Event::Granted { endpoints, .. } if endpoints.is_empty() => {
                formatter.write_str("a policy that names no endpoint")
            }
            Event::Granted { endpoints, .. } => {
                let place = |reached: &Reached| {
                    let ports: Vec<String> = reached.ports.iter().map(u16::to_string).collect();
                    format!("{}:{}", reached.host, ports.join(","))
                };
                let places: Vec<String> = endpoints.iter().map(place).collect();
                formatter.write_str(&places.join(", "))
            }
            Event::Unenforced => {
                formatter.write_str("the start of a ledger nothing is enforced from")
            }
            Event::Reported { id } => write!(formatter, "the gateway's report of sandbox {id}"),
            Event::Deleted { id } => write!(formatter, "the deletion of sandbox {id}"),
            Event::Gone { id } => write!(
                formatter,
                "the deletion of sandbox {id}, whose name may stand for another"
            ),
            Event::Released {
                export,
                digest,
                by,
                reason,
            } => write!(
                formatter,
                "the release of {export} ({digest}) by {by}: {reason}"
            ),
        }
    }
}
