//! What an entry of a ledger kept for an OpenShell gateway was decided from. The ledger
//! chains it with the entry and does not read it. It is written and read here.

use super::policy::{Endpoint, Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// Where an endpoint of a policy leads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reached {
    pub host: String,
    pub ports: Vec<u16>,
    pub allowed_ips: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// A policy was put to the ledger for the sandbox, at its creation or as a change.
    Granted {
        creating: bool,
        endpoints: Vec<Reached>,
        unmodelled: Option<String>,
    },
    /// The gateway reported the sandbox it created under the name.
    Reported { id: String },
    /// The gateway reported the sandbox gone, and its name stood for no other.
    Deleted { id: String },
    /// The gateway reported a sandbox gone whose name may stand for another.
    Gone { id: String },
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
    /// Whether nothing was enforced, so that the gateway went on with what was refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advisory: bool,
    #[serde(flatten)]
    pub event: Event,
}

impl Record {
    /// The record an entry was decided from, if this adapter wrote it.
    pub fn read(basis: &Value) -> Option<Self> {
        serde_json::from_value(basis.clone()).ok()
    }

    pub fn basis(&self) -> Value {
        serde_json::to_value(self).expect("a record is plain data")
    }

    /// Where the policy of a grant leads, written the same for a creation and a change.
    pub fn reach(&self) -> Option<String> {
        match &self.event {
            Event::Granted {
                endpoints,
                unmodelled,
                ..
            } => serde_json::to_string(&(endpoints, unmodelled)).ok(),
            _ => None,
        }
    }

    /// The policy a grant was recorded from, as far as it says where the policy leads.
    pub fn policy(&self) -> Option<Policy> {
        let Event::Granted {
            endpoints,
            unmodelled,
            ..
        } = &self.event
        else {
            return None;
        };
        let endpoint = |reached: &Reached| Endpoint {
            host: reached.host.clone(),
            ports: reached.ports.clone(),
            addresses: reached.allowed_ips,
        };
        Some(Policy {
            endpoints: endpoints.iter().map(endpoint).collect(),
            unmodelled: unmodelled.clone(),
        })
    }
}

impl Policy {
    /// What a decision about this policy for a sandbox is recorded from.
    pub fn record(&self, node: &str, sandbox: &str, creating: bool) -> Record {
        let reached = |endpoint: &Endpoint| Reached {
            host: endpoint.host.clone(),
            ports: endpoint.ports.clone(),
            allowed_ips: endpoint.addresses,
        };
        Record {
            node: node.to_string(),
            sandbox: sandbox.to_string(),
            advisory: false,
            event: Event::Granted {
                creating,
                endpoints: self.endpoints.iter().map(reached).collect(),
                unmodelled: self.unmodelled.clone(),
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
