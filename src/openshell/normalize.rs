use super::{Endpoint, Failure, Policy};
use crate::catalog::{Catalog, Class, PUBLIC, hostname, is_address};
use crate::plan::Edge;
use std::collections::BTreeSet;

/// Names OpenShell resolves to the machine the gateway runs on.
const GATEWAY: [&str; 3] = [
    "host.openshell.internal",
    "host.containers.internal",
    "host.docker.internal",
];
const MAX_WILDCARDS: usize = 1_000;
/// The ledger keeps every endpoint a policy names for good.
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

fn unresolved<T>(reason: String) -> Result<T, Failure> {
    Err(Failure::Unresolved(reason))
}

/// A host as a policy writes it, once it is known to lead only where names can tell.
struct Pattern(String);

impl Pattern {
    fn read(endpoint: &Endpoint) -> Result<Self, Failure> {
        if endpoint.host.is_empty() {
            return unresolved("an endpoint names no host, so it leads to any name".into());
        }
        let Some(pattern) = hostname(&endpoint.host, true).map(Self) else {
            return unresolved(format!("the host {:?} is not understood", endpoint.host));
        };
        let Self(host) = &pattern;
        if endpoint.addresses {
            // OpenShell then resolves the name with the sandbox's own hosts file.
            return unresolved(format!(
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
    fn listed<'a>(&self, catalog: &'a Catalog) -> Result<BTreeSet<&'a str>, Failure> {
        let unlisted = |host: &&&str| self.admits(host) && !catalog.lists(host);
        if let Some(host) = GATEWAY.iter().find(unlisted) {
            return unresolved(format!(
                "{host} is the gateway's own machine, which the catalog does not list"
            ));
        }
        Ok(match self.is_wildcard() {
            true => catalog.hosts().filter(|host| self.admits(host)).collect(),
            false => catalog.hosts_named(&self.0).collect(),
        })
    }
}

/// The edges that reaching a classified place gives a sandbox.
fn granted(class: &Class, sandbox: &str) -> Vec<Edge> {
    let sandbox = || sandbox.to_string();
    match class {
        Class::Source(name) => vec![[name.clone(), sandbox()]],
        Class::Sink(name) => vec![[sandbox(), name.clone()]],
        // A store can be read back by anyone who reaches it, so what is sent to it counts
        // even where the policy allows reading only.
        Class::Store(name) => vec![[name.clone(), sandbox()], [sandbox(), name.clone()]],
        Class::Released { node, .. } => vec![[node.clone(), sandbox()]],
        Class::Trusted => vec![],
    }
}

/// Adds the edges one endpoint gives a sandbox.
fn reach(
    catalog: &Catalog,
    sandbox: &str,
    endpoint: &Endpoint,
    edges: &mut BTreeSet<Edge>,
) -> Result<(), Failure> {
    let pattern = Pattern::read(endpoint)?;
    let listed = pattern.listed(catalog)?;
    for host in &listed {
        for port in &endpoint.ports {
            let Some(class) = catalog.find(host, *port) else {
                // Another port of a classified host may serve the same data.
                return unresolved(format!(
                    "{host}:{port} is a host the catalog lists, on a port it does not"
                ));
            };
            edges.extend(granted(class, sandbox));
        }
    }
    if pattern.is_wildcard() || listed.is_empty() {
        // An unlisted name is taken to be public. An unlisted address is more likely another
        // way to a host the catalog does list.
        let Pattern(host) = &pattern;
        if is_address(host) {
            return unresolved(format!(
                "{host} is or could match an address the catalog does not list"
            ));
        }
        edges.insert([sandbox.to_string(), PUBLIC.to_string()]);
    }
    Ok(())
}

/// What a policy grants a sandbox: an edge for everything it lets the sandbox reach. The
/// edges are added to those in force. What a new policy leaves out stays in force until its
/// removal is confirmed.
pub fn edges(catalog: &Catalog, sandbox: &str, policy: &Policy) -> Result<BTreeSet<Edge>, Failure> {
    if let Some(reason) = &policy.unmodelled {
        return unresolved(reason.clone());
    }
    let endpoints: BTreeSet<&Endpoint> = policy.endpoints.iter().collect();
    if endpoints.len() > MAX_ENDPOINTS {
        let limit = format!("the policy names more than {MAX_ENDPOINTS} endpoints");
        return Err(Failure::Invalid(limit));
    }
    let hosts: BTreeSet<&str> = endpoints
        .iter()
        .map(|endpoint| endpoint.host.as_str())
        .collect();
    // Each wildcard host is matched against every host of the catalog.
    if hosts.iter().filter(|host| host.contains('*')).count() > MAX_WILDCARDS {
        let limit = format!("the policy has more than {MAX_WILDCARDS} wildcard hosts");
        return Err(Failure::Invalid(limit));
    }
    let mut edges = BTreeSet::new();
    for endpoint in endpoints {
        reach(catalog, sandbox, endpoint, &mut edges)?;
    }
    match beyond_release(catalog, sandbox, &edges) {
        Some(reason) => unresolved(reason),
        None => Ok(edges),
    }
}

/// What was released was reviewed for one sink. A sandbox that reads it may send there and
/// nowhere else: not to another sink, and not to a store that another sandbox reads. Why
/// these edges would let it, if they would. The kernel cannot hold this, since to it what
/// was released is a node like any other that holds no secret.
pub fn beyond_release(catalog: &Catalog, sandbox: &str, edges: &BTreeSet<Edge>) -> Option<String> {
    let reads = |node: &str| edges.contains(&[node.to_string(), sandbox.to_string()]);
    let (_, sink) = (catalog.released().into_iter()).find(|(node, _)| reads(node))?;
    let elsewhere = |[from, to]: &&Edge| from == sandbox && to != sink;
    let [_, other] = edges.iter().find(elsewhere)?;
    Some(format!(
        "a sandbox that reads what was released for {sink} may send to {sink} only, and this \
         would let {sandbox} reach {other}"
    ))
}

/// The destinations of a policy that the catalog does not list, which is what `public`
/// stands for in a route through this policy.
pub fn unlisted(catalog: &Catalog, policy: &Policy) -> Vec<String> {
    let mut unlisted = BTreeSet::new();
    for endpoint in &policy.endpoints {
        let Ok(pattern) = Pattern::read(endpoint) else {
            continue;
        };
        let listed = pattern.listed(catalog).unwrap_or_default();
        if pattern.is_wildcard() || listed.is_empty() {
            let Pattern(host) = &pattern;
            unlisted.extend(endpoint.ports.iter().map(|port| format!("{host}:{port}")));
        }
    }
    unlisted.into_iter().collect()
}

#[cfg(test)]
mod tests;
