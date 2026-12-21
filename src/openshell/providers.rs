//! What providers add to the sandboxes they are attached to.
//!
//! A provider is created with a type, the type names a provider profile, and the profile
//! names endpoints. A sandbox with the provider reaches them besides those of its policy.
//! The request that creates the sandbox names only the provider, so what profiles and
//! providers hold has to be known before.
//!
//! The gateway does not say which of two changes it made last. So a profile counts for every
//! endpoint it was ever allowed, and a provider for every profile. One that existed before
//! the interceptor is not known at all. It becomes known when the gateway reports importing
//! or creating it, which the gateway refuses to do while there is another of the same name.

use super::events::{Event, RecordedEndpoint, places};
use crate::catalog::Place;
use crate::error::{self, Result};
use std::collections::{BTreeSet, HashMap, HashSet};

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

/// Profiles go by `WORKSPACE/ID`, or by `ID` if they are the platform's, for all workspaces.
/// Providers go by `WORKSPACE/NAME`.
#[derive(Debug, Default)]
pub struct Providers {
    profiles: HashMap<String, Profile>,
    providers: HashMap<String, Provider>,
    /// The nodes each provider is attached to.
    attached: HashMap<String, HashSet<String>>,
}

/// The profiles the gateway may use for a name: that of the workspace or, if there is none,
/// the platform's with the same id.
fn candidates(profile: &str) -> impl Iterator<Item = &str> {
    let of_platform = profile.split_once('/').map(|(_, id)| id);
    [profile].into_iter().chain(of_platform)
}

impl Providers {
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::ProfileAllowed { profile, endpoints } => {
                let profile = self.profiles.entry(profile.clone()).or_default();
                profile.allowed_places.extend(places(endpoints));
            }
            Event::ProfileImported { profile } => {
                let profile = self.profiles.entry(profile.clone()).or_default();
                profile.is_imported = true;
            }
            Event::ProviderAllowed { provider, profile } => {
                let provider = self.providers.entry(provider.clone()).or_default();
                provider.allowed_profiles.insert(profile.clone());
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
            | Event::NameFreed
            | Event::ExportReleased { .. } => {}
        }
    }

    pub fn attach(&mut self, node: &str, providers: &[String]) {
        for provider in providers {
            let nodes = self.attached.entry(provider.clone()).or_default();
            nodes.insert(node.to_string());
        }
    }

    /// Detaches every provider from a node that has ended.
    pub fn detach_all(&mut self, node: &str) {
        self.attached.retain(|_, nodes| {
            nodes.remove(node);
            !nodes.is_empty()
        });
    }

    pub fn is_attached(&self, node: &str, provider: &str) -> bool {
        let nodes = self.attached.get(provider);
        nodes.is_some_and(|nodes| nodes.contains(node))
    }

    /// Every endpoint a provider may add to a sandbox.
    pub fn endpoints_of(&self, provider: &str) -> Result<Vec<RecordedEndpoint>> {
        let known = self.providers.get(provider);
        let Some(known) = known.filter(|known| known.is_created) else {
            return error::unresolved(format!(
                "the gateway has not reported creating the provider {provider} through this \
                 interceptor, so what it adds is not known. Delete it and create it again"
            ));
        };
        let profiles = known.allowed_profiles.iter();
        let profiles = profiles.flat_map(|name| candidates(name));
        let profiles = profiles.filter_map(|name| self.profiles.get(name));
        let places: BTreeSet<&Place> = profiles
            .flat_map(|profile| &profile.allowed_places)
            .collect();
        let endpoint = |(host, port): &Place| RecordedEndpoint {
            host: host.clone(),
            ports: vec![*port],
        };
        Ok(places.into_iter().map(endpoint).collect())
    }

    /// Refuses a profile an endpoint it did not have if a provider with the profile is
    /// attached to a sandbox, which would then reach the endpoint without being decided.
    pub fn check_profile(&self, profile: &str, endpoints: &[RecordedEndpoint]) -> Result<()> {
        let known = self.profiles.get(profile);
        let is_new =
            |place: &Place| known.is_none_or(|known| !known.allowed_places.contains(place));
        let Some((host, port)) = places(endpoints).find(is_new) else {
            return Ok(());
        };
        let has_profile = |provider: &String| {
            let known = self.providers.get(provider);
            let mut profiles = known.into_iter().flat_map(|known| &known.allowed_profiles);
            profiles.any(|name| candidates(name).any(|name| name == profile))
        };
        match self.attached.keys().any(has_profile) {
            // The provider may be of a workspace the caller is not to know about, so it is not
            // named.
            true => error::unresolved(format!(
                "a sandbox has or had a provider of the type {profile}, and this would add \
                 {host}:{port} to what it reaches. Import the profile under another id and create \
                 a provider of that type"
            )),
            false => Ok(()),
        }
    }

    /// Refuses to create a provider with a profile that is not known, or with another profile
    /// than one of the same name that is attached to a sandbox.
    pub fn check_provider(&self, provider: &str, profile: &str) -> Result<()> {
        if !self
            .profiles
            .get(profile)
            .is_some_and(|known| known.is_imported)
        {
            return error::unresolved(unknown_profile(profile));
        }
        let changes = !self.may_have_profile(provider, profile);
        match changes && self.attached.contains_key(provider) {
            true => error::unresolved(format!(
                "a sandbox has the provider {provider}, which was of another type. Choose \
                 another name"
            )),
            false => Ok(()),
        }
    }

    pub fn may_have_profile(&self, provider: &str, profile: &str) -> bool {
        let known = self.providers.get(provider);
        known.is_some_and(|known| known.allowed_profiles.contains(profile))
    }

    /// Whether allowing a profile these endpoints has to be recorded.
    pub fn widens_profile(&self, profile: &str, endpoints: &[RecordedEndpoint]) -> bool {
        let Some(known) = self.profiles.get(profile) else {
            return true;
        };
        places(endpoints).any(|place| !known.allowed_places.contains(&place))
    }

    /// Whether to record the gateway's report that it created a provider. Not if it was not
    /// allowed here, or was reported before.
    pub fn is_new_provider_report(&self, provider: &str) -> bool {
        let known = self.providers.get(provider);
        known.is_some_and(|known| !known.is_created)
    }

    /// Whether to record the gateway's report that it imported a profile. If the profile
    /// hides one of the platform, that one must be known too, since the gateway goes back to
    /// it when this one is deleted.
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
