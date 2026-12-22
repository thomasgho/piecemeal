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

    /// The name of the sandbox behind a node, if deleting it would end the node's grants.
    pub fn name_ended_by_deletion(&self, node: &str) -> Option<&str> {
        let mut names = self.names.keys();
        let name = names.find(|name| self.node(name) == node)?;
        (self.has_live_sandbox(name) && !self.is_shared(name)).then_some(name)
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
mod tests {
    use super::{GatewayState, NameUse, bare_name};
    use crate::graph::Change;
    use crate::kernel::Decision;
    use crate::ledger::Entry;
    use crate::openshell::Mode;
    use crate::openshell::events::{Basis, Event, RecordedEndpoint};

    fn entry(name: &str, event: Event, approved: bool) -> Entry {
        let basis = Basis {
            node: name.into(),
            sandbox_name: name.into(),
            event,
        };
        Entry {
            change: Change::Add(vec![]),
            decision: if approved {
                Decision::Approve(vec![])
            } else {
                Decision::Reject(vec!["s".into(), "t".into()])
            },
            basis: Some(basis.to_value()),
        }
    }

    fn requested(creating: bool, hosts: &[&str]) -> Event {
        Event::AccessRequested {
            creating,
            endpoints: hosts
                .iter()
                .map(|host| RecordedEndpoint {
                    host: host.to_string(),
                    ports: vec![443],
                })
                .collect(),
            providers: vec![],
        }
    }

    fn used(node: &str, allowed_creations: usize) -> NameUse {
        NameUse {
            node: node.into(),
            allowed_creations,
        }
    }

    fn created(id: &str) -> Event {
        Event::SandboxCreated { id: id.into() }
    }

    fn deleted(id: &str, name_shared: bool) -> Event {
        let id = id.into();
        Event::SandboxDeleted { id, name_shared }
    }

    fn update(state: &mut GatewayState, entries: &[Entry]) {
        let from = state.revision;
        state.apply(from, &entries[from..]).unwrap();
    }

    fn state_of(entries: &[Entry]) -> GatewayState {
        let mut state = GatewayState::default();
        update(&mut state, entries);
        state
    }

    #[test]
    fn bare_names() {
        for node in ["oc-a", "team/oc-a", "team/oc-a:2"] {
            assert_eq!(bare_name(node), "oc-a", "{node}");
        }
    }

    #[test]
    fn deleted_name_gets_new_node() {
        let mut state = GatewayState::default();
        let mut entries = vec![entry("team/a", requested(true, &[]), true)];
        update(&mut state, &entries);
        assert_eq!(state.node("team/a"), "team/a");
        assert!(!state.has_live_sandbox("team/a"));
        assert!(state.is_new_report("team/a", "id-1") && !state.is_new_report("team/b", "id-1"));

        entries.push(entry("team/a", created("id-1"), true));
        update(&mut state, &entries);
        assert!(state.has_live_sandbox("team/a") && state.is_live("team/a", "id-1"));
        assert!(!state.is_live("team/a", "id-2") && !state.is_live("team/a", ""));
        assert_eq!(state.name_of("id-1"), Some("team/a"));
        assert_eq!(state.name_of("id-2"), None);
        assert!(!state.is_shared("team/a") && !state.is_new_report("team/a", "id-1"));

        entries.push(entry("team/a", deleted("id-1", false), true));
        update(&mut state, &entries);
        assert_eq!(state.node("team/a"), "team/a:2");
        assert!(!state.has_live_sandbox("team/a"));
        assert_eq!(state.node("team/b"), "team/b");
        entries.push(entry("team/a", requested(true, &[]), true));
        update(&mut state, &entries);
        assert!(!state.is_new_report("team/a", "id-1") && state.is_new_report("team/a", "id-2"));

        let again = state_of(&entries);
        assert_eq!(
            (again.node("team/a"), again.revision),
            ("team/a:2".into(), 4)
        );
        assert_eq!(again.name_use("team/a"), used("team/a:2", 1));
    }

    #[test]
    fn counts_only_effective_creations() {
        let rejected = entry("a", requested(true, &[]), false);
        let change = entry("a", requested(false, &[]), true);
        let state = state_of(&[rejected.clone(), change]);
        assert!(!state.is_new_report("a", "id-1"));
        let mode = Mode::Advisory;
        let start = entry(
            "",
            Event::LedgerStarted {
                mode,
                id: "l".into(),
            },
            true,
        );
        assert!(state_of(&[start, rejected]).is_new_report("a", "id-1"));
    }

    #[test]
    fn shared_name_keeps_node() {
        let mut entries = vec![
            entry("a", requested(true, &[]), true),
            entry("a", requested(true, &[]), true),
            entry("a", created("id-2"), true),
            entry("a", created("id-1"), true),
        ];
        let state = state_of(&entries);
        assert!(state.is_live("a", "id-1") && state.is_live("a", "id-2"));
        assert!(state.is_shared("a"));

        entries.push(entry("a", deleted("id-1", true), true));
        let state = state_of(&entries);
        assert_eq!(state.node("a"), "a");
        assert!(!state.is_live("a", "id-1") && state.is_live("a", "id-2"));
        assert!(state.is_shared("a") && !state.is_new_report("a", "id-1"));

        assert_eq!(state.uncertain_names(), [("a".into(), used("a", 2))].into());
        entries.push(entry("a", Event::NameFreed {}, true));
        entries.push(entry("a", requested(true, &[]), true));
        let state = state_of(&entries);
        assert_eq!(state.node("a"), "a:2");
        assert!(!state.is_shared("a") && !state.is_live("a", "id-2"));
        assert!(!state.is_new_report("a", "id-2") && state.is_new_report("a", "id-3"));
        assert_eq!(
            state.uncertain_names(),
            [("a".into(), used("a:2", 1))].into()
        );
        entries.push(entry("a", created("id-3"), true));
        assert_eq!(state_of(&entries).uncertain_names(), [].into());
    }

    #[test]
    fn allowed_places_accumulate() {
        let state = state_of(&[
            entry("a", requested(false, &["x.test"]), true),
            entry("a", requested(false, &["y.test"]), true),
            entry("a", requested(false, &["z.test"]), false),
        ]);
        let was_allowed = |node: &str, hosts: &[&str]| {
            state.was_allowed(&Basis {
                node: node.into(),
                sandbox_name: node.into(),
                event: requested(false, hosts),
            })
        };
        assert!(was_allowed("a", &["y.test", "x.test"]) && was_allowed("b", &[]));
        assert!(!was_allowed("a", &["x.test", "z.test"]) && !was_allowed("b", &["x.test"]));
    }

    #[test]
    fn rejects_unreadable_entry() {
        let mut unknown = entry("a", created("id-1"), true);
        unknown.basis = Some(serde_json::json!({"node": "a", "event": {"kind": "renamed"}}));
        let mut state = GatewayState::default();
        let error = state.apply(3, &[unknown]).unwrap_err().to_string();
        assert!(error.contains("revision 4 was not recorded by"), "{error}");
    }
}
