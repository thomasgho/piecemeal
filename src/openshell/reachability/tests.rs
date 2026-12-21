use super::super::Policy;
use super::{edges, matches};
use crate::catalog::{Catalog, PUBLIC, Role};
use crate::decider::Grant;
use crate::error::{Error, ErrorKind, Result};
use crate::plan::{Edge, ExpectedNode, GrantContext, Plan};
use std::collections::BTreeSet;

const CATALOG: &str = include_str!("../../../examples/release/piecemeal.yaml");
const WRITER: &str = include_str!("../../../examples/release/writer.yaml");
const PUBLISHER: &str = include_str!("../../../examples/release/publisher.yaml");

fn is_unresolved(error: &Error) -> bool {
    error.kind() == ErrorKind::Unresolved
}

fn catalog() -> Catalog {
    Catalog::read(CATALOG.as_bytes()).unwrap()
}

fn plan(
    catalog: &Catalog,
    sandbox: &str,
    expected_node: ExpectedNode,
    policy: &Policy,
) -> Result<(GrantContext, Option<Plan>)> {
    let grant = Grant {
        subject: sandbox.to_string(),
        expected_node,
        typed_by_person: true,
        edges: edges(catalog, sandbox, policy)?.into_iter().collect(),
        basis: None,
        always_record: false,
    };
    grant.plan(catalog)
}

fn policy(endpoints: &str) -> Policy {
    let text = format!("version: 1\nnetwork_policies:\n  rule:\n    endpoints: [{endpoints}]\n");
    Policy::read(text.as_bytes()).unwrap()
}

fn reached(endpoints: &str) -> Result<Vec<String>> {
    let edges = edges(&catalog(), "box", &policy(endpoints))?;
    Ok(edges
        .iter()
        .map(|[from, to]| format!("{from}>{to}"))
        .collect())
}

#[test]
fn the_release_policies_become_the_edges_of_the_release_plan() {
    let read = |text: &str| Policy::read(text.as_bytes()).unwrap();
    let edge = |from: &str, to: &str| [from.to_string(), to.to_string()];
    assert_eq!(
        edges(&catalog(), "writer", &read(WRITER)).unwrap(),
        BTreeSet::from([
            edge("customer-data", "writer"),
            edge("docs", "writer"),
            edge("writer", "docs"),
        ])
    );
    assert_eq!(
        edges(&catalog(), "publisher", &read(PUBLISHER)).unwrap(),
        BTreeSet::from([
            edge("docs", "publisher"),
            edge("publisher", "docs"),
            edge("publisher", "release-collector"),
        ])
    );
    let (origin, built) = plan(&catalog(), "writer", ExpectedNode::New, &read(WRITER)).unwrap();
    let built = built.unwrap();
    assert_eq!(built.sources, ["customer-data"]);
    assert_eq!(built.sinks, ["release-collector", PUBLIC]);
    assert_eq!(built.context(), Some(&origin));
    assert_eq!(origin.subject, "writer");
    assert_eq!(origin.catalog, catalog().text());
    let (_, idle) = plan(
        &catalog(),
        "idle",
        ExpectedNode::Existing,
        &read("version: 1"),
    )
    .unwrap();
    assert!(idle.is_none());
}

#[test]
fn each_destination_is_classified_by_the_catalog() {
    let store = "{host: docs.internal.test, port: 443, access: read-only, protocol: rest, \
                 enforcement: enforce}";
    let all = vec![
        "box>docs",
        "box>public",
        "box>release-collector",
        "customer-data>box",
        "docs>box",
    ];
    for (endpoints, expected) in [
        (
            "{host: customers.internal.test, port: 443}",
            vec!["customer-data>box"],
        ),
        (
            "{host: Customers.Internal.Test., ports: [443]}",
            vec!["customer-data>box"],
        ),
        (
            "{host: customers.internal.test, ports: [443], port: 443}",
            vec!["customer-data>box"],
        ),
        (store, vec!["box>docs", "docs>box"]),
        (
            "{host: collector.public.test, port: 443}",
            vec!["box>release-collector"],
        ),
        (
            "{host: inference.internal.test, port: 443, tls: skip}",
            vec![],
        ),
        ("{host: example.com, port: 443}", vec!["box>public"]),
        (
            "{host: example.com, ports: [80, 443], allowed_ips: []}",
            vec!["box>public"],
        ),
        ("{host: 10.0.0.5.nip.io, port: 443}", vec!["box>public"]),
        ("{host: '*.example.com', port: 443}", vec!["box>public"]),
        (
            "{host: '*.internal.test', port: 443}",
            vec!["box>docs", "box>public", "customer-data>box", "docs>box"],
        ),
        ("{host: '**.test', port: 443}", all.clone()),
        (
            "{host: 'c*.*.test', port: 443}",
            vec!["box>public", "box>release-collector", "customer-data>box"],
        ),
        (
            "{host: 'docs*.internal.test', port: 443}",
            vec!["box>docs", "box>public", "docs>box"],
        ),
        (
            "{host: 'DOCS.*.test', port: 443}",
            vec!["box>docs", "box>public", "docs>box"],
        ),
        ("{host: 'inference.*.test', port: 443}", vec!["box>public"]),
    ] {
        assert_eq!(reached(endpoints).unwrap(), expected, "{endpoints}");
    }
}

#[test]
fn a_destination_that_cannot_be_classified_is_never_guessed() {
    for (endpoints, reason) in [
        (
            "{host: customers.internal.test, port: 8443}",
            "on a port it does not",
        ),
        (
            "{host: customers.internal.test, ports: [443, 8443]}",
            "on a port it does not",
        ),
        (
            "{host: customers.internal.test, port: 443, ports: [80]}",
            "on a port it does not",
        ),
        (
            "{host: customers.internal.test, ports: [443], port: 80}",
            "on a port it does not",
        ),
        (
            "{host: '*.internal.test', port: 80}",
            "on a port it does not",
        ),
        ("{allowed_ips: [10.0.0.0/8], port: 443}", "names no host"),
        (
            "{host: inference.internal.test, port: 443, allowed_ips: [10.0.0.0/8]}",
            "sets allowed_ips",
        ),
        (
            "{host: '*.evil.example.com', port: 443, allowed_ips: [10.0.0.0/8]}",
            "sets allowed_ips",
        ),
        (
            "{host: example.com, port: 443, allowed_ips: [203.0.113.7]}",
            "sets allowed_ips",
        ),
        ("{host: 10.0.5.20, port: 443}", "could match an address"),
        ("{host: '167772180', port: 443}", "could match an address"),
        ("{host: '0x0a000514', port: 443}", "could match an address"),
        ("{host: '10.0.0.*', port: 443}", "could match an address"),
        ("{host: '*.*.*.*', port: 443}", "could match an address"),
        ("{host: '**.0.5', port: 443}", "could match an address"),
        ("{host: '1*.0.0.5', port: 443}", "could match an address"),
        ("{host: '10.0.0.2*', port: 443}", "could match an address"),
        ("{host: 'x.0*f', port: 443}", "could match an address"),
        ("{host: 'x.*f', port: 443}", "could match an address"),
        (
            "{host: 'api.example.*', port: 443}",
            "could match an address",
        ),
        (
            "{host: host.openshell.internal, port: 443}",
            "the gateway's own machine",
        ),
        (
            "{host: host.docker.internal, port: 8080}",
            "the gateway's own machine",
        ),
        (
            "{host: '*.containers.internal', port: 80}",
            "the gateway's own machine",
        ),
        (
            "{host: '**.internal', port: 443}",
            "the gateway's own machine",
        ),
        ("{host: '[::1]', port: 443}", "is not understood"),
        ("{host: 'caf\u{e9}.test', port: 443}", "is not understood"),
        ("{host: 'example.com/path', port: 443}", "is not understood"),
    ] {
        match reached(endpoints) {
            Err(found) if is_unresolved(&found) => {
                assert!(found.to_string().contains(reason), "{found}")
            }
            other => panic!("{endpoints}: {other:?}"),
        }
    }
    let middleware = "version: 1\nnetwork_middlewares: {audit: {}}\n";
    let relayed = Policy::read(middleware.as_bytes()).unwrap();
    assert!(matches!(
        edges(&catalog(), "box", &relayed),
        Err(error) if is_unresolved(&error)
    ));
    let anywhere = policy("{host: example.com, port: 443}");
    for name in ["docs", "Public", "customer_data", "customerdata", "a b"] {
        let invalid = plan(&catalog(), name, ExpectedNode::New, &anywhere);
        assert_eq!(invalid.err().unwrap().kind(), ErrorKind::Invalid, "{name}");
        let idle = Policy::read(&b"version: 1"[..]).unwrap();
        let invalid = plan(&catalog(), name, ExpectedNode::New, &idle);
        assert_eq!(invalid.err().unwrap().kind(), ErrorKind::Invalid, "{name}");
    }

    let wildcards: Vec<_> = (0..1001)
        .map(|n| format!("{{host: '*.w{n}.test', port: 443}}"))
        .collect();
    let many = edges(&catalog(), "box", &policy(&wildcards.join(", ")));
    assert_eq!(many.unwrap_err().kind(), ErrorKind::Invalid);
}

/// What was released for a sink is a node that holds no secret. Who reads it may send to
/// that sink and nowhere else.
#[test]
fn a_reader_of_what_was_released_may_send_to_its_sink_only() {
    let serving = CATALOG.replace(
        "    endpoint: https://collector.public.test:443",
        "    endpoint: https://collector.public.test:443\n    releases: https://releases.internal.test",
    );
    let serving = serving.replace(
        "sinks:",
        "sinks:\n  other:\n    endpoint: https://other.public.test",
    );
    let catalog = Catalog::read(serving.as_bytes()).unwrap();
    let reached = |hosts: &[&str]| {
        let endpoints: Vec<_> = hosts
            .iter()
            .map(|host| format!("{{host: '{host}', port: 443}}"))
            .collect();
        edges(&catalog, "box", &policy(&endpoints.join(", ")))
    };
    let edge = |from: &str, to: &str| [from.to_string(), to.to_string()];
    let served = "release-collector.releases";
    let released = [edge(served, "box"), edge("box", served)];
    let sent = edge("box", "release-collector");
    let both = ["releases.internal.test", "collector.public.test"];
    let mut all = BTreeSet::from(released.clone());
    all.insert(sent);
    assert_eq!(reached(&both).unwrap(), all);
    assert_eq!(reached(&both[..1]).unwrap(), BTreeSet::from(released));
    // A trusted host keeps nothing, so it is no way on.
    assert!(reached(&["releases.internal.test", "inference.internal.test"]).is_ok());
    for (beyond, reason) in [
        ("docs.internal.test", "reach docs"),
        ("other.public.test", "reach other"),
        ("example.com", "reach public"),
        ("*.public.test", "reach"),
    ] {
        match reached(&["releases.internal.test", "collector.public.test", beyond]) {
            Err(found) if is_unresolved(&found) => {
                let found = found.to_string();
                assert!(
                    found.contains("may send to release-collector only"),
                    "{found}"
                );
                assert!(found.contains(reason), "{found}");
            }
            other => panic!("{beyond}: {other:?}"),
        }
    }
    // Whether a reader of a secret may have it too is the kernel's to decide.
    let insider = reached(&["releases.internal.test", "customers.internal.test"]);
    assert_eq!(insider.unwrap().len(), 3);
    // Two sinks' releases may not be read together, whichever is listed first.
    let other = serving.replace(
        "endpoint: https://other.public.test",
        "endpoint: https://other.public.test\n    releases: https://a-releases.internal.test",
    );
    let catalog = Catalog::read(other.as_bytes()).unwrap();
    for sink in [
        "collector.public.test",
        "other.public.test",
        "inference.internal.test",
    ] {
        let hosts = ["releases.internal.test", "a-releases.internal.test", sink];
        let endpoints: Vec<_> = (hosts.iter())
            .map(|host| format!("{{host: '{host}', port: 443}}"))
            .collect();
        let both = edges(&catalog, "box", &policy(&endpoints.join(", ")));
        assert_eq!(both.unwrap_err().kind(), ErrorKind::Unresolved);
    }
}

#[test]
fn a_gateway_name_or_an_address_the_catalog_lists_is_classified() {
    let listed = CATALOG.replace(
        "trusted:",
        "trusted:\n  - http://host.openshell.internal:8080\n  - https://10.0.5.20",
    );
    let catalog = Catalog::read(listed.as_bytes()).unwrap();
    for endpoint in [
        "{host: host.openshell.internal, port: 8080}",
        "{host: 10.0.5.20, port: 443}",
    ] {
        assert_eq!(
            edges(&catalog, "box", &policy(endpoint)).unwrap(),
            BTreeSet::new()
        );
    }
    let other = policy("{host: host.openshell.internal, port: 443}");
    assert!(matches!(
        edges(&catalog, "box", &other),
        Err(error) if is_unresolved(&error)
    ));
}

#[test]
fn a_policy_openshell_would_not_read_is_refused() {
    let endpoint = |fields: &str| {
        format!("version: 1\nnetwork_policies: {{r: {{endpoints: [{{{fields}}}]}}}}")
    };
    let long = endpoint(&format!("host: {}, port: 443", "a".repeat(301)));
    for (text, reason) in [
        ("version: 2".to_string(), "unsupported policy version"),
        (
            "network_policies: {}".to_string(),
            "missing field `version`",
        ),
        ("version: 1\nextra: 1".to_string(), "unknown field"),
        (
            "version: 1\nendpoint_settings: [{host: a.test, port: 1}]".to_string(),
            "middleware file",
        ),
        (
            "version: 1\nnetwork_policies: {r: {endpoint: []}}".to_string(),
            "unknown field",
        ),
        (
            "version: 1\nnetwork_policies: {r: {}, r: {}}".to_string(),
            "appears twice",
        ),
        (endpoint("hosts: a, port: 443"), "unknown field `hosts`"),
        (endpoint("host: a, host: b, port: 443"), "appears twice"),
        (endpoint("host: a.test, port: 70000"), "invalid value"),
        (endpoint("host: a.test"), "names no port"),
        (endpoint("host: a.test, port: 0"), "names no port"),
        (endpoint("host: a.test, ports: []"), "names no port"),
        (endpoint("host: null, port: 443"), "expected a string"),
        (endpoint("host: true, port: 443"), "expected a string"),
        (endpoint("host: 1e3, port: 443"), "expected a string"),
        (endpoint("host: 167772180, port: 443"), "expected a string"),
        (long, "exceeds 300 bytes"),
    ] {
        let error = Policy::read(text.as_bytes()).unwrap_err();
        assert!(error.to_string().contains(reason), "{text}: {error}");
    }
}

/// A small generator, so that a failure can be reproduced from its seed.
struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        let step = self.0.wrapping_mul(6364136223846793005);
        self.0 = step.wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % bound
    }

    fn pick<'a>(&mut self, choices: &[&'a str]) -> &'a str {
        choices[self.below(choices.len())]
    }
}

/// What a pattern admits, worked out the slow way and apart from `matches`. It shares the
/// reading of `*` as any run of characters. That reading is checked against OpenShell's
/// own, narrower one in `any_run_covers_what_openshell_matches`.
fn admits(pattern: &str, host: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == host,
        Some((before, after)) => {
            let rest = host.strip_prefix(before);
            rest.is_some_and(|rest| (0..=rest.len()).any(|cut| admits(after, &rest[cut..])))
        }
    }
}

/// OpenShell's matching as its documentation gives it: `*` within one label, `**` as a whole
/// first label for one or more labels.
fn openshell_admits(pattern: &str, host: &str) -> bool {
    let label = |pattern: &str, label: &str| !label.contains('.') && admits(pattern, label);
    match pattern.split_once('.') {
        Some(("**", rest)) => {
            let cuts = host.match_indices('.').map(|(at, _)| at);
            cuts.into_iter()
                .any(|at| openshell_admits(rest, &host[at + 1..]))
        }
        Some((first, rest)) => host
            .split_once('.')
            .is_some_and(|(head, tail)| label(first, head) && openshell_admits(rest, tail)),
        None => label(pattern, host),
    }
}

#[test]
fn any_run_covers_what_openshell_matches() {
    let alphabet = ["a", "b", ".", "*"];
    let mut words = vec![String::new()];
    for _ in 0..5 {
        let longer = |word: &String| alphabet.map(|c| format!("{word}{c}"));
        let next: Vec<String> = words.iter().flat_map(longer).collect();
        words.extend(next);
    }
    words.sort();
    words.dedup();
    let hosts: Vec<_> = words.iter().filter(|word| !word.contains('*')).collect();
    let mut covered = 0;
    for pattern in &words {
        for host in &hosts {
            let found = matches(pattern.as_bytes(), host.as_bytes());
            assert_eq!(found, admits(pattern, host), "{pattern} {host}");
            if openshell_admits(pattern, host) {
                assert!(found, "{pattern} {host}");
                covered += 1;
            }
        }
    }
    assert!(covered > 1_000, "{covered}");
}

const HOSTS: [&str; 10] = [
    "customers.internal.test",
    "docs.internal.test",
    "collector.public.test",
    "inference.internal.test",
    "example.com",
    "api.example.com",
    "internal.test",
    "x.docs.internal.test",
    "test",
    "more.test",
];
const PATTERNS: [&str; 12] = [
    "*.internal.test",
    "**.test",
    "*.example.com",
    "*.public.test",
    "d*.internal.test",
    "*s.internal.test",
    "**.internal.test",
    "collector.*.test",
    "*-api.example.com",
    "c*.*.test",
    "docs*.internal.test",
    "*.*.test",
];
const PORTS: [u16; 3] = [80, 443, 8443];
const CATALOGS: [(&str, &str); 3] = [
    ("default: public", "default: public"),
    (
        "trusted:",
        "trusted:\n  - http://docs.internal.test\n  - https://more.test:8443",
    ),
    (
        "sinks:",
        "sinks:\n  mirror: {endpoint: 'http://collector.public.test:80'}",
    ),
];

fn endpoint(random: &mut Random) -> (String, Vec<u16>) {
    let host = if random.below(3) == 0 {
        random.pick(&PATTERNS)
    } else {
        random.pick(&HOSTS)
    };
    let host = if random.below(5) == 0 {
        host.to_uppercase()
    } else {
        host.to_string()
    };
    let mut ports = vec![PORTS[random.below(2)]];
    if random.below(4) == 0 {
        ports.push(PORTS[random.below(3)]);
    }
    (host, ports)
}

fn written(endpoints: &[(String, Vec<u16>)]) -> Policy {
    let items: Vec<_> = endpoints
        .iter()
        .enumerate()
        .map(
            |(index, (host, ports))| match (index % 2, ports.as_slice()) {
                (0, [port]) => format!("{{host: '{host}', port: {port}}}"),
                (0, [port, rest @ ..]) => {
                    format!("{{port: {port}, host: '{host}', ports: {rest:?}}}")
                }
                _ => format!("{{host: '{host}', ports: {ports:?}}}"),
            },
        )
        .collect();
    policy(&items.join(", "))
}

#[test]
fn every_connection_a_policy_admits_is_covered_by_an_edge() {
    let mut random = Random(1);
    let (mut resolved, mut refused) = (0, 0);
    let catalogs = CATALOGS.map(|(old, new)| {
        assert!(CATALOG.contains(old));
        Catalog::read(CATALOG.replacen(old, new, 1).as_bytes()).unwrap()
    });
    for round in 0..20_000 {
        let catalog = &catalogs[round % catalogs.len()];
        let endpoints: Vec<_> = (0..1 + random.below(4))
            .map(|_| endpoint(&mut random))
            .collect();
        let admitted = |pattern: &str, host: &str| admits(&pattern.to_lowercase(), host);
        let Ok(edges) = edges(catalog, "box", &written(&endpoints)) else {
            // A refusal must have a cause: some admitted connection to a listed host on a
            // port the catalog does not list.
            let cause = endpoints.iter().any(|(pattern, ports)| {
                let unlisted = |host: &&str| {
                    catalog.lists_host(host)
                        && !ports
                            .iter()
                            .all(|port| catalog.role_of(host, *port).is_some())
                };
                HOSTS
                    .iter()
                    .filter(|host| admitted(pattern, host))
                    .any(unlisted)
            });
            assert!(cause, "round {round}: {endpoints:?}");
            refused += 1;
            continue;
        };
        resolved += 1;
        let edge = |from: &str, to: &str| -> Edge { [from.to_string(), to.to_string()] };
        for (pattern, ports) in &endpoints {
            for host in HOSTS.iter().filter(|host| admitted(pattern, host)) {
                for port in ports {
                    let needed = match catalog.role_of(host, *port) {
                        Some(Role::Source { node: name }) => vec![edge(name, "box")],
                        Some(Role::Sink { node: name }) => vec![edge("box", name)],
                        Some(Role::Store { node: name }) => {
                            vec![edge(name, "box"), edge("box", name)]
                        }
                        Some(Role::ReleasePoint { node, .. }) => {
                            vec![edge(node, "box"), edge("box", node)]
                        }
                        Some(Role::Trusted) => vec![],
                        None => vec![edge("box", PUBLIC)],
                    };
                    for edge in needed {
                        assert!(
                            edges.contains(&edge),
                            "round {round}: {endpoints:?} {edge:?}"
                        );
                    }
                }
            }
        }

        // Adding an endpoint never takes an edge away, and their order does not matter.
        let mut more = endpoints.clone();
        more.push(endpoint(&mut random));
        if let Ok(wider) = super::edges(catalog, "box", &written(&more)) {
            assert!(edges.is_subset(&wider), "round {round}: {more:?}");
        }
        let mut reversed = endpoints.clone();
        reversed.reverse();
        let same = super::edges(catalog, "box", &written(&reversed)).unwrap();
        assert_eq!(same, edges, "round {round}: {endpoints:?}");
    }
    assert!(resolved > 5_000 && refused > 1_000, "{resolved} {refused}");
}
