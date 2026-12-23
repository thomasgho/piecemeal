use crate::support::gateway::{create, revision};
use crate::support::{CATALOG, COLLECTOR, CUSTOMERS, catalog, kernel, scratch_ledger, verified};
use piecemeal::decider::{Decider, Ruling, Transaction};
use piecemeal::openshell::Caller;
use piecemeal::openshell::{self, Adapter, Mode};
use serde_json::json;
use std::fs;
use std::path::Path;

#[test]
fn ledger_keeps_its_mode() {
    let catalog = || catalog(CATALOG);
    let open = |ledger: &Path| Adapter::open(kernel(), catalog(), ledger.to_path_buf());
    let start =
        |ledger: &Path, mode| Adapter::start(kernel(), catalog(), ledger.to_path_buf(), mode);
    let refused = |opened: piecemeal::error::Result<Adapter>| opened.err().unwrap().to_string();
    for (name, mode) in [("advised", Mode::Advisory), ("enforced", Mode::Enforcing)] {
        let ledger = scratch_ledger(name);
        assert!(refused(open(&ledger)).contains("there is no ledger here"));
        assert!(!ledger.exists());
        fs::write(&ledger, "").unwrap();
        assert!(refused(open(&ledger)).contains("the ledger is empty"));
        assert_eq!(revision(&start(&ledger, mode).unwrap()), 1);
        assert_eq!(open(&ledger).unwrap().mode(), mode);
        assert!(refused(start(&ledger, mode)).contains("a ledger here already"));
    }

    let ledger = scratch_ledger("advisory-refused");
    let advised = start(&ledger, Mode::Advisory).unwrap();
    let leaky = create("a", &[CUSTOMERS, COLLECTOR]);
    let ruling = advised
        .decide("CreateSandbox", &leaky, Caller::Person)
        .unwrap();
    assert!(matches!(ruling, Ruling::Rejected { revision: 2, .. }));
    let history = verified(&ledger);
    let out = ledger.with_file_name("again.sqlite");
    let error = openshell::rebase(kernel(), &history, catalog(), "operator", &out).unwrap_err();
    assert!(
        error.to_string().contains("started in advisory mode"),
        "{error}"
    );
    assert!(!out.exists());
}

#[test]
fn rejects_unknown_entry_fields() {
    let catalog = || catalog(CATALOG);
    for (name, event) in [
        (
            "more",
            json!({"kind": "access_requested", "creating": true, "endpoints": [], "more": 1}),
        ),
        ("freed", json!({"kind": "name_freed", "more": 1})),
        ("kind", json!({"kind": "renamed"})),
    ] {
        let ledger = scratch_ledger(name);
        let basis = json!({"node": "default/a", "sandbox_name": "default/a", "event": event});
        let first = |transaction: &mut Transaction| transaction.record_event(basis);
        drop(Decider::create(kernel(), catalog(), ledger.clone(), first).unwrap());
        let error = Adapter::open(kernel(), catalog(), ledger);
        let error = error.err().unwrap().to_string();
        assert!(error.contains("revision 1 was not recorded by"), "{error}");
    }
}

#[test]
fn heads_are_unique() {
    let heads = ["one", "two"].map(|name| {
        let ledger = scratch_ledger(name);
        let adapter = crate::support::gateway::adapter(&ledger);
        let operation = create("a", &[CUSTOMERS]);
        adapter
            .decide("CreateSandbox", &operation, Caller::Person)
            .unwrap();
        verified(&ledger).history.head
    });
    assert_ne!(heads[0], heads[1]);
}
