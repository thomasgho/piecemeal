//! Starting a ledger for a gateway, and opening it again.

use crate::support::gateway::{create, revision};
use crate::support::{CATALOG, COLLECTOR, CUSTOMERS, catalog, kernel, scratch_ledger, verified};
use piecemeal::decider::{Decider, Ruling, Transaction};
use piecemeal::openshell::Caller;
use piecemeal::openshell::{self, Adapter, Mode};
use serde_json::json;
use std::fs;
use std::path::Path;

/// A ledger is started for one mode. While nothing is enforced the gateway goes on with
/// what is refused and with what it could not ask, so what such a ledger holds is less
/// than the fleet, whether or not anything was refused.
#[test]
fn a_ledger_keeps_to_the_mode_it_was_started_in() {
    let catalog = || catalog(CATALOG);
    let open = |ledger: &Path| Adapter::open(kernel(), catalog(), ledger.to_path_buf());
    let start =
        |ledger: &Path, mode| Adapter::start(kernel(), catalog(), ledger.to_path_buf(), mode);
    let refused = |opened: piecemeal::error::Result<Adapter>| opened.err().unwrap().to_string();
    for (name, mode) in [("advised", Mode::Advisory), ("enforced", Mode::Enforcing)] {
        let ledger = scratch_ledger(name);
        // A ledger that is missing is not a new one, before anything was decided too.
        assert!(refused(open(&ledger)).contains("there is no ledger here"));
        assert!(!ledger.exists());
        // Nor is one that was cut to nothing.
        fs::write(&ledger, "").unwrap();
        assert!(refused(open(&ledger)).contains("only an empty file"));
        assert_eq!(revision(&start(&ledger, mode).unwrap()), 1);
        assert_eq!(open(&ledger).unwrap().mode(), mode);
        assert!(refused(start(&ledger, mode)).contains("a ledger here already"));
    }

    // What an advisory ledger refused went ahead, so it is not decided again as if it had
    // not.
    let ledger = scratch_ledger("advisory-refused");
    let advised = start(&ledger, Mode::Advisory).unwrap();
    let leaky = create("a", &[CUSTOMERS, COLLECTOR]);
    let ruling = advised
        .decide("CreateSandbox", &leaky, Caller::Person)
        .unwrap();
    assert!(matches!(ruling, Ruling::Rejected { revision: 2, .. }));
    let history = verified(&ledger).0;
    let out = ledger.with_file_name("again.sqlite");
    let error = openshell::rebase(kernel(), &history, catalog(), "operator", &out).unwrap_err();
    assert!(
        error.to_string().contains("started in advisory mode"),
        "{error}"
    );
    assert!(!out.exists());
}

/// An entry that says more than this version reads could mean something else, as those of
/// an earlier version that marked what was not enforced.
#[test]
fn an_entry_that_says_more_than_is_read_stops_the_interceptor() {
    let catalog = || catalog(CATALOG);
    let ledger = scratch_ledger("more");
    let more = json!({"node": "default/a", "sandbox_name": "default/a", "event": "access_requested",
        "creating": true, "endpoints": [], "advisory": true});
    let first = |transaction: &mut Transaction| transaction.record_event("default/a", &more);
    drop(Decider::create(kernel(), catalog(), ledger.clone(), first).unwrap());
    let error = Adapter::open(kernel(), catalog(), ledger);
    let error = error.err().unwrap().to_string();
    assert!(error.contains("revision 1 was not recorded by"), "{error}");
}
