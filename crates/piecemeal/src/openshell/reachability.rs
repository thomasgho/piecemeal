use super::{Endpoint, Policy};
use crate::catalog::{Catalog, PUBLIC, Role, is_address, normalize_host, release_violation};
use crate::error::{self, Result};
use crate::graph::Edge;
use std::collections::BTreeSet;
use wildmatch::WildMatch;

const GATEWAY_HOST_NAMES: [&str; 3] = [
    "host.openshell.internal",
    "host.containers.internal",
    "host.docker.internal",
];
const MAX_WILDCARDS: usize = 100;
const MAX_ENDPOINTS: usize = 10_000;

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
        if self.is_wildcard() {
            WildMatch::new(&self.0).matches(host)
        } else {
            self.0 == host
        }
    }

    fn listed_hosts<'a>(&self, catalog: &'a Catalog) -> Result<BTreeSet<&'a str>> {
        if let Some(host) = GATEWAY_HOST_NAMES
            .iter()
            .find(|host| self.admits(host) && !catalog.lists_host(host))
        {
            return error::unresolved(format!(
                "{host} is the gateway's own machine, which the catalog does not list"
            ));
        }
        Ok(if self.is_wildcard() {
            catalog.hosts().filter(|host| self.admits(host)).collect()
        } else {
            catalog.entries_for_host(&self.0).collect()
        })
    }
}

fn edges_for(role: &Role, sandbox: &str) -> Vec<Edge> {
    let sandbox = || sandbox.to_string();
    match role {
        Role::Source { node } => vec![[node.clone(), sandbox()]],
        Role::Sink { node } => vec![[sandbox(), node.clone()]],
        // A policy that allows reading may allow writing too.
        Role::Store { node } | Role::ReleasePoint { node, .. } => {
            vec![[node.clone(), sandbox()], [sandbox(), node.clone()]]
        }
        Role::Trusted => vec![],
    }
}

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
                return error::unresolved(format!(
                    "{host}:{port} is a host the catalog lists, on a port it does not"
                ));
            };
            edges.extend(edges_for(role, sandbox));
        }
    }
    if pattern.is_wildcard() || listed.is_empty() {
        let Pattern(host) = &pattern;
        // An unlisted address may be another way to a listed host.
        if is_address(host) {
            return error::unresolved(format!(
                "{host} is or could match an address the catalog does not list"
            ));
        }
        edges.insert([sandbox.to_string(), PUBLIC.to_string()]);
    }
    Ok(())
}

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
