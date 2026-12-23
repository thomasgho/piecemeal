use crate::error::{self, Error, Result};
use crate::graph::{Edge, similarity_key, validate_name};
use crate::yaml;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::net::Ipv4Addr;

const MAX_INPUT: usize = 1024 * 1024;

pub const PUBLIC: &str = "public";

pub type Place = (String, u16);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Role {
    Source { node: String },
    Store { node: String },
    Sink { node: String },
    ReleasePoint { node: String, sink: String },
    Trusted,
}

impl Role {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePoint {
    pub node: String,
    pub sink: String,
}

pub fn release_violation(
    release_points: &[ReleasePoint],
    node: &str,
    edges: &BTreeSet<Edge>,
) -> Option<String> {
    let reads = |from: &str| edges.contains(&[from.to_string(), node.to_string()]);
    release_points.iter().filter(|point| reads(&point.node)).find_map(|point| {
        let allowed = [&point.sink, &point.node];
        let [_, other] = edges
            .iter()
            .find(|[from, to]: &&Edge| from == node && !allowed.contains(&to))?;
        Some(format!(
            "a sandbox that reads what was released for {sink} may send to {sink} only, and with \
             this {node} could read it and reach {other}",
            sink = point.sink
        ))
    })
}

#[derive(Debug)]
pub struct Catalog {
    fleet: String,
    places: BTreeMap<Place, Role>,
    text: String,
}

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
    fleet: String,
    secrets: BTreeMap<String, PlaceEntry>,
    #[serde(default)]
    stores: BTreeMap<String, PlaceEntry>,
    #[serde(default)]
    sinks: BTreeMap<String, SinkEntry>,
    #[serde(default)]
    trusted: Vec<String>,
    default: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceEntry {
    endpoint: String,
    #[serde(default)]
    also: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SinkEntry {
    endpoint: String,
    #[serde(default)]
    releases: Option<String>,
}

pub fn normalize_host(text: &str, allow_wildcard: bool) -> Option<String> {
    let host = text.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()
        && host.bytes().all(|c| {
            c.is_ascii_alphanumeric() || c == b'.' || c == b'-' || (allow_wildcard && c == b'*')
        }))
    .then_some(host)
}

pub fn is_address(host: &str) -> bool {
    // No registered name ends in digits, and resolvers read a `0x` label as a number.
    let last = host.rsplit('.').next().unwrap_or(host);
    last.bytes().all(|c| c.is_ascii_digit() || c == b'*')
        || ["0x", "0*", "*"]
            .iter()
            .any(|start| last.starts_with(start))
}

pub fn is_plain_address(host: &str) -> bool {
    host.parse::<Ipv4Addr>().is_ok()
}

impl CatalogFile {
    fn check(&self) -> Result<()> {
        if self.version != 1 {
            return error::invalid(format!("unsupported catalog version {}", self.version));
        }
        if self.default != PUBLIC {
            return error::invalid(format!("default must be {PUBLIC}"));
        }
        validate_name(&self.fleet)?;
        if self.secrets.is_empty() {
            return error::invalid("the catalog names no secret");
        }
        Ok(())
    }

    fn check_releases(&self) -> Result<()> {
        match self
            .sinks
            .iter()
            .filter(|(_, sink)| sink.releases.is_some())
            .map(|(name, _)| name)
            .find(|name| name.contains('/') || name.starts_with('.'))
        {
            Some(name) => error::invalid(format!(
                "{name} serves releases, so its name may not hold a / or start with a dot"
            )),
            None => Ok(()),
        }
    }

    fn entries(self) -> Vec<(Role, Vec<String>)> {
        let mut entries = Vec::new();
        for (node, mut entry) in self.secrets {
            entry.also.insert(0, entry.endpoint);
            entries.push((Role::Source { node }, entry.also));
        }
        for (node, mut entry) in self.stores {
            entry.also.insert(0, entry.endpoint);
            entries.push((Role::Store { node }, entry.also));
        }
        for (sink, entry) in self.sinks {
            if let Some(url) = entry.releases {
                let node = format!("{sink}.releases");
                let sink = sink.clone();
                entries.push((Role::ReleasePoint { node, sink }, vec![url]));
            }
            entries.push((Role::Sink { node: sink }, vec![entry.endpoint]));
        }
        entries.extend(
            self.trusted
                .into_iter()
                .map(|url| (Role::Trusted, vec![url])),
        );
        entries
    }
}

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

pub(crate) fn parse_endpoint(url: &str) -> Result<(String, u16)> {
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
        let fleet = document.fleet.clone();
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
            places: places
                .iter()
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

    pub fn from_recorded(text: &str) -> Result<Self> {
        let unknown = || Error::ledger("the ledger's catalog is not one this version reads");
        let recorded: RecordedCatalog = serde_json::from_str(text).map_err(|_| unknown())?;
        let catalog = Self::new(
            recorded.fleet,
            recorded
                .places
                .into_iter()
                .map(|place| ((place.host, place.port), place.role))
                .collect(),
        );
        if catalog.text == text {
            Ok(catalog)
        } else {
            Err(unknown())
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

    pub fn entries_for_host<'a>(&'a self, host: &str) -> impl Iterator<Item = &'a str> {
        let ports = (host.to_string(), u16::MIN)..=(host.to_string(), u16::MAX);
        self.places.range(ports).map(|((host, _), _)| host.as_str())
    }

    pub fn lists_host(&self, host: &str) -> bool {
        self.entries_for_host(host).next().is_some()
    }

    /// Every name the catalog gives, and no sandbox may have.
    pub fn names(&self) -> BTreeSet<&str> {
        let listed = self.places.values().filter_map(Role::node);
        listed.chain([PUBLIC]).collect()
    }

    fn nodes(&self, kind: fn(&Role) -> bool) -> Vec<String> {
        let names: BTreeSet<&str> = self
            .places
            .values()
            .filter(|role| kind(role))
            .filter_map(Role::node)
            .collect();
        names.into_iter().map(String::from).collect()
    }

    pub fn sources(&self) -> Vec<String> {
        self.nodes(|role| matches!(role, Role::Source { .. }))
    }

    pub fn release_points(&self) -> Vec<ReleasePoint> {
        let released = self.places.values().filter_map(|role| match role {
            Role::ReleasePoint { node, sink } => Some(ReleasePoint {
                node: node.clone(),
                sink: sink.clone(),
            }),
            Role::Source { .. } | Role::Store { .. } | Role::Sink { .. } | Role::Trusted => None,
        });
        released.collect()
    }

    pub fn address_of(&self, node: &str) -> Option<String> {
        let ((host, port), _) = self
            .places
            .iter()
            .find(|(_, role)| role.node() == Some(node))?;
        Some(format!("{host}:{port}"))
    }

    pub fn sinks(&self) -> Vec<String> {
        self.nodes(|role| matches!(role, Role::Sink { .. }))
    }
}

#[cfg(test)]
mod tests;
