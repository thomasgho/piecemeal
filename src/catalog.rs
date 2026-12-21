use crate::error::{self, Error, Result};
use crate::plan::{Edge, alike, validate_name};
use crate::yaml::{self, Text, counted, counted_map};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::net::Ipv4Addr;

const MAX_INPUT: u64 = 1024 * 1024;

/// The sink that stands for every destination the catalog does not list.
pub const PUBLIC: &str = "public";

/// What a listed host and port is, and for a node its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Class {
    Source {
        node: String,
    },
    Store {
        node: String,
    },
    Sink {
        node: String,
    },
    /// Where what was released for a sink is served. It is a node of its own, exposed like
    /// a store if someone who could have read a secret reaches it, since what a policy
    /// calls reading may write. Who reads it may send to `sink` only.
    Released {
        node: String,
        sink: String,
    },
    /// Approved to receive secrets and assumed to pass nothing on. Not a node.
    Trusted,
}

impl Class {
    /// The node the place belongs to, if it is one.
    pub fn node(&self) -> Option<&str> {
        match self {
            Self::Source { node }
            | Self::Store { node }
            | Self::Sink { node }
            | Self::Released { node, .. } => Some(node),
            Self::Trusted => None,
        }
    }
}

/// A node that holds what was released, and the sink it was released for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Released {
    pub node: String,
    pub sink: String,
}

/// What was released was reviewed for one sink. A node that reads it may send there and
/// nowhere else: not to another sink, not to a store that others read, and not to where
/// something was released for another sink. Why these edges would let it, if they would.
/// The kernel cannot hold this, since to it what was released is a node like any other.
pub fn beyond_release(released: &[Released], node: &str, edges: &BTreeSet<Edge>) -> Option<String> {
    let reads = |from: &str| edges.contains(&[from.to_string(), node.to_string()]);
    released
        .iter()
        .filter(|released| reads(&released.node))
        .find_map(|read| {
            let allowed = [&read.sink, &read.node];
            let elsewhere = |[from, to]: &&Edge| from == node && !allowed.contains(&to);
            let [_, other] = edges.iter().find(elsewhere)?;
            Some(format!(
                "a sandbox that reads what was released for {} may send to {} only, and with this \
                 {node} could read it and reach {other}",
                read.sink, read.sink
            ))
        })
}

/// What each destination of a fleet is. A catalog grants nothing.
#[derive(Debug)]
pub struct Catalog {
    fleet: String,
    places: BTreeMap<Place, Class>,
    text: String,
}

/// A host name and a port.
pub type Place = (String, u16);

/// A catalog as a ledger keeps it: the same text for the same content, however the file it
/// was read from is laid out.
#[derive(Serialize, Deserialize)]
struct Recorded {
    fleet: String,
    places: Vec<RecordedPlace>,
}

#[derive(Serialize, Deserialize)]
struct RecordedPlace {
    host: String,
    port: u16,
    #[serde(flatten)]
    class: Class,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    fleet: Text,
    #[serde(deserialize_with = "counted_map")]
    secret: BTreeMap<String, Endpoint>,
    #[serde(default, deserialize_with = "counted_map")]
    stores: BTreeMap<String, Store>,
    #[serde(default, deserialize_with = "counted_map")]
    sinks: BTreeMap<String, Sink>,
    #[serde(default, deserialize_with = "counted")]
    trusted: Vec<Text>,
    default: Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    endpoint: Text,
    /// Where else the same data is reached: another service before it, or where it was.
    #[serde(default, deserialize_with = "counted")]
    also: Vec<Text>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sink {
    endpoint: Text,
    /// Where exports that were released for this sink are served, if any are.
    #[serde(default)]
    releases: Option<Text>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    kind: Text,
    endpoint: Text,
    #[serde(default, deserialize_with = "counted")]
    also: Vec<Text>,
}

/// A host name in the one spelling it is compared in: lower case, without final dots.
/// Anything but letters, digits, dots and hyphens is refused, and `*` only on request.
pub fn hostname(text: &str, wildcard: bool) -> Option<String> {
    let host = text.trim_end_matches('.').to_ascii_lowercase();
    let allowed =
        |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'-' || (wildcard && c == b'*');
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

impl Document {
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

    /// The name of a sink that releases are served for also names a directory of them.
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

    /// Every entry with what it is and each place it is at.
    fn listed(self) -> impl Iterator<Item = (Class, Vec<String>)> {
        let places = |first: Text, also: Vec<Text>| {
            let all = std::iter::once(first).chain(also);
            all.map(|Text(url)| url).collect()
        };
        let secrets = self.secret.into_iter();
        let stores = self.stores.into_iter();
        let trusted = self.trusted.into_iter();
        let sinks = self.sinks.into_iter().flat_map(|(name, at)| {
            let released = at.releases.map(|Text(url)| {
                let node = format!("{name}.releases");
                let sink = name.clone();
                (Class::Released { node, sink }, vec![url])
            });
            [
                Some((Class::Sink { node: name }, vec![at.endpoint.0])),
                released,
            ]
        });
        (secrets
            .map(move |(name, at)| (Class::Source { node: name }, places(at.endpoint, at.also))))
        .chain(
            stores
                .map(move |(name, at)| (Class::Store { node: name }, places(at.endpoint, at.also))),
        )
        .chain(sinks.flatten())
        .chain(trusted.map(|Text(url)| (Class::Trusted, vec![url])))
    }
}

/// Takes a node's name, refusing one that could be mistaken for a name already taken.
fn claim(names: &mut BTreeMap<String, String>, name: &str) -> Result<()> {
    validate_name(name)?;
    match names.insert(alike(name), name.to_string()) {
        Some(other) if other == name => error::invalid(format!("{name} is listed twice")),
        Some(other) => error::invalid(format!(
            "{other} and {name} differ only in case or punctuation"
        )),
        None => Ok(()),
    }
}

fn origin(url: &str) -> Result<(String, u16)> {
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
    let host = hostname(host, false)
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
        let document: Document = yaml::read(input, MAX_INPUT)?;
        document.check()?;
        document.check_releases()?;
        let fleet = document.fleet.0.clone();
        let mut names = BTreeMap::from([(alike(PUBLIC), PUBLIC.to_string())]);
        let mut places = BTreeMap::new();
        for (class, urls) in document.listed() {
            if let Some(name) = class.node() {
                claim(&mut names, name)?;
            }
            for url in urls {
                let (host, port) = origin(&url)?;
                if places.insert((host.clone(), port), class.clone()).is_some() {
                    return error::invalid(format!("{host}:{port} is listed twice"));
                }
            }
        }
        Ok(Self::new(fleet, places))
    }

    fn new(fleet: String, places: BTreeMap<Place, Class>) -> Self {
        let recorded = Recorded {
            fleet: fleet.clone(),
            // A map keeps its entries in order.
            places: (places.iter())
                .map(|((host, port), class)| RecordedPlace {
                    host: host.clone(),
                    port: *port,
                    class: class.clone(),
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

    /// The catalog a ledger was decided with. Text this version would not write could mean
    /// something else.
    pub fn from_recorded(text: &str) -> Result<Self> {
        let unknown = || Error::ledger("the ledger's catalog is not one this version reads");
        let recorded: Recorded = serde_json::from_str(text).map_err(|_| unknown())?;
        let places = recorded.places.into_iter();
        let places = places.map(|place| ((place.host, place.port), place.class));
        let catalog = Self::new(recorded.fleet, places.collect());
        match catalog.text == text {
            true => Ok(catalog),
            false => Err(unknown()),
        }
    }

    pub fn fleet(&self) -> &str {
        &self.fleet
    }

    /// The fleet and what the catalog says each place is, as a ledger keeps it.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn places(&self) -> impl Iterator<Item = (&Place, &Class)> {
        self.places.iter()
    }

    pub fn find(&self, host: &str, port: u16) -> Option<&Class> {
        self.places.get(&(host.to_string(), port))
    }

    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        self.places.keys().map(|(host, _)| host.as_str())
    }

    /// The host itself, once for each port it is listed on.
    pub fn hosts_named<'a>(&'a self, host: &str) -> impl Iterator<Item = &'a str> {
        let ports = (host.to_string(), u16::MIN)..=(host.to_string(), u16::MAX);
        self.places.range(ports).map(|((host, _), _)| host.as_str())
    }

    pub fn lists(&self, host: &str) -> bool {
        self.hosts_named(host).next().is_some()
    }

    /// The names of the catalog's nodes of one kind.
    fn names(&self, kind: fn(&Class) -> bool) -> Vec<String> {
        let of_kind = self.places.values().filter(|class| kind(class));
        let names: BTreeSet<&str> = of_kind.filter_map(Class::node).collect();
        names.into_iter().map(String::from).collect()
    }

    pub fn sources(&self) -> Vec<String> {
        self.names(|class| matches!(class, Class::Source { .. }))
    }

    pub fn stores(&self) -> Vec<String> {
        self.names(|class| matches!(class, Class::Store { .. }))
    }

    /// The nodes that hold what was released, each with the sink it was released for.
    pub fn released(&self) -> Vec<Released> {
        let released = self.places.values().filter_map(|class| match class {
            Class::Released { node, sink } => Some(Released {
                node: node.clone(),
                sink: sink.clone(),
            }),
            _ => None,
        });
        released.collect()
    }

    /// The nodes that are neither a source nor a sink: the stores and what was released.
    pub fn nodes(&self) -> Vec<String> {
        let mut nodes = self.stores();
        nodes.extend(self.released().into_iter().map(|released| released.node));
        nodes
    }

    /// The host and port of a sink, or of where its releases are served. Each has one.
    pub fn place(&self, node: &str) -> Option<String> {
        let mut places = self.places.iter();
        let ((host, port), _) = places.find(|(_, class)| class.node() == Some(node))?;
        Some(format!("{host}:{port}"))
    }

    /// The named sinks. `PUBLIC` is a sink besides.
    pub fn sinks(&self) -> Vec<String> {
        self.names(|class| matches!(class, Class::Sink { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, Class, Released, is_address};

    const RELEASE: &str = include_str!("../examples/release/piecemeal.yaml");

    #[test]
    fn the_release_catalog_is_read() {
        let catalog = Catalog::read(RELEASE.as_bytes()).unwrap();
        assert_eq!(catalog.fleet(), "release");
        for (host, class) in [
            (
                "customers.internal.test",
                Class::Source {
                    node: "customer-data".into(),
                },
            ),
            (
                "docs.internal.test",
                Class::Store {
                    node: "docs".into(),
                },
            ),
            (
                "collector.public.test",
                Class::Sink {
                    node: "release-collector".into(),
                },
            ),
            ("inference.internal.test", Class::Trusted),
        ] {
            assert_eq!(catalog.find(host, 443), Some(&class));
            assert_eq!(catalog.find(host, 80), None);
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
        assert!(plain.released().is_empty());
        assert_eq!(plain.nodes(), ["docs"]);

        let endpoint = "    endpoint: https://collector.public.test:443";
        let serving = format!("{endpoint}\n    releases: http://releases.internal.test:8080");
        let serving = RELEASE.replace(endpoint, &serving);
        let catalog = Catalog::read(serving.as_bytes()).unwrap();
        let released = Class::Released {
            node: "release-collector.releases".into(),
            sink: "release-collector".into(),
        };
        assert_eq!(
            catalog.find("releases.internal.test", 8080),
            Some(&released)
        );
        let served = Released {
            node: "release-collector.releases".into(),
            sink: "release-collector".into(),
        };
        assert_eq!(catalog.released(), [served]);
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
            catalog.find("10.0.5.20", 443),
            Some(&Class::Store {
                node: "docs".into()
            })
        );
    }
}
