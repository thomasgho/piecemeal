use super::events::{Basis, Event, Mode, places};
use super::providers::Providers;
use crate::catalog::Place;
use crate::error::{self, Result};
use crate::ledger::{Entry, History};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Default)]
struct NameState {
    ended_nodes: usize,
    allowed_creations: usize,
    live_ids: HashSet<String>,
}

impl NameState {
    fn end_node(&mut self) -> HashSet<String> {
        let ended_nodes = self.ended_nodes + 1;
        let ended = std::mem::take(self);
        self.ended_nodes = ended_nodes;
        ended.live_ids
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameUse {
    pub node: String,
    pub allowed_creations: usize,
}

#[derive(Debug, Default)]
pub struct GatewayState {
    names: HashMap<String, NameState>,
    deleted_ids: HashSet<String>,
    allowed_places: HashMap<String, HashSet<Place>>,
    pub providers: Providers,
    pub mode: Option<Mode>,
    pub revision: usize,
}

impl GatewayState {
    pub fn apply(&mut self, from: usize, entries: &[Entry]) -> Result<()> {
        if from == 0 {
            *self = Self::default();
        }
        for (index, entry) in entries.iter().enumerate() {
            let Some(basis) = Basis::of(entry) else {
                return error::ledger(format!(
                    "revision {} was not recorded by an interceptor this version can follow",
                    from + index + 1
                ));
            };
            self.apply_entry(&basis, entry.is_approved());
        }
        self.revision = from + entries.len();
        Ok(())
    }

    fn apply_entry(&mut self, basis: &Basis, approved: bool) {
        let took_effect = approved || self.mode == Some(Mode::Advisory);
        if approved && !basis.endpoints().is_empty() {
            self.allowed_places
                .entry(basis.node.clone())
                .or_default()
                .extend(places(basis.endpoints()));
        }
        if took_effect {
            self.providers.attach(&basis.node, basis.providers());
        }
        let name = self.names.entry(basis.sandbox_name.clone()).or_default();
        match &basis.event {
            Event::LedgerStarted { mode, .. } => self.mode = Some(*mode),
            Event::AccessRequested { creating, .. } => {
                name.allowed_creations += usize::from(*creating && took_effect);
            }
            Event::SandboxCreated { id } => _ = name.live_ids.insert(id.clone()),
            Event::SandboxDeleted { id, name_shared } => {
                self.deleted_ids.insert(id.clone());
                if *name_shared {
                    name.live_ids.remove(id);
                } else {
                    name.end_node();
                    self.providers.detach_all(&basis.node);
                }
            }
            Event::NameFreed {} => {
                self.deleted_ids.extend(name.end_node());
                self.providers.detach_all(&basis.node);
            }
            Event::ProfileAllowed { .. }
            | Event::ProfileImported { .. }
            | Event::ProviderAllowed { .. }
            | Event::ProviderCreated { .. } => self.providers.apply(&basis.event),
            Event::FileReleased { .. } | Event::LedgerRebased { .. } => {}
        }
    }

    pub fn node(&self, name: &str) -> String {
        match self.names.get(name).map_or(0, |state| state.ended_nodes) {
            0 => name.to_string(),
            ended => format!("{name}:{}", ended + 1),
        }
    }

    pub fn was_allowed(&self, request: &Basis) -> bool {
        let allowed = self.allowed_places.get(&request.node);
        places(request.endpoints())
            .all(|place| allowed.is_some_and(|allowed| allowed.contains(&place)))
            && request
                .providers()
                .iter()
                .all(|provider| self.providers.is_attached(&request.node, provider))
    }

    pub fn has_live_sandbox(&self, name: &str) -> bool {
        self.names
            .get(name)
            .is_some_and(|state| !state.live_ids.is_empty())
    }

    pub fn is_live(&self, name: &str, id: &str) -> bool {
        self.names
            .get(name)
            .is_some_and(|state| state.live_ids.contains(id))
    }

    pub fn is_new_report(&self, name: &str, id: &str) -> bool {
        self.names
            .get(name)
            .is_some_and(|state| state.allowed_creations > 0)
            && !self.deleted_ids.contains(id)
            && !self.is_live(name, id)
    }

    pub fn live_sandboxes(&self) -> BTreeMap<String, String> {
        self.names
            .iter()
            .flat_map(|(name, state)| {
                state
                    .live_ids
                    .iter()
                    .map(|id| (id.clone(), name.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    pub fn name_of(&self, id: &str) -> Option<&str> {
        let (name, _) = self
            .names
            .iter()
            .find(|(_, state)| state.live_ids.contains(id))?;
        Some(name)
    }

    pub fn is_shared(&self, name: &str) -> bool {
        self.names
            .get(name)
            .is_some_and(|state| state.allowed_creations > 1 || state.live_ids.len() > 1)
    }

    pub fn uncertain_names(&self) -> BTreeMap<String, NameUse> {
        self.names
            .iter()
            .filter(|(_, state)| {
                state.allowed_creations > 1
                    || (state.allowed_creations == 1 && state.live_ids.is_empty())
            })
            .map(|(name, _)| (name.clone(), self.name_use(name)))
            .collect()
    }

    pub fn name_use(&self, name: &str) -> NameUse {
        NameUse {
            node: self.node(name),
            allowed_creations: self
                .names
                .get(name)
                .map_or(0, |state| state.allowed_creations),
        }
    }
}

/// The sandbox's name without its workspace, or the count a name taken again is given.
pub fn bare_name(node: &str) -> &str {
    let name = node.rsplit_once('/').map_or(node, |(_, name)| name);
    name.split_once(':').map_or(name, |(name, _)| name)
}

pub fn current_node(history: &History, name: &str) -> Result<String> {
    let mut state = GatewayState::default();
    state.apply(0, &history.entries)?;
    if state.mode.is_some() && !name.contains('/') {
        return error::invalid(format!(
            "this is a gateway's ledger, in which a sandbox goes by WORKSPACE/NAME, such as \
             default/{name}"
        ));
    }
    Ok(state.node(name))
}

#[cfg(test)]
mod tests;
