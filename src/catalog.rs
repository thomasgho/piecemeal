use crate::plan::{alike, validate_name};
use crate::yaml::{self, Text, counted, counted_map};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::net::Ipv4Addr;

const MAX_INPUT: u64 = 1024 * 1024;

/// The sink that stands for every destination the catalog does not list.
pub const PUBLIC: &str = "public";

/// What a listed host and port is, and for a node its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Class {
    Source(String),
    Store(String),
    Sink(String),
    /// Approved to receive secrets and assumed to pass nothing on. Not a node.
    Trusted,
}

/// What each destination of a fleet is. A catalog grants nothing.
#[derive(Debug)]
pub struct Catalog {
    fleet: String,
    places: BTreeMap<(String, u16), Class>,
    digest: String,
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
    sinks: BTreeMap<String, Endpoint>,
    #[serde(default, deserialize_with = "counted")]
    trusted: Vec<Text>,
    default: Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    endpoint: Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    kind: Text,
    endpoint: Text,
}

/// A host name in the one spelling it is compared in: lower case, without final dots.
/// Anything but letters, digits, dots and hyphens is refused, and `*` only on request.
pub(crate) fn hostname(text: &str, wildcard: bool) -> Option<String> {
    let host = text.trim_end_matches('.').to_ascii_lowercase();
    let allowed =
        |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'-' || (wildcard && c == b'*');
    (!host.is_empty() && host.bytes().all(allowed)).then_some(host)
}

/// Whether a host is an address in some spelling, or a pattern that could match one. No
/// registered name ends in a label of digits. Resolvers also read a `0x` label as a number.
pub(crate) fn is_address(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or(host);
    let numeric = |c: u8| c.is_ascii_digit() || c == b'*';
    let starts = |start: &str| last.starts_with(start);
    last.bytes().all(numeric) || starts("0x") || starts("0*") || starts("*")
}

/// An address is compared only as four decimal numbers, the spelling every reader agrees on.
pub(crate) fn is_plain_address(host: &str) -> bool {
    host.parse::<Ipv4Addr>().is_ok()
}

fn origin(url: &str) -> Result<(String, u16), String> {
    let (rest, default) = if let Some(rest) = url.strip_prefix("https://") {
        (rest, 443)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (rest, 80)
    } else {
        return Err(format!("{url} must begin with https:// or http://"));
    };
    let (host, port) = match rest.rsplit_once(':') {
        None => (rest, default),
        Some((host, port)) => {
            let plain = !port.starts_with('0') && port.bytes().all(|c| c.is_ascii_digit());
            let port = port.parse().ok().filter(|_| plain);
            (host, port.ok_or(format!("{url} has no valid port"))?)
        }
    };
    let host = hostname(host, false).ok_or(format!("{url} must name one host and no path"))?;
    if is_address(&host) && !is_plain_address(&host) {
        return Err(format!(
            "{url} must give an address as four decimal numbers"
        ));
    }
    Ok((host, port))
}

impl Catalog {
    pub fn read(input: impl Read) -> Result<Self, String> {
        let document: Document = yaml::read(input, MAX_INPUT)?;
        if document.version != 1 {
            return Err(format!("unsupported catalog version {}", document.version));
        }
        if document.default.0 != PUBLIC {
            return Err(format!("default must be {PUBLIC}"));
        }
        let fleet = document.fleet.0;
        validate_name(&fleet)?;
        if document.secret.is_empty() {
            return Err("the catalog names no secret".into());
        }
        for (name, store) in &document.stores {
            if store.kind.0 != "git" {
                return Err(format!("{name} has the unknown kind {}", store.kind.0));
            }
        }

        let secrets = document.secret.into_iter();
        let stores = document.stores.into_iter();
        let sinks = document.sinks.into_iter();
        let trusted = document.trusted.into_iter();
        let listed = (secrets.map(|(name, at)| (Class::Source(name), at.endpoint)))
            .chain(stores.map(|(name, at)| (Class::Store(name), at.endpoint)))
            .chain(sinks.map(|(name, at)| (Class::Sink(name), at.endpoint)))
            .chain(trusted.map(|url| (Class::Trusted, url)));

        let mut names = BTreeMap::from([(alike(PUBLIC), PUBLIC.to_string())]);
        let mut places = BTreeMap::new();
        for (class, Text(url)) in listed {
            if let Class::Source(name) | Class::Store(name) | Class::Sink(name) = &class {
                validate_name(name)?;
                match names.insert(alike(name), name.clone()) {
                    Some(other) if other == *name => {
                        return Err(format!("{name} is listed twice"));
                    }
                    Some(other) => {
                        return Err(format!(
                            "{other} and {name} differ only in case or punctuation"
                        ));
                    }
                    None => {}
                }
            }
            let (host, port) = origin(&url)?;
            if places.insert((host.clone(), port), class).is_some() {
                return Err(format!("{host}:{port} is listed twice"));
            }
        }
        let mut digest = Sha256::new();
        digest.update(format!("{fleet}\n"));
        for ((host, port), class) in &places {
            digest.update(format!("{host}:{port} {class:?}\n"));
        }
        Ok(Self {
            fleet,
            places,
            digest: crate::hex(&digest.finalize()),
        })
    }

    pub fn fleet(&self) -> &str {
        &self.fleet
    }

    /// Identifies the fleet and what the catalog says each place is.
    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }

    pub(crate) fn find(&self, host: &str, port: u16) -> Option<&Class> {
        self.places.get(&(host.to_string(), port))
    }

    pub(crate) fn hosts(&self) -> impl Iterator<Item = &str> {
        self.places.keys().map(|(host, _)| host.as_str())
    }

    /// The host itself, once for each port it is listed on.
    pub(crate) fn hosts_named<'a>(&'a self, host: &str) -> impl Iterator<Item = &'a str> {
        let ports = (host.to_string(), u16::MIN)..=(host.to_string(), u16::MAX);
        self.places.range(ports).map(|((host, _), _)| host.as_str())
    }

    pub(crate) fn lists(&self, host: &str) -> bool {
        self.hosts_named(host).next().is_some()
    }

    pub(crate) fn classes(&self) -> impl Iterator<Item = &Class> {
        self.places.values()
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, Class, is_address};

    const RELEASE: &str = include_str!("../examples/release/piecemeal.yaml");

    #[test]
    fn the_release_catalog_is_read() {
        let catalog = Catalog::read(RELEASE.as_bytes()).unwrap();
        assert_eq!(catalog.fleet(), "release");
        for (host, class) in [
            (
                "customers.internal.test",
                Class::Source("customer-data".into()),
            ),
            ("docs.internal.test", Class::Store("docs".into())),
            (
                "collector.public.test",
                Class::Sink("release-collector".into()),
            ),
            ("inference.internal.test", Class::Trusted),
        ] {
            assert_eq!(catalog.find(host, 443), Some(&class));
            assert_eq!(catalog.find(host, 80), None);
        }

        // The digest follows what the catalog says, not how it is laid out.
        let moved = RELEASE.replace("default: public\n", "").replacen(
            "version: 1",
            "default: public\nversion: 1",
            1,
        );
        let same = Catalog::read(moved.as_bytes()).unwrap();
        assert_eq!(same.digest(), catalog.digest());
        for (old, new) in [
            ("fleet: release", "fleet: other"),
            ("  docs:", "  wiki:"),
            (":443\nsinks", ":8443\nsinks"),
            ("trusted:", "trusted:\n  - https://more.test"),
        ] {
            assert!(RELEASE.contains(old), "{old}");
            let changed = Catalog::read(RELEASE.replacen(old, new, 1).as_bytes()).unwrap();
            assert_ne!(changed.digest(), catalog.digest(), "{new}");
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
            assert!(error.contains(reason), "{new}: {error}");
        }
        let empty = "version: 1\nfleet: f\nsecret: {}\ndefault: public\n";
        let error = Catalog::read(empty.as_bytes()).unwrap_err();
        assert!(error.contains("no secret"), "{error}");
        let address = RELEASE.replacen(docs, "https://10.0.5.20", 1);
        let catalog = Catalog::read(address.as_bytes()).unwrap();
        assert_eq!(
            catalog.find("10.0.5.20", 443),
            Some(&Class::Store("docs".into()))
        );
    }
}
