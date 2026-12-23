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
