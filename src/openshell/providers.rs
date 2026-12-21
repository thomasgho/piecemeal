//! What a provider adds to a sandbox that has it. A provider is of a type, the type names a
//! profile, and the sandbox reaches the profile's endpoints besides those of its policy. The
//! request that creates the sandbox names the provider and says none of this.
//!
//! So each is taken in as the gateway is asked for it. A profile counts for every endpoint
//! it was ever allowed, and a provider for every type, since which of two changes the
//! gateway made last is not known here. That covers all there is once the gateway reports
//! an import or a creation, which it refuses while there is another under the name:
//! whatever was there before the interceptor is gone by then.

use super::record::{Event, Reached, places};
use super::request::Outcome;
use std::collections::{BTreeSet, HashMap, HashSet};

type Place = (String, u16);

#[derive(Debug, Default)]
struct Profile {
    endpoints: BTreeSet<Place>,
    /// What each import that was let through and not reported yet would bring.
    awaited: Vec<Vec<Reached>>,
    imported: bool,
}

#[derive(Debug, Default)]
struct Provider {
    types: BTreeSet<String>,
    created: bool,
}

/// Profiles are named `WORKSPACE/ID`, or `ID` for one of the whole platform, and providers
/// `WORKSPACE/NAME`.
#[derive(Debug, Default)]
pub struct Providers {
    profiles: HashMap<String, Profile>,
    providers: HashMap<String, Provider>,
    /// The nodes that have each provider.
    holders: HashMap<String, HashSet<String>>,
}

/// The profiles a type can stand for. The gateway looks in the workspace first, then on the
/// platform.
fn meant(kind: &str) -> impl Iterator<Item = &str> {
    let platform = kind.split_once('/').map(|(_, id)| id);
    [kind].into_iter().chain(platform)
}

impl Providers {
    pub fn take(&mut self, event: &Event) {
        match event {
            Event::Profile {
                profile,
                importing,
                endpoints,
            } => {
                let known = self.profiles.entry(profile.clone()).or_default();
                known.endpoints.extend(places(endpoints));
                if *importing {
                    known.awaited.push(endpoints.clone());
                }
            }
            Event::ProfileReported {
                profile,
                imported,
                endpoints,
            } => {
                let known = self.profiles.entry(profile.clone()).or_default();
                known.imported |= imported;
                if let Some(index) = known.awaited.iter().position(|one| one == endpoints) {
                    known.awaited.swap_remove(index);
                }
            }
            Event::Provider { provider, kind } => {
                let known = self.providers.entry(provider.clone()).or_default();
                known.types.insert(kind.clone());
            }
            Event::ProviderCreated { provider } => {
                self.providers.entry(provider.clone()).or_default().created = true;
            }
            _ => {}
        }
    }

    pub fn give(&mut self, node: &str, providers: &[String]) {
        for provider in providers {
            let holders = self.holders.entry(provider.clone()).or_default();
            holders.insert(node.to_string());
        }
    }

    pub fn has(&self, node: &str, provider: &str) -> bool {
        let holders = self.holders.get(provider);
        holders.is_some_and(|holders| holders.contains(node))
    }

    /// Takes a sandbox that is gone from those that have a provider.
    pub fn free(&mut self, node: &str) {
        self.holders.retain(|_, holders| {
            holders.remove(node);
            !holders.is_empty()
        });
    }

    /// Every endpoint a provider can add to a sandbox that has it.
    pub fn reach(&self, provider: &str) -> Result<Vec<Reached>, String> {
        let known = self.providers.get(provider).filter(|known| known.created);
        let Some(known) = known else {
            return Err(format!(
                "the gateway has not reported creating the provider {provider} through this \
                 interceptor, so what it adds is not known. Delete it and create it again"
            ));
        };
        let mut endpoints = BTreeSet::new();
        for kind in &known.types {
            let meant = meant(kind).filter_map(|name| self.profiles.get(name));
            endpoints.extend(meant.flat_map(|known| known.endpoints.iter().cloned()));
        }
        let reached = |(host, port)| Reached {
            host,
            ports: vec![port],
        };
        Ok(endpoints.into_iter().map(reached).collect())
    }

    /// Whether a profile may be given these endpoints. They would come to every sandbox that
    /// has a provider of the type, so none may have one.
    pub fn may_reach(&self, profile: &str, endpoints: &[Reached]) -> Result<(), String> {
        let known = self.profiles.get(profile);
        let is_new = |place: &Place| known.is_none_or(|known| !known.endpoints.contains(place));
        let Some((host, port)) = places(endpoints).find(is_new) else {
            return Ok(());
        };
        let of_type = |provider: &&String| {
            let known = self.providers.get(*provider);
            let mut types = known.into_iter().flat_map(|known| &known.types);
            types.any(|kind| meant(kind).any(|name| name == profile))
        };
        match self.holders.keys().find(of_type) {
            Some(provider) => Err(format!(
                "this would add {host}:{port} to every sandbox that has the provider {provider}. \
                 Import the profile under another id and create a provider of that type"
            )),
            None => Ok(()),
        }
    }

    /// Whether a provider may be created with a type. The gateway creates none whose profile
    /// it does not have, so what is refused here for that is no loss.
    pub fn may_be(&self, provider: &str, kind: &str) -> Result<(), String> {
        if !self.profiles.get(kind).is_some_and(|known| known.imported) {
            return Err(unknown_profile(kind));
        }
        match !self.is_of(provider, kind) && self.holders.contains_key(provider) {
            true => Err(format!(
                "a sandbox has the provider {provider}, which was of another type. Choose \
                 another name"
            )),
            false => Ok(()),
        }
    }

    pub fn is_of(&self, provider: &str, kind: &str) -> bool {
        let known = self.providers.get(provider);
        known.is_some_and(|known| known.types.contains(kind))
    }

    /// Whether the report of a provider's creation tells something.
    pub fn awaits(&self, provider: &str) -> bool {
        self.providers
            .get(provider)
            .is_some_and(|known| !known.created)
    }

    /// What the report of an import tells: which was answered, and whether it was made.
    ///
    /// The gateway reports the id, with what the profile holds if it was imported, and not
    /// for which workspace. So it must be the only one awaited that the report fits. If
    /// the import covers a profile of the platform, that one must be known as well.
    pub fn reported(&self, id: &str, outcome: &Outcome) -> Option<Event> {
        let of_id = self
            .profiles
            .iter()
            .filter(|(name, _)| meant(name).last() == Some(id));
        let awaited =
            of_id.flat_map(|(name, known)| known.awaited.iter().map(move |one| (name, one)));
        let fits = |(_, one): &(&String, &Vec<Reached>)| match outcome {
            Outcome::Imported { endpoints, .. } => *one == endpoints,
            Outcome::Refused => true,
        };
        let mut fitting: Vec<_> = awaited.filter(fits).collect();
        fitting.dedup();
        let [(profile, endpoints)] = fitting[..] else {
            return None;
        };
        let platform = || self.profiles.get(id).is_some_and(|known| known.imported);
        match outcome {
            Outcome::Imported { covers: true, .. } if !platform() => None,
            _ => Some(Event::ProfileReported {
                profile: profile.clone(),
                imported: *outcome != Outcome::Refused,
                endpoints: endpoints.clone(),
            }),
        }
    }
}

fn unknown_profile(kind: &str) -> String {
    let (id, place, or) = match kind.split_once('/') {
        Some((workspace, id)) => (
            id,
            format!("for the workspace {workspace}"),
            ", or name the platform's with --global-profile",
        ),
        None => (kind, "for the platform".to_string(), ""),
    };
    format!(
        "the gateway has not reported importing the provider profile {id} {place} through this \
         interceptor, so what it adds is not known. Import it, under another id if it is there \
         already{or}"
    )
}

#[cfg(test)]
mod tests;
