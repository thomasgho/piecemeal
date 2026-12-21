//! What a policy lets a sandbox reach, as edges between the sandbox and what the catalog lists.

use super::{Endpoint, Policy};
use crate::catalog::{Catalog, PUBLIC, Role, is_address, normalize_host, release_violation};
use crate::error::{self, Result};
use crate::plan::Edge;
use std::collections::BTreeSet;

/// Names OpenShell resolves to the machine the gateway runs on.
const GATEWAY_HOST_NAMES: [&str; 3] = [
    "host.openshell.internal",
    "host.containers.internal",
    "host.docker.internal",
];
const MAX_WILDCARDS: usize = 100;
/// Every endpoint of a policy is recorded, and the ledger never shrinks.
const MAX_ENDPOINTS: usize = 10_000;

/// Whether a host pattern can match a host. `*` stands for any run of characters, dots
/// included, which is at least everything OpenShell lets it match.
fn matches(pattern: &[u8], host: &[u8]) -> bool {
    let (mut expected, mut read) = (0, 0);
    let mut retry = None;
    while read < host.len() {
        if pattern.get(expected) == Some(&b'*') {
            retry = Some((expected, read));
            expected += 1;
        } else if pattern.get(expected) == Some(&host[read]) {
            expected += 1;
            read += 1;
        } else if let Some((star, from)) = retry {
            retry = Some((star, from + 1));
            expected = star + 1;
            read = from + 1;
        } else {
            return false;
        }
    }
    pattern[expected..].iter().all(|c| *c == b'*')
}

/// A host name of a policy, which may hold wildcards.
struct Pattern(String);

impl Pattern {
    fn read(endpoint: &Endpoint) -> Result<Self> {
        if endpoint.host.is_empty() {
            return error::unresolved("an endpoint names no host, so it leads to any name");
        }
        let Some(pattern) = normalize_host(&endpoint.host, true).map(Self) else {
            return error::unresolved(format!("the host {:?} is not understood", endpoint.host));
        };
        let Self(host) = &pattern;
        if endpoint.sets_allowed_ips {
            // OpenShell then resolves the name with the sandbox's own hosts file.
            return error::unresolved(format!(
                "{host} sets allowed_ips, so the sandbox chooses which address there it reaches"
            ));
        }
        Ok(pattern)
    }

    fn is_wildcard(&self) -> bool {
        self.0.contains('*')
    }

    fn admits(&self, host: &str) -> bool {
        match self.is_wildcard() {
            true => matches(self.0.as_bytes(), host.as_bytes()),
            false => self.0 == host,
        }
    }

    /// The catalog's hosts the pattern admits.
    fn listed_hosts<'a>(&self, catalog: &'a Catalog) -> Result<BTreeSet<&'a str>> {
        let unlisted = |host: &&&str| self.admits(host) && !catalog.lists_host(host);
        if let Some(host) = GATEWAY_HOST_NAMES.iter().find(unlisted) {
            return error::unresolved(format!(
                "{host} is the gateway's own machine, which the catalog does not list"
            ));
        }
        Ok(match self.is_wildcard() {
            true => catalog.hosts().filter(|host| self.admits(host)).collect(),
            false => catalog.entries_for_host(&self.0).collect(),
        })
    }
}

/// The edges for a sandbox that can reach a place with this role.
fn edges_for(role: &Role, sandbox: &str) -> Vec<Edge> {
    let sandbox = || sandbox.to_string();
    match role {
        Role::Source { node } => vec![[node.clone(), sandbox()]],
        Role::Sink { node } => vec![[sandbox(), node.clone()]],
        // A store can be read back by anyone who reaches it, so what is sent to it counts
        // even where the policy allows reading only.
        Role::Store { node } | Role::ReleasePoint { node, .. } => {
            vec![[node.clone(), sandbox()], [sandbox(), node.clone()]]
        }
        Role::Trusted => vec![],
    }
}

/// Adds the edges for a sandbox that can reach an endpoint.
fn add_edges(
    catalog: &Catalog,
    sandbox: &str,
    endpoint: &Endpoint,
    edges: &mut BTreeSet<Edge>,
) -> Result<()> {
    let pattern = Pattern::read(endpoint)?;
    let listed = pattern.listed_hosts(catalog)?;
    for host in &listed {
        for port in &endpoint.ports {
            let Some(role) = catalog.role_of(host, *port) else {
                // Another port of a listed host may serve the same data.
                return error::unresolved(format!(
                    "{host}:{port} is a host the catalog lists, on a port it does not"
                ));
            };
            edges.extend(edges_for(role, sandbox));
        }
    }
    if pattern.is_wildcard() || listed.is_empty() {
        // An unlisted name is taken to be public. An unlisted address is more likely another
        // way to a host the catalog does list.
        let Pattern(host) = &pattern;
        if is_address(host) {
            return error::unresolved(format!(
                "{host} is or could match an address the catalog does not list"
            ));
        }
        edges.insert([sandbox.to_string(), PUBLIC.to_string()]);
    }
    Ok(())
}

/// The edges a policy gives a sandbox. A policy may leave out what an earlier one had. The
/// earlier edges stay in force all the same, until the sandbox is confirmed to be gone.
pub fn edges(catalog: &Catalog, sandbox: &str, policy: &Policy) -> Result<BTreeSet<Edge>> {
    if let Some(reason) = &policy.unknown_reach {
        return error::unresolved(reason.clone());
    }
    let endpoints: BTreeSet<&Endpoint> = policy.endpoints.iter().collect();
    let places: usize = endpoints.iter().map(|endpoint| endpoint.ports.len()).sum();
    if places > MAX_ENDPOINTS {
        let limit = format!("the policy names more than {MAX_ENDPOINTS} hosts and ports");
        return error::invalid(limit);
    }
    let hosts: BTreeSet<&str> = endpoints
        .iter()
        .map(|endpoint| endpoint.host.as_str())
        .collect();
    // Each wildcard host is matched against every host of the catalog.
    if hosts.iter().filter(|host| host.contains('*')).count() > MAX_WILDCARDS {
        let limit = format!("the policy has more than {MAX_WILDCARDS} wildcard hosts");
        return error::invalid(limit);
    }
    let mut edges = BTreeSet::new();
    for endpoint in endpoints {
        add_edges(catalog, sandbox, endpoint, &mut edges)?;
    }
    match release_violation(&catalog.release_points(), sandbox, &edges) {
        Some(reason) => error::unresolved(reason),
        None => Ok(edges),
    }
}

/// The destinations of a policy that the catalog does not list. In a route they are all
/// `public`.
pub fn unlisted_destinations(catalog: &Catalog, policy: &Policy) -> Vec<String> {
    let mut unlisted = BTreeSet::new();
    for endpoint in &policy.endpoints {
        let Ok(pattern) = Pattern::read(endpoint) else {
            continue;
        };
        let listed = pattern.listed_hosts(catalog).unwrap_or_default();
        if pattern.is_wildcard() || listed.is_empty() {
            let Pattern(host) = &pattern;
            unlisted.extend(endpoint.ports.iter().map(|port| format!("{host}:{port}")));
        }
    }
    unlisted.into_iter().collect()
}

#[cfg(test)]
mod tests;
