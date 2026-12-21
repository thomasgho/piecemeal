//! What the ledger says about a gateway: which node each sandbox name stands for, which
//! sandboxes exist, what each node was given. All of it is worked out from the entries, so
//! an interceptor that starts again knows as much as before.
//!
//! A gateway gives a sandbox's name to another sandbox once the first is deleted. The two
//! are different nodes. The new one has not learned what the old one could have, and the old
//! one's grants can end.

use super::adapter::Mode;
use super::events::{Basis, Event, places};
use super::providers::Providers;
use crate::catalog::Place;
use crate::error::{self, Result};
use crate::kernel::Decision;
use crate::ledger::{Entry, History};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Default)]
struct NameState {
    /// How many nodes the name stood for that have ended.
    ended_nodes: usize,
    /// How many creations were allowed for the current node. The gateway may have carried out
    /// any of them, or none.
    allowed_creations: usize,
    /// The ids of the sandboxes the gateway reported creating for the current node, without
    /// those known to be deleted.
    live_ids: HashSet<String>,
}

impl NameState {
    /// Lets the name stand for a new node. The sandboxes that were live under the old one.
    fn end_node(&mut self) -> HashSet<String> {
        let ended_nodes = self.ended_nodes + 1;
        let ended = std::mem::take(self);
        self.ended_nodes = ended_nodes;
        ended.live_ids
    }
}

/// What a name stood for at some moment. If it is the same later, no creation was allowed under
/// the name in between, not even one for a new node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameUse {
    pub node: String,
    pub allowed_creations: usize,
}

#[derive(Debug, Default)]
pub struct GatewayState {
    names: HashMap<String, NameState>,
    deleted_ids: HashSet<String>,
    /// The places each node was allowed to reach at some time.
    allowed_places: HashMap<String, HashSet<Place>>,
    pub providers: Providers,
    /// The mode the ledger was started in, if a gateway's interceptor started it.
    pub mode: Option<Mode>,
    /// How many entries this state counts.
    pub revision: usize,
}

impl GatewayState {
    /// Counts the entries after the first `from`. Starting from 0 forgets everything limited_list
    /// so far.
    pub fn apply(&mut self, from: usize, entries: &[Entry]) -> Result<()> {
        if from == 0 {
            *self = Self::default();
        }
        for (index, entry) in entries.iter().enumerate() {
            let Some(basis) = entry.basis.as_ref().and_then(Basis::read) else {
                return error::ledger(format!(
                    "revision {} was not recorded by an interceptor this version can follow",
                    from + index + 1
                ));
            };
            self.apply_entry(&basis, matches!(entry.decision, Decision::Approve(_)));
        }
        self.revision = from + entries.len();
        Ok(())
    }

    fn apply_entry(&mut self, basis: &Basis, approved: bool) {
        // In advisory mode the gateway carries out what was rejected too.
        let took_effect = approved || self.mode == Some(Mode::Advisory);
        if approved && !basis.endpoints().is_empty() {
            let allowed = self.allowed_places.entry(basis.node.clone()).or_default();
            allowed.extend(places(basis.endpoints()));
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
                match name_shared {
                    true => _ = name.live_ids.remove(id),
                    false => {
                        name.end_node();
                        self.providers.detach_all(&basis.node);
                    }
                }
            }
            Event::NameFreed => {
                self.deleted_ids.extend(name.end_node());
                self.providers.detach_all(&basis.node);
            }
            Event::ProfileAllowed { .. }
            | Event::ProfileImported { .. }
            | Event::ProviderAllowed { .. }
            | Event::ProviderCreated { .. } => self.providers.apply(&basis.event),
            Event::ExportReleased { .. } | Event::LedgerRebased { .. } => {}
        }
    }

    /// The node a sandbox name stands for now: the name itself for the first sandbox that has
    /// it, `NAME:2` for the second, and so on.
    pub fn node(&self, name: &str) -> String {
        match self.names.get(name).map_or(0, |state| state.ended_nodes) {
            0 => name.to_string(),
            ended => format!("{name}:{}", ended + 1),
        }
    }

    /// Whether the node was already allowed every place and provider of an access request, so
    /// that recording it again would add nothing, under any catalog.
    pub fn was_allowed(&self, request: &Basis) -> bool {
        let allowed = self.allowed_places.get(&request.node);
        let has_place = |place: Place| allowed.is_some_and(|allowed| allowed.contains(&place));
        let mut providers = request.providers().iter();
        places(request.endpoints()).all(has_place)
            && providers.all(|provider| self.providers.is_attached(&request.node, provider))
    }

    pub fn has_live_sandbox(&self, name: &str) -> bool {
        let state = self.names.get(name);
        state.is_some_and(|state| !state.live_ids.is_empty())
    }

    pub fn is_live(&self, name: &str, id: &str) -> bool {
        let state = self.names.get(name);
        state.is_some_and(|state| state.live_ids.contains(id))
    }

    /// Whether to record the gateway's report of a created sandbox. Not if no creation was
    /// allowed under the name, or the report comes late or twice.
    pub fn is_new_report(&self, name: &str, id: &str) -> bool {
        let state = self.names.get(name);
        state.is_some_and(|state| state.allowed_creations > 0)
            && !self.deleted_ids.contains(id)
            && !self.is_live(name, id)
    }

    /// The name of each live sandbox, by its id.
    pub fn live_sandboxes(&self) -> BTreeMap<String, String> {
        let with_name = |(name, state): (&String, &NameState)| {
            let ids = state.live_ids.iter();
            ids.map(|id| (id.clone(), name.clone())).collect::<Vec<_>>()
        };
        self.names.iter().flat_map(with_name).collect()
    }

    pub fn name_of(&self, id: &str) -> Option<&str> {
        let mut names = self.names.iter();
        let (name, _) = names.find(|(_, state)| state.live_ids.contains(id))?;
        Some(name)
    }

    /// Whether the name may be of more than its one live sandbox. After two allowed creations
    /// the gateway may have carried out either, or one after the other was deleted, and the
    /// grants of both went to one node.
    pub fn is_shared(&self, name: &str) -> bool {
        let state = self.names.get(name);
        state.is_some_and(|state| state.allowed_creations > 1 || state.live_ids.len() > 1)
    }
}

impl GatewayState {
    /// The names whose nodes do not end with the deletion of one sandbox: the gateway may have
    /// carried out any of the creations that were allowed, or none.
    pub fn uncertain_names(&self) -> BTreeMap<String, NameUse> {
        let is_certain =
            |state: &NameState| state.allowed_creations == 1 && state.live_ids.len() == 1;
        let uncertain = (self.names.iter())
            .filter(|(_, state)| state.allowed_creations > 0 && !is_certain(state));
        uncertain
            .map(|(name, _)| (name.clone(), self.name_use(name)))
            .collect()
    }

    pub fn name_use(&self, name: &str) -> NameUse {
        let state = self.names.get(name);
        NameUse {
            node: self.node(name),
            allowed_creations: state.map_or(0, |state| state.allowed_creations),
        }
    }
}

/// The node a sandbox name stands for in a recorded history. In that of a gateway a name
/// without its workspace would be taken for a new sandbox, so it is an error.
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
    use super::{GatewayState, NameUse};
    use crate::kernel::Decision;
    use crate::ledger::Entry;
    use crate::openshell::Mode;
    use crate::openshell::events::{Basis, Event, RecordedEndpoint};
    use crate::plan::Change;

    fn entry(name: &str, event: Event, approved: bool) -> Entry {
        let basis = Basis {
            node: name.into(),
            sandbox_name: name.into(),
            event,
        };
        Entry {
            change: Change::Add(vec![]),
            decision: match approved {
                true => Decision::Approve(vec![]),
                false => Decision::Reject(vec!["s".into(), "t".into()]),
            },
            basis: Some(basis.to_value()),
        }
    }

    fn requested(creating: bool, hosts: &[&str]) -> Event {
        let endpoint = |host: &&str| RecordedEndpoint {
            host: host.to_string(),
            ports: vec![443],
        };
        Event::AccessRequested {
            creating,
            endpoints: hosts.iter().map(endpoint).collect(),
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
    fn a_name_stands_for_a_new_node_once_its_sandbox_is_deleted() {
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
        // A report of the deleted sandbox that comes late or twice is not limited_list.
        entries.push(entry("team/a", requested(true, &[]), true));
        update(&mut state, &entries);
        assert!(!state.is_new_report("team/a", "id-1") && state.is_new_report("team/a", "id-2"));

        // Counted all at once the entries give the same state.
        let again = state_of(&entries);
        assert_eq!(
            (again.node("team/a"), again.revision),
            ("team/a:2".into(), 4)
        );
        assert_eq!(again.name_use("team/a"), used("team/a:2", 1));
    }

    #[test]
    fn only_a_creation_the_gateway_carried_out_is_counted() {
        let rejected = entry("a", requested(true, &[]), false);
        let change = entry("a", requested(false, &[]), true);
        let state = state_of(&[rejected.clone(), change]);
        assert!(!state.is_new_report("a", "id-1"));
        // In advisory mode the gateway carries out what was rejected.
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

    /// Two sandboxes under one name may be reported in either order. Each may ask for changes,
    /// and the deletion of one does not end the node they share.
    #[test]
    fn two_sandboxes_under_a_name_keep_its_node() {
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

        // Once the gateway has neither, the name is free. A late report does not take it.
        assert_eq!(state.uncertain_names(), [("a".into(), used("a", 2))].into());
        entries.push(entry("a", Event::NameFreed, true));
        entries.push(entry("a", requested(true, &[]), true));
        let state = state_of(&entries);
        assert_eq!(state.node("a"), "a:2");
        assert!(!state.is_shared("a") && !state.is_live("a", "id-2"));
        assert!(!state.is_new_report("a", "id-2") && state.is_new_report("a", "id-3"));
        // A creation that nobody reported may not have been carried out.
        assert_eq!(
            state.uncertain_names(),
            [("a".into(), used("a:2", 1))].into()
        );
        entries.push(entry("a", created("id-3"), true));
        assert_eq!(state_of(&entries).uncertain_names(), [].into());
    }

    #[test]
    fn a_node_was_allowed_its_places_however_they_come_together() {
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
    fn an_entry_that_cannot_be_read_is_an_error() {
        let mut unknown = entry("a", created("id-1"), true);
        unknown.basis = Some(serde_json::json!({"node": "a", "event": "renamed"}));
        let mut state = GatewayState::default();
        let error = state.apply(3, &[unknown]).unwrap_err().to_string();
        assert!(error.contains("revision 4 was not recorded by"), "{error}");
    }
}
