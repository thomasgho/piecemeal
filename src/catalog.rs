//! The catalog: which role each place has that a fleet can reach.

use crate::error::{self, Error, Result};
use crate::plan::{Edge, similarity_key, validate_name};
use crate::yaml::{self, PlainString, limited_list, limited_map};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::net::Ipv4Addr;

const MAX_INPUT: u64 = 1024 * 1024;

/// The sink that stands for every place the catalog does not list.
pub const PUBLIC: &str = "public";

/// A host name and a port.
pub type Place = (String, u16);

/// What a listed place is to the fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Role {
    /// Holds a secret.
    Source { node: String },
    /// Can be written and read back, so it passes on what it is sent.
    Store { node: String },
    /// Outside. No secret may reach it.
    Sink { node: String },
    /// Serves files that were released for `sink`. Whoever reads them may send to that sink
    /// only. The place itself is treated as a store, since a policy that allows reading may
    /// also allow writing.
    ReleasePoint { node: String, sink: String },
    /// May receive secrets and is assumed to pass nothing on. It is not a node.
    Trusted,
}

impl Role {
    /// The node the place belongs to.
    pub fn node(&self) -> Option<&str> {
        match self {
            Self::Source { node }
            | Self::Store { node }
            | Self::Sink { node }
            | Self::ReleasePoint { node, .. } => Some(node),
            Self::Trusted => None,
        }
    }
}

/// The node of a place that serves released files, and the sink they were released for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePoint {
    pub node: String,
    pub sink: String,
}

/// Why a node with these edges could pass on released files to somewhere else than the sink
/// they were reviewed for, if it could. The kernel does not check this: to it a release point
/// is a store like any other.
pub fn release_violation(
    release_points: &[ReleasePoint],
    node: &str,
    edges: &BTreeSet<Edge>,
) -> Option<String> {
    let reads = |from: &str| edges.contains(&[from.to_string(), node.to_string()]);
    let mut read = release_points.iter().filter(|point| reads(&point.node));
    read.find_map(|point| {
        let allowed = [&point.sink, &point.node];
        let is_violation = |[from, to]: &&Edge| from == node && !allowed.contains(&to);
        let [_, other] = edges.iter().find(is_violation)?;
        Some(format!(
            "a sandbox that reads what was released for {sink} may send to {sink} only, and with \
             this {node} could read it and reach {other}",
            sink = point.sink
        ))
    })
}

/// The role of each place a fleet can reach. A catalog grants nothing.
#[derive(Debug)]
pub struct Catalog {
    fleet: String,
    places: BTreeMap<Place, Role>,
    /// The same for the same content, however the file is laid out. A ledger keeps it.
    text: String,
}

/// What `Catalog::text` is made from.
#[derive(Serialize, Deserialize)]
struct RecordedCatalog {
    fleet: String,
    places: Vec<RecordedPlace>,
}

#[derive(Serialize, Deserialize)]
struct RecordedPlace {
    host: String,
    port: u16,
    #[serde(flatten)]
    role: Role,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogFile {
    version: u32,
    fleet: PlainString,
    #[serde(deserialize_with = "limited_map")]
    secret: BTreeMap<String, SecretEntry>,
    #[serde(default, deserialize_with = "limited_map")]
    stores: BTreeMap<String, StoreEntry>,
    #[serde(default, deserialize_with = "limited_map")]
    sinks: BTreeMap<String, SinkEntry>,
    #[serde(default, deserialize_with = "limited_list")]
    trusted: Vec<PlainString>,
    default: PlainString,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretEntry {
    endpoint: PlainString,
    /// Other places with the same data, such as a second service for it, or where it was
    /// before.
    #[serde(default, deserialize_with = "limited_list")]
    also: Vec<PlainString>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SinkEntry {
    endpoint: PlainString,
    /// Where files that were released for this sink are served.
    #[serde(default)]
    releases: Option<PlainString>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreEntry {
    kind: PlainString,
    endpoint: PlainString,
    #[serde(default, deserialize_with = "limited_list")]
    also: Vec<PlainString>,
}

/// A host name in the spelling it is compared in: lower case, without final dots. None if it
/// holds anything but letters, digits, dots, hyphens and, if allowed, `*`.
pub fn normalize_host(text: &str, allow_wildcard: bool) -> Option<String> {
    let host = text.trim_end_matches('.').to_ascii_lowercase();
    let allowed = |c: u8| {
        c.is_ascii_alphanumeric() || c == b'.' || c == b'-' || (allow_wildcard && c == b'*')
    };
    (!host.is_empty() && host.bytes().all(allowed)).then_some(host)
}

/// Whether a host is an address in some spelling, or a pattern that could match one. No
/// registered name ends in a label of digits. Resolvers also read a `0x` label as a number.
pub fn is_address(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or(host);
    let numeric = |c: u8| c.is_ascii_digit() || c == b'*';
    let starts = |start: &str| last.starts_with(start);
    last.bytes().all(numeric) || starts("0x") || starts("0*") || starts("*")
}

/// An address is compared only as four decimal numbers, the spelling every reader agrees on.
pub fn is_plain_address(host: &str) -> bool {
    host.parse::<Ipv4Addr>().is_ok()
}

impl CatalogFile {
    fn check(&self) -> Result<()> {
        if self.version != 1 {
            return error::invalid(format!("unsupported catalog version {}", self.version));
        }
        if self.default.0 != PUBLIC {
            return error::invalid(format!("default must be {PUBLIC}"));
        }
        validate_name(&self.fleet.0)?;
        if self.secret.is_empty() {
            return error::invalid("the catalog names no secret");
        }
        match self.stores.iter().find(|(_, store)| store.kind.0 != "git") {
            Some((name, store)) => {
                error::invalid(format!("{name} has the unknown kind {}", store.kind.0))
            }
            None => Ok(()),
        }
    }

    /// The name of a sink with releases is also the name of the directory they are put in.
    fn check_releases(&self) -> Result<()> {
        let serving = self
            .sinks
            .iter()
            .filter(|(_, sink)| sink.releases.is_some());
        let odd = |name: &&String| name.contains('/') || name.starts_with('.');
        match serving.map(|(name, _)| name).find(odd) {
            Some(name) => error::invalid(format!(
                "{name} serves releases, so its name may not hold a / or start with a dot"
            )),
            None => Ok(()),
        }
    }

    /// The role of every entry, with the URL of each of its places.
    fn entries(self) -> impl Iterator<Item = (Role, Vec<String>)> {
        let places = |first: PlainString, also: Vec<PlainString>| {
            let all = std::iter::once(first).chain(also);
            all.map(|PlainString(url)| url).collect()
        };
        let secrets = self.secret.into_iter();
        let stores = self.stores.into_iter();
        let trusted = self.trusted.into_iter();
        let sinks = self.sinks.into_iter().flat_map(|(name, at)| {
            let released = at.releases.map(|PlainString(url)| {
                let node = format!("{name}.releases");
                let sink = name.clone();
                (Role::ReleasePoint { node, sink }, vec![url])
            });
            [
                Some((Role::Sink { node: name }, vec![at.endpoint.0])),
                released,
            ]
        });
        (secrets.map(move |(name, at)| (Role::Source { node: name }, places(at.endpoint, at.also))))
            .chain(
                stores.map(move |(name, at)| {
                    (Role::Store { node: name }, places(at.endpoint, at.also))
                }),
            )
            .chain(sinks.flatten())
            .chain(trusted.map(|PlainString(url)| (Role::Trusted, vec![url])))
    }
}

/// Adds a node's name, unless it is or could be mistaken for one that is in use.
fn reserve_name(names: &mut BTreeMap<String, String>, name: &str) -> Result<()> {
    validate_name(name)?;
    match names.insert(similarity_key(name), name.to_string()) {
        Some(other) if other == name => error::invalid(format!("{name} is listed twice")),
        Some(other) => error::invalid(format!(
            "{other} and {name} differ only in case or punctuation"
        )),
        None => Ok(()),
    }
}

fn parse_endpoint(url: &str) -> Result<(String, u16)> {
    let (rest, default) = if let Some(rest) = url.strip_prefix("https://") {
        (rest, 443)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (rest, 80)
    } else {
        return error::invalid(format!("{url} must begin with https:// or http://"));
    };
    let (host, port) = match rest.rsplit_once(':') {
        None => (rest, default),
        Some((host, port)) => {
            let plain = !port.starts_with('0') && port.bytes().all(|c| c.is_ascii_digit());
            let port = port.parse().ok().filter(|_| plain);
            (
                host,
                port.ok_or_else(|| Error::invalid(format!("{url} has no valid port")))?,
            )
        }
    };
    let host = normalize_host(host, false)
        .ok_or_else(|| Error::invalid(format!("{url} must name one host and no path")))?;
    if is_address(&host) && !is_plain_address(&host) {
        return error::invalid(format!(
            "{url} must give an address as four decimal numbers"
        ));
    }
    Ok((host, port))
}

impl Catalog {
    pub fn read(input: impl Read) -> Result<Self> {
        let document: CatalogFile = yaml::read(input, MAX_INPUT)?;
        document.check()?;
        document.check_releases()?;
        let fleet = document.fleet.0.clone();
        let mut names = BTreeMap::from([(similarity_key(PUBLIC), PUBLIC.to_string())]);
        let mut places = BTreeMap::new();
        for (role, urls) in document.entries() {
            if let Some(name) = role.node() {
                reserve_name(&mut names, name)?;
            }
            for url in urls {
                let (host, port) = parse_endpoint(&url)?;
                if places.insert((host.clone(), port), role.clone()).is_some() {
                    return error::invalid(format!("{host}:{port} is listed twice"));
                }
            }
        }
        Ok(Self::new(fleet, places))
    }

    fn new(fleet: String, places: BTreeMap<Place, Role>) -> Self {
        let recorded = RecordedCatalog {
            fleet: fleet.clone(),
            // In the order of the map, which is by host and port.
            places: (places.iter())
                .map(|((host, port), role)| RecordedPlace {
                    host: host.clone(),
                    port: *port,
                    role: role.clone(),
                })
                .collect(),
        };
        let text = serde_json::to_string(&recorded).expect("a catalog is plain data");
        Self {
            fleet,
            places,
            text,
        }
    }

    /// Reads the text a ledger keeps. PlainString this version would not write is an error.
    pub fn from_recorded(text: &str) -> Result<Self> {
        let unknown = || Error::ledger("the ledger's catalog is not one this version reads");
        let recorded: RecordedCatalog = serde_json::from_str(text).map_err(|_| unknown())?;
        let places = recorded.places.into_iter();
        let places = places.map(|place| ((place.host, place.port), place.role));
        let catalog = Self::new(recorded.fleet, places.collect());
        match catalog.text == text {
            true => Ok(catalog),
            false => Err(unknown()),
        }
    }

    pub fn fleet(&self) -> &str {
        &self.fleet
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn places(&self) -> impl Iterator<Item = (&Place, &Role)> {
        self.places.iter()
    }

    pub fn role_of(&self, host: &str, port: u16) -> Option<&Role> {
        self.places.get(&(host.to_string(), port))
    }

    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        self.places.keys().map(|(host, _)| host.as_str())
    }

    /// The host, once for each port it is listed on. Empty if it is not listed.
    pub fn entries_for_host<'a>(&'a self, host: &str) -> impl Iterator<Item = &'a str> {
        let ports = (host.to_string(), u16::MIN)..=(host.to_string(), u16::MAX);
        self.places.range(ports).map(|((host, _), _)| host.as_str())
    }

    pub fn lists_host(&self, host: &str) -> bool {
        self.entries_for_host(host).next().is_some()
    }

    /// The names of the catalog's nodes of one kind.
    fn names(&self, kind: fn(&Role) -> bool) -> Vec<String> {
        let of_kind = self.places.values().filter(|role| kind(role));
        let names: BTreeSet<&str> = of_kind.filter_map(Role::node).collect();
        names.into_iter().map(String::from).collect()
    }

    pub fn sources(&self) -> Vec<String> {
        self.names(|role| matches!(role, Role::Source { .. }))
    }

    pub fn stores(&self) -> Vec<String> {
        self.names(|role| matches!(role, Role::Store { .. }))
    }

    pub fn release_points(&self) -> Vec<ReleasePoint> {
        let released = self.places.values().filter_map(|role| match role {
            Role::ReleasePoint { node, sink } => Some(ReleasePoint {
                node: node.clone(),
                sink: sink.clone(),
            }),
            _ => None,
        });
        released.collect()
    }

    /// The nodes that are neither a source nor a sink: the stores and release points.
    pub fn nodes(&self) -> Vec<String> {
        let mut nodes = self.stores();
        nodes.extend(
            self.release_points()
                .into_iter()
                .map(|released| released.node),
        );
        nodes
    }

    /// `HOST:PORT` of a sink or release point, which have one place each.
    pub fn address_of(&self, node: &str) -> Option<String> {
        let mut places = self.places.iter();
        let ((host, port), _) = places.find(|(_, role)| role.node() == Some(node))?;
        Some(format!("{host}:{port}"))
    }

    /// The named sinks. `PUBLIC` is a sink besides.
    pub fn sinks(&self) -> Vec<String> {
        self.names(|role| matches!(role, Role::Sink { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, ReleasePoint, Role, is_address};

    const RELEASE: &str = include_str!("../examples/release/piecemeal.yaml");

    #[test]
    fn the_release_catalog_is_read() {
        let catalog = Catalog::read(RELEASE.as_bytes()).unwrap();
        assert_eq!(catalog.fleet(), "release");
        for (host, role) in [
            (
                "customers.internal.test",
                Role::Source {
                    node: "customer-data".into(),
                },
            ),
            (
                "docs.internal.test",
                Role::Store {
                    node: "docs".into(),
                },
            ),
            (
                "collector.public.test",
                Role::Sink {
                    node: "release-collector".into(),
                },
            ),
            ("inference.internal.test", Role::Trusted),
        ] {
            assert_eq!(catalog.role_of(host, 443), Some(&role));
            assert_eq!(catalog.role_of(host, 80), None);
        }

        // The text follows what the catalog says, not how the file is laid out.
        let moved = RELEASE.replace("default: public\n", "").replacen(
            "version: 1",
            "default: public\nversion: 1",
            1,
        );
        let same = Catalog::read(moved.as_bytes()).unwrap();
        let recorded = Catalog::from_recorded(catalog.text()).unwrap();
        assert!(recorded.places().eq(catalog.places()) && recorded.fleet() == "release");
        for other in [format!("{} ", catalog.text()), "{}".into(), "0".repeat(64)] {
            assert!(Catalog::from_recorded(&other).is_err(), "{other}");
        }
        assert_eq!(same.text(), catalog.text());
        for (old, new) in [
            ("fleet: release", "fleet: other"),
            ("  docs:", "  wiki:"),
            (":443\nsinks", ":8443\nsinks"),
            ("trusted:", "trusted:\n  - https://more.test"),
        ] {
            assert!(RELEASE.contains(old), "{old}");
            let changed = Catalog::read(RELEASE.replacen(old, new, 1).as_bytes()).unwrap();
            assert_ne!(changed.text(), catalog.text(), "{new}");
        }
    }

    #[test]
    fn a_sink_may_say_where_what_was_released_for_it_is_served() {
        let plain = Catalog::read(RELEASE.as_bytes()).unwrap();
        assert!(plain.release_points().is_empty());
        assert_eq!(plain.nodes(), ["docs"]);

        let endpoint = "    endpoint: https://collector.public.test:443";
        let serving = format!("{endpoint}\n    releases: http://releases.internal.test:8080");
        let serving = RELEASE.replace(endpoint, &serving);
        let catalog = Catalog::read(serving.as_bytes()).unwrap();
        let released = Role::ReleasePoint {
            node: "release-collector.releases".into(),
            sink: "release-collector".into(),
        };
        assert_eq!(
            catalog.role_of("releases.internal.test", 8080),
            Some(&released)
        );
        let served = ReleasePoint {
            node: "release-collector.releases".into(),
            sink: "release-collector".into(),
        };
        assert_eq!(catalog.release_points(), [served]);
        assert_eq!(catalog.nodes(), ["docs", "release-collector.releases"]);
        assert_eq!(catalog.sinks(), ["release-collector"]);
        assert_ne!(catalog.text(), plain.text());

        // The node's name is taken like any other.
        let taken = serving.replace("  docs:", "  release-collector.releases:");
        let taken = Catalog::read(taken.as_bytes()).unwrap_err().to_string();
        assert!(taken.contains("listed twice"), "{taken}");
        let twice = serving.replace(":8080", "").replace(
            "http://releases.internal.test",
            "https://docs.internal.test",
        );
        assert!(Catalog::read(twice.as_bytes()).is_err());
        // Its name is a directory of what is served, so it stays inside its own.
        for odd in ["a/exp", "..", ".a"] {
            let named = serving.replace("  release-collector:", &format!("  {odd}:"));
            let refused = Catalog::read(named.as_bytes()).unwrap_err().to_string();
            assert!(refused.contains("may not hold a /"), "{odd}: {refused}");
        }
    }

    #[test]
    fn a_host_that_could_be_an_address_is_told_from_a_name() {
        for host in [
            "10.0.5.20",
            "167772180",
            "0x0a000514",
            "10.0.0.*",
            "*.*.*.*",
            "**.0.5",
            "1*.0.0.5",
            "api.*",
            "x.0*",
        ] {
            assert!(is_address(host), "{host}");
        }
        for host in [
            "example.com",
            "*.example.com",
            "**.test",
            "a1.b2",
            "10.0.0.5.nip.io",
            "x.a*",
        ] {
            assert!(!is_address(host), "{host}");
        }
    }

    #[test]
    fn a_catalog_that_does_not_classify_each_place_once_is_refused() {
        let docs = "https://docs.internal.test:443";
        for (old, new, reason) in [
            ("version: 1", "version: 2", "unsupported catalog version"),
            ("default: public", "default: private", "default must be"),
            ("default: public", "", "missing field `default`"),
            ("fleet: release", "fleet: 'a b'", "invalid node name"),
            ("fleet: release", "fleet: null", "expected a string"),
            ("kind: git", "kind: s3", "unknown kind"),
            ("  docs:", "  Customer_Data:", "differ only in case"),
            ("  release-collector:", "  Public:", "differ only in case"),
            ("  release-collector:", "  docs:", "docs is listed twice"),
            (docs, "https://Customers.Internal.Test.", "listed twice"),
            (
                docs,
                "https://d.test\n    also: [https://customers.internal.test]",
                "customers.internal.test:443 is listed twice",
            ),
            (
                docs,
                "https://d.test\n    also: [d.test]",
                "must begin with",
            ),
            (docs, "docs.internal.test:443", "must begin with"),
            (docs, "https://docs.internal.test:0", "no valid port"),
            (docs, "https://docs.internal.test:+443", "no valid port"),
            (docs, "https://docs.internal.test:0443", "no valid port"),
            (docs, "https://docs.internal.test:443/repo", "no valid port"),
            (
                docs,
                "https://docs.internal.test/repo",
                "one host and no path",
            ),
            (docs, "https://a@docs.internal.test", "one host and no path"),
            (docs, "'https://*.internal.test'", "one host and no path"),
            (docs, "'https://[::1]:443'", "one host and no path"),
            (docs, "https://0x0a000005", "four decimal numbers"),
            (docs, "https://167772165", "four decimal numbers"),
            (docs, "null", "expected a string"),
            (
                "default: public",
                "default: public\nextra: 1",
                "unknown field",
            ),
            (
                "stores:",
                "stores:\n  docs: {kind: git, endpoint: 'https://d.test'}",
                "appears twice",
            ),
        ] {
            assert!(RELEASE.contains(old), "{old}");
            let error = Catalog::read(RELEASE.replacen(old, new, 1).as_bytes()).unwrap_err();
            assert!(error.to_string().contains(reason), "{new}: {error}");
        }
        let empty = "version: 1\nfleet: f\nsecret: {}\ndefault: public\n";
        let error = Catalog::read(empty.as_bytes()).unwrap_err();
        assert!(error.to_string().contains("no secret"), "{error}");
        let address = RELEASE.replacen(docs, "https://10.0.5.20", 1);
        let catalog = Catalog::read(address.as_bytes()).unwrap();
        assert_eq!(
            catalog.role_of("10.0.5.20", 443),
            Some(&Role::Store {
                node: "docs".into()
            })
        );
    }
}
