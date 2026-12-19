use super::{Endpoint, Failure, Policy};
use crate::catalog::{Catalog, Class, PUBLIC, hostname, is_address, is_plain_address};
use crate::plan::{Edge, Origin, Plan, alike, validate_name};
use std::collections::BTreeSet;

/// Names OpenShell resolves to the machine the gateway runs on.
const GATEWAY: [&str; 3] = [
    "host.openshell.internal",
    "host.containers.internal",
    "host.docker.internal",
];
const MAX_WILDCARDS: usize = 1_000;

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

fn reach(
    catalog: &Catalog,
    sandbox: &str,
    endpoint: &Endpoint,
    edges: &mut BTreeSet<Edge>,
) -> Result<(), Failure> {
    if endpoint.host.is_empty() {
        return unresolved("an endpoint names no host, so it leads to any name".into());
    }
    let Some(pattern) = hostname(&endpoint.host, true) else {
        return unresolved(format!("the host {:?} is not understood", endpoint.host));
    };
    if endpoint.addresses {
        // OpenShell then resolves the name with the sandbox's own hosts file.
        return unresolved(format!(
            "{pattern} sets allowed_ips, so the sandbox chooses which address there it reaches"
        ));
    }
    let wildcard = pattern.contains('*');
    if is_address(&pattern) && (wildcard || !is_plain_address(&pattern)) {
        return unresolved(format!(
            "{pattern} could be an address, and is not four decimal numbers"
        ));
    }
    let admits = |host: &str| {
        if wildcard {
            matches(pattern.as_bytes(), host.as_bytes())
        } else {
            pattern == host
        }
    };
    if let Some(host) = GATEWAY
        .iter()
        .find(|host| admits(host) && !catalog.lists(host))
    {
        return unresolved(format!(
            "{host} is the gateway's own machine, which the catalog does not list"
        ));
    }

    let sandbox = || sandbox.to_string();
    let listed: BTreeSet<&str> = if wildcard {
        catalog.hosts().filter(|host| admits(host)).collect()
    } else {
        catalog.hosts_named(&pattern).collect()
    };
    for host in &listed {
        for port in &endpoint.ports {
            let Some(class) = catalog.find(host, *port) else {
                // Another port of a classified host may serve the same data.
                return unresolved(format!(
                    "{host}:{port} is a host the catalog lists, on a port it does not"
                ));
            };
            match class {
                Class::Source(name) => _ = edges.insert([name.clone(), sandbox()]),
                Class::Sink(name) => _ = edges.insert([sandbox(), name.clone()]),
                // A store can be read back by anyone who reaches it, so what is sent to it
                // counts even where the policy allows reading only.
                Class::Store(name) => {
                    edges.insert([name.clone(), sandbox()]);
                    edges.insert([sandbox(), name.clone()]);
                }
                Class::Trusted => {}
            }
        }
    }
    if wildcard || listed.is_empty() {
        // An unlisted name is taken to be public. An unlisted address is more likely another
        // way to a host the catalog does list.
        if is_address(&pattern) {
            return unresolved(format!("{pattern} is an address the catalog does not list"));
        }
        edges.insert([sandbox(), PUBLIC.to_string()]);
    }
    Ok(())
}

pub(crate) fn edges(
    catalog: &Catalog,
    sandbox: &str,
    policy: &Policy,
) -> Result<BTreeSet<Edge>, Failure> {
    if policy.middlewares {
        return unresolved("network_middlewares can pass traffic on and are not modelled".into());
    }
    let endpoints: BTreeSet<&Endpoint> = policy.endpoints.iter().collect();
    let wildcards = endpoints
        .iter()
        .filter(|endpoint| endpoint.host.contains('*'));
    if wildcards.count() > MAX_WILDCARDS {
        let limit = format!("the policy has more than {MAX_WILDCARDS} wildcard hosts");
        return Err(Failure::Invalid(limit));
    }
    let mut edges = BTreeSet::new();
    for endpoint in endpoints {
        reach(catalog, sandbox, endpoint, &mut edges)?;
    }
    Ok(edges)
}

/// The plan that grants a sandbox what its policy lets it reach, or none if that is nothing.
/// The grants are added to those in force. What a new policy leaves out stays in force
/// until its removal is confirmed.
pub fn plan(
    catalog: &Catalog,
    sandbox: &str,
    fresh: bool,
    policy: &Policy,
) -> Result<(Origin, Option<Plan>), Failure> {
    let named = |pick: fn(&Class) -> Option<&String>| -> Vec<String> {
        catalog.classes().filter_map(pick).cloned().collect()
    };
    let sources = named(|class| match class {
        Class::Source(name) => Some(name),
        _ => None,
    });
    let mut sinks = named(|class| match class {
        Class::Sink(name) => Some(name),
        _ => None,
    });
    sinks.push(PUBLIC.to_string());
    let mut nodes = named(|class| match class {
        Class::Store(name) => Some(name),
        _ => None,
    });

    validate_name(sandbox).map_err(Failure::Invalid)?;
    let taken = sources.iter().chain(&sinks).chain(&nodes);
    if let Some(other) = taken.into_iter().find(|name| alike(name) == alike(sandbox)) {
        return Err(Failure::Invalid(format!(
            "the sandbox name {sandbox} is too close to {other}, which the catalog names"
        )));
    }
    nodes.push(sandbox.to_string());

    let origin = Origin {
        catalog: catalog.digest().to_string(),
        sandbox: sandbox.to_string(),
        fresh,
    };
    let edges = edges(catalog, sandbox, policy)?;
    if edges.is_empty() {
        return Ok((origin, None));
    }
    let edges = edges.into_iter().collect();
    let plan = Plan::adding(sources, sinks, nodes, edges, origin.clone());
    Ok((origin, Some(plan.map_err(Failure::Invalid)?)))
}

#[cfg(test)]
mod tests;
