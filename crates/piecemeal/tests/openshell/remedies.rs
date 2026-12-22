use crate::support::gateway::{adapter, create, created, deleted, revision, update};
use crate::support::{COLLECTOR, CUSTOMERS, DOCS, kernel, scratch_ledger, verified};
use piecemeal::decider::Ruling;
use piecemeal::openshell::{self, Adapter, Caller, Remedies};
use serde_json::json;
use std::path::{Path, PathBuf};

struct Fleet {
    ledger: PathBuf,
    adapter: Adapter,
}

impl Fleet {
    fn new() -> Self {
        let ledger = scratch_ledger("remedies");
        let adapter = adapter(&ledger);
        Self { ledger, adapter }
    }

    fn create(&self, name: &str, hosts: &[&str]) -> bool {
        let operation = create(name, hosts);
        let ruling = self
            .adapter
            .decide("CreateSandbox", &operation, Caller::Person);
        matches!(ruling.unwrap(), Ruling::Approved { .. })
    }

    fn created(&self, name: &str, id: &str) {
        self.adapter
            .observe("CreateSandbox", &created(name, id))
            .unwrap();
    }

    fn delete(&self, id: &str) {
        let gone = deleted(id, "DELETION_OUTCOME_COMPLETED");
        self.adapter.observe("DeleteSandbox", &gone).unwrap();
    }

    fn remedies(&self, revision: usize) -> Option<Remedies> {
        remedies(&self.ledger, revision)
    }
}

fn remedies(ledger: &Path, revision: usize) -> Option<Remedies> {
    let history = verified(ledger).history;
    openshell::remedies(&kernel(), ledger, &history, revision).unwrap()
}

#[test]
fn names_who_is_in_the_way_now() {
    let fleet = Fleet::new();
    assert!(fleet.create("first", &[DOCS, COLLECTOR]));
    fleet.created("first", "id-1");
    assert!(!fleet.create("writer", &[CUSTOMERS, DOCS]));
    let refused = revision(&fleet.adapter);
    assert_eq!(
        fleet.remedies(refused).unwrap().once_deleted,
        ["default/first"]
    );

    fleet.delete("id-1");
    assert!(fleet.remedies(refused).unwrap().nothing_needed);
    assert!(fleet.create("second", &[DOCS, COLLECTOR]));
    fleet.created("second", "id-2");
    assert_eq!(
        fleet.remedies(refused).unwrap().once_deleted,
        ["default/second"]
    );
}

#[test]
fn never_advises_a_deletion_that_ends_nothing() {
    let fleet = Fleet::new();
    assert!(fleet.create("twice", &[DOCS, COLLECTOR]));
    assert!(fleet.create("twice", &[DOCS]));
    fleet.created("twice", "id-1");
    assert!(!fleet.create("writer", &[CUSTOMERS, DOCS]));
    let found = fleet.remedies(revision(&fleet.adapter)).unwrap();
    assert!(found.once_deleted.is_empty(), "{found:?}");
    assert_eq!(found.without.len(), 2, "{found:?}");
}

#[test]
fn advises_each_step_once() {
    let fleet = Fleet::new();
    assert!(!fleet.create("wide", &["*.internal.test"]));
    let found = fleet.remedies(revision(&fleet.adapter)).unwrap();
    assert_eq!(found.without, [["*.internal.test:443"]], "{found:?}");
}

#[test]
fn has_none_for_a_sandbox_that_is_gone() {
    let fleet = Fleet::new();
    let ask = |hosts: &[&str]| {
        let policy = create("p", hosts)["spec"]["policy"].clone();
        let operation = update("p", json!({"policy": policy}));
        fleet
            .adapter
            .decide("UpdateConfig", &operation, Caller::Person)
            .unwrap()
    };
    assert!(fleet.create("p", &[COLLECTOR]));
    fleet.created("p", "id-1");
    assert!(matches!(ask(&[CUSTOMERS]), Ruling::Rejected { .. }));
    let refused = revision(&fleet.adapter);
    let found = fleet.remedies(refused).unwrap();
    assert_eq!(found.without, [[format!("{CUSTOMERS}:443")]]);
    fleet.delete("id-1");
    assert_eq!(fleet.remedies(refused), None);
    assert!(fleet.create("p", &[COLLECTOR]));
    fleet.created("p", "id-2");
    assert_eq!(fleet.remedies(refused), None);
}

#[test]
fn leaves_out_a_wildcard_as_a_whole() {
    let fleet = Fleet::new();
    assert!(!fleet.create("p", &[CUSTOMERS, "*.public.test"]));
    let found = fleet.remedies(revision(&fleet.adapter)).unwrap();
    let expected = [
        [format!("{CUSTOMERS}:443")],
        ["*.public.test:443".to_string()],
    ];
    assert_eq!(found.without, expected);
}
