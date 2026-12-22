use super::events::{Event, RecordedEndpoint, places};
use crate::catalog::Place;
use crate::error::{self, Result};
use std::collections::{BTreeSet, HashMap, HashSet};

// The gateway does not say which of two approved changes it applied last, so everything ever
// approved counts.
#[derive(Debug, Default)]
struct Profile {
    allowed_places: BTreeSet<Place>,
    is_imported: bool,
}

#[derive(Debug, Default)]
struct Provider {
    allowed_profiles: BTreeSet<String>,
    is_created: bool,
}

#[derive(Debug, Default)]
pub struct Providers {
    profiles: HashMap<String, Profile>,
    providers: HashMap<String, Provider>,
    attached: HashMap<String, HashSet<String>>,
}

fn candidates(profile: &str) -> impl Iterator<Item = &str> {
    let of_platform = profile.split_once('/').map(|(_, id)| id);
    [profile].into_iter().chain(of_platform)
}

impl Providers {
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::ProfileAllowed { profile, endpoints } => {
                self.profiles
                    .entry(profile.clone())
                    .or_default()
                    .allowed_places
                    .extend(places(endpoints));
            }
            Event::ProfileImported { profile } => {
                let profile = self.profiles.entry(profile.clone()).or_default();
                profile.is_imported = true;
            }
            Event::ProviderAllowed { provider, profile } => {
                self.providers
                    .entry(provider.clone())
                    .or_default()
                    .allowed_profiles
                    .insert(profile.clone());
            }
            Event::ProviderCreated { provider } => {
                let provider = self.providers.entry(provider.clone()).or_default();
                provider.is_created = true;
            }
            Event::LedgerStarted { .. }
            | Event::LedgerRebased { .. }
            | Event::AccessRequested { .. }
            | Event::SandboxCreated { .. }
            | Event::SandboxDeleted { .. }
            | Event::NameFreed {}
            | Event::FileReleased { .. } => {}
        }
    }

    pub fn attach(&mut self, node: &str, providers: &[String]) {
        for provider in providers {
            self.attached
                .entry(provider.clone())
                .or_default()
                .insert(node.to_string());
        }
    }

    pub fn detach_all(&mut self, node: &str) {
        self.attached.retain(|_, nodes| {
            nodes.remove(node);
            !nodes.is_empty()
        });
    }

    pub fn is_attached(&self, node: &str, provider: &str) -> bool {
        self.attached
            .get(provider)
            .is_some_and(|nodes| nodes.contains(node))
    }

    pub fn endpoints_of(&self, provider: &str) -> Result<Vec<RecordedEndpoint>> {
        let known = self.providers.get(provider);
        let Some(known) = known.filter(|known| known.is_created) else {
            return error::unresolved(format!(
                "the gateway has not reported creating the provider {provider} through this \
                 interceptor, so what it adds is not known. Delete it and create it again"
            ));
        };
        let places: BTreeSet<&Place> = known
            .allowed_profiles
            .iter()
            .flat_map(|name| candidates(name))
            .filter_map(|name| self.profiles.get(name))
            .flat_map(|profile| &profile.allowed_places)
            .collect();
        Ok(places
            .into_iter()
            .map(|(host, port)| RecordedEndpoint {
                host: host.clone(),
                ports: vec![*port],
            })
            .collect())
    }

    pub fn check_profile(&self, profile: &str, endpoints: &[RecordedEndpoint]) -> Result<()> {
        let known = self.profiles.get(profile);
        let Some((host, port)) = places(endpoints)
            .find(|place| known.is_none_or(|known| !known.allowed_places.contains(place)))
        else {
            return Ok(());
        };
        if self.attached.keys().any(|provider| {
            let known = self.providers.get(provider);
            known
                .into_iter()
                .flat_map(|known| &known.allowed_profiles)
                .any(|name| candidates(name).any(|name| name == profile))
        }) {
            error::unresolved(format!(
                "a sandbox has or had a provider of the type {profile}, and this would add \
                 {host}:{port} to what it reaches. Import the profile under another id and create \
                 a provider of that type"
            ))
        } else {
            Ok(())
        }
    }

    pub fn check_provider(&self, provider: &str, profile: &str) -> Result<()> {
        if !self
            .profiles
            .get(profile)
            .is_some_and(|known| known.is_imported)
        {
            return error::unresolved(unknown_profile(profile));
        }
        let changes = !self.may_have_profile(provider, profile);
        if changes && self.attached.contains_key(provider) {
            error::unresolved(format!(
                "a sandbox has the provider {provider}, which was of another type. Choose \
                 another name"
            ))
        } else {
            Ok(())
        }
    }

    pub fn may_have_profile(&self, provider: &str, profile: &str) -> bool {
        self.providers
            .get(provider)
            .is_some_and(|known| known.allowed_profiles.contains(profile))
    }

    pub fn widens_profile(&self, profile: &str, endpoints: &[RecordedEndpoint]) -> bool {
        let Some(known) = self.profiles.get(profile) else {
            return true;
        };
        places(endpoints).any(|place| !known.allowed_places.contains(&place))
    }

    pub fn is_new_provider_report(&self, provider: &str) -> bool {
        self.providers
            .get(provider)
            .is_some_and(|known| !known.is_created)
    }

    pub fn is_new_import_report(&self, profile: &str, hides_platform_profile: bool) -> bool {
        let is_imported = |name: &str| self.profiles.get(name).map(|known| known.is_imported);
        let of_platform = candidates(profile).last().and_then(is_imported);
        is_imported(profile) == Some(false)
            && (!hides_platform_profile || of_platform == Some(true))
    }
}

fn unknown_profile(profile: &str) -> String {
    let (id, place, alternative) = match profile.split_once('/') {
        Some((workspace, id)) => (
            id,
            format!("for the workspace {workspace}"),
            ", or name the platform's with --global-profile",
        ),
        None => (profile, "for the platform".to_string(), ""),
    };
    format!(
        "the gateway has not reported importing the provider profile {id} {place} through this \
         interceptor, or it hides one of the platform's that was not, so what it adds is not \
         known. Import it, under another id if it is there already{alternative}"
    )
}

#[cfg(test)]
mod tests;
