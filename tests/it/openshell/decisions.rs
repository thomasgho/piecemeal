//! What is decided about an operation, and what is recorded of it.

use crate::support::gateway::{
    self, adapter, create, created, deleted, policy, revision, update, with_catalog,
};
use crate::support::{
    CATALOG, COLLECTOR, CUSTOMERS, DOCS, kernel, scratch_ledger, strings, verified,
};
use piecemeal::catalog::Catalog;
use piecemeal::decider::Ruling;
use piecemeal::openshell::Adapter;
use piecemeal::openshell::Caller;
use serde_json::{Value, json};

#[test]
fn a_gateway_s_operations_are_decided_against_those_before_them() {
    let ledger = scratch_ledger("adapter");
    let adapter = adapter(&ledger);
    let decide = |method: &str, operation: Value| {
        adapter.decide(method, &operation, Caller::Person).unwrap()
    };

    // What cannot be classified records nothing and adds no entry to the one that starts the ledger. A creation is
    // recorded whatever it grants: the name then stands for a sandbox.
    let unlisted = decide("CreateSandbox", create("probe", &["10.0.5.20"]));
    assert!(matches!(unlisted, Ruling::Unresolved(_)));
    assert_eq!(revision(&adapter), 1);
    let idle = decide("CreateSandbox", create("idle", &[]));
    let recorded = |revision| Ruling::Approved {
        revision,
        newly_exposed: vec![],
    };
    assert_eq!(idle, recorded(2));

    let writer = decide("CreateSandbox", create("writer", &[CUSTOMERS, DOCS]));
    assert_eq!(
        writer,
        Ruling::Approved {
            revision: 3,
            newly_exposed: strings(&["default/writer", "docs"]),
        }
    );
    let publisher = decide("CreateSandbox", create("publisher", &[DOCS, COLLECTOR]));
    let route = [
        "customer-data",
        "default/writer",
        "docs",
        "default/publisher",
        "release-collector",
    ];
    assert_eq!(
        publisher,
        Ruling::Rejected {
            revision: 4,
            route: strings(&route),
        }
    );

    // Asking again is answered from the entry that refused it, and adds none.
    let retried = decide("CreateSandbox", create("publisher", &[DOCS, COLLECTOR]));
    assert_eq!(retried, publisher);

    // The rejected sandbox never began, so it can be created with less.
    let reader = decide("CreateSandbox", create("publisher", &[DOCS]));
    assert_eq!(
        reader,
        Ruling::Approved {
            revision: 5,
            newly_exposed: strings(&["default/publisher"]),
        }
    );
    // A sandbox can be changed once the gateway reports that it created it. Until then the
    // name may be of a sandbox that was there before, with grants nobody decided.
    let added = json!({"mergeOperations": [{"addRule": {"ruleName": "out", "rule":
        {"name": "out", "endpoints": [{"host": "example.com", "port": 443.0}]}}}]});
    let early = decide("UpdateConfig", update("publisher", added.clone()));
    assert!(matches!(early, Ruling::Unresolved(reason) if reason.contains("has not reported")));
    for (name, id) in [("writer", "w-1"), ("publisher", "p-1")] {
        assert_eq!(
            adapter
                .observe("CreateSandbox", &created(name, id))
                .unwrap(),
            None
        );
    }
    let widened = decide("UpdateConfig", update("publisher", added));
    let route = [
        "customer-data",
        "default/writer",
        "docs",
        "default/publisher",
        "public",
    ];
    assert_eq!(
        widened,
        Ruling::Rejected {
            revision: 8,
            route: strings(&route),
        }
    );
    let replaced = decide(
        "UpdateConfig",
        update("publisher", json!({"policy": policy(&[DOCS])})),
    );
    // A sandbox sends its whole policy back, and a gateway sends it again when part of it
    // changes. A policy the sandbox was given before is not decided or recorded twice.
    assert_eq!(replaced, Ruling::Unaffected);
    let leaked = decide(
        "UpdateConfig",
        update("writer", json!({"policy": policy(&[DOCS, COLLECTOR])})),
    );
    let route = ["customer-data", "default/writer", "release-collector"];
    assert_eq!(
        leaked,
        Ruling::Rejected {
            revision: 9,
            route: strings(&route),
        }
    );

    // A removal is not relied on until it is confirmed, so it records nothing.
    let removed = json!({"mergeOperations": [{"removeEndpoint": {"host": DOCS, "port": 443.0}}]});
    assert_eq!(
        decide("UpdateConfig", update("writer", removed)),
        Ruling::Unaffected
    );

    // A create that is sent again, as after a timeout, is the same grant and is allowed.
    // It is recorded: the name may now stand for two sandboxes. A third changes nothing.
    let again = decide("CreateSandbox", create("writer", &[CUSTOMERS, DOCS]));
    assert_eq!(again, recorded(10));
    let third = decide("CreateSandbox", create("writer", &[CUSTOMERS, DOCS]));
    assert_eq!(third, Ruling::Unaffected);

    let added = |host: &str| {
        json!({"mergeOperations": [{"addRule": {"ruleName": "more", "rule":
            {"name": "more", "endpoints": [{"host": host, "port": 443.0}]}}}]})
    };
    for (method, operation, reason) in [
        // A change to a sandbox that was there before says nothing of what it has, and
        // neither does its whole policy: it may have a provider or a template.
        (
            "UpdateConfig",
            update("legacy", added(COLLECTOR)),
            "has not reported creating default/legacy",
        ),
        (
            "UpdateConfig",
            update("legacy", json!({"policy": policy(&[DOCS])})),
            "has not reported creating default/legacy",
        ),
        // The gateway's names are taken exactly, and only names it gives out are taken.
        (
            "CreateSandbox",
            create("Writer", &[]),
            "\"Writer\" is not a name a gateway gives out",
        ),
        (
            "UpdateConfig",
            update("writer", json!({"global": true})),
            "global policy",
        ),
        ("ExposeService", json!({}), "not an operation"),
    ] {
        match adapter.decide(method, &operation, Caller::Person).unwrap() {
            Ruling::Unresolved(found) => assert!(found.contains(reason), "{found}"),
            other => panic!("{reason}: {other:?}"),
        }
    }

    let (history, outcome) = verified(&ledger);
    assert_eq!(history.entries.len(), 10);
    assert!(outcome.exposed.contains(&"default/publisher".to_string()));

    // Another catalog would give the recorded names another meaning.
    let other = CATALOG.replace("  docs:", "  wiki:");
    let other = Catalog::read(other.as_bytes()).unwrap();
    let stale = Adapter::open(kernel(), other, ledger.clone());
    let stale = stale.err().unwrap().to_string();
    assert!(stale.contains("started with another catalog"), "{stale}");
}

/// A policy that was refused is not one the node was given. When it is approved later it
/// is recorded with what it was decided from, like any policy the node is given first.
#[test]
fn a_policy_that_was_refused_is_recorded_when_it_is_approved() {
    let ledger = scratch_ledger("refused");
    let adapter = adapter(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    let gone = |id: &str| deleted(id, "DELETION_OUTCOME_COMPLETED");
    // The relay passes what the store holds on to the collector. A sandbox that read the
    // secret may then not write the store.
    assert!(matches!(
        create("relay", &[DOCS, COLLECTOR]),
        Ruling::Approved { .. }
    ));
    adapter
        .observe("CreateSandbox", &created("relay", "id-1"))
        .unwrap();
    assert!(matches!(create("x", &[CUSTOMERS]), Ruling::Approved { .. }));
    adapter
        .observe("CreateSandbox", &created("x", "id-2"))
        .unwrap();
    let wider = update("x", json!({"policy": policy(&[CUSTOMERS, DOCS])}));
    let refused = adapter
        .decide("UpdateConfig", &wider, Caller::Person)
        .unwrap();
    assert!(matches!(refused, Ruling::Rejected { .. }), "{refused:?}");
    // With the relay gone it may.
    assert!(
        adapter
            .observe("DeleteSandbox", &gone("id-1"))
            .unwrap()
            .is_some()
    );
    let approved = adapter
        .decide("UpdateConfig", &wider, Caller::Person)
        .unwrap();
    assert!(matches!(approved, Ruling::Approved { .. }), "{approved:?}");
    let history = verified(&ledger).0;
    assert!(history.entries.last().unwrap().basis.is_some());
}

/// The ledger keeps every endpoint a sandbox was given, and each once, however a policy
/// is written.
#[test]
fn a_policy_written_another_way_is_not_recorded_again() {
    let ledger = scratch_ledger("spelled");
    let adapter = adapter(&ledger);
    let hosts = ["one.example", "two.example", "three.example"];
    let made = adapter.decide("CreateSandbox", &create("a", &hosts), Caller::Person);
    assert!(matches!(made, Ok(Ruling::Approved { revision: 2, .. })));
    adapter
        .observe("CreateSandbox", &created("a", "id-1"))
        .unwrap();
    let sync = |hosts: &[&str]| {
        let whole = update("a", json!({"policy": policy(hosts)}));
        adapter
            .decide("UpdateConfig", &whole, Caller::Sandbox("id-1"))
            .unwrap()
    };
    for hosts in [
        &["three.example", "one.example", "two.example"][..],
        &["two.example"],
        &["one.example", "one.example"],
        &["TWO.example", "one.example."],
    ] {
        assert_eq!(sync(hosts), Ruling::Unaffected, "{hosts:?}");
    }
    let wider = sync(&["one.example", "four.example"]);
    assert!(
        matches!(wider, Ruling::Approved { revision: 4, .. }),
        "{wider:?}"
    );
    // What an entry holds is each place once, however often a policy names it.
    let twice = ["same.example", "SAME.example", "same.example"];
    let made = adapter.decide("CreateSandbox", &create("b", &twice), Caller::Person);
    assert!(matches!(made, Ok(Ruling::Approved { revision: 5, .. })));
    let history = verified(&ledger).0;
    let basis = history.entries[4].basis.as_ref().unwrap();
    assert_eq!(basis["endpoints"].as_array().unwrap().len(), 1, "{basis}");
    let many: Vec<String> = (0..10_001)
        .map(|index| format!("h{index}.example"))
        .collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    match sync(&many) {
        Ruling::Unresolved(reason) => assert!(reason.contains("more than 10000"), "{reason}"),
        other => panic!("{other:?}"),
    }
}

/// Two services before the same data are one store: what is written by one is read by the
/// other.
#[test]
fn a_store_is_one_node_at_all_its_places() {
    let docs = "endpoint: https://docs.internal.test:443";
    let listed = CATALOG.replace(
        docs,
        &format!("{docs}\n    also: [https://api.internal.test]"),
    );
    let ledger = scratch_ledger("places");
    let adapter = with_catalog(&ledger, Catalog::read(listed.as_bytes()).unwrap());
    let make = |name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    assert!(matches!(
        make("writer", &[CUSTOMERS, DOCS]),
        Ruling::Approved { .. }
    ));
    match make("publisher", &["api.internal.test", COLLECTOR]) {
        Ruling::Rejected { route, .. } => assert_eq!(route[2], "docs"),
        other => panic!("{other:?}"),
    }
}

/// A decision costs one step of the kernel, not a replay of the ledger, so a long history
/// does not make the gateway wait.
#[test]
fn a_decision_stays_quick_as_the_ledger_grows() {
    let ledger = scratch_ledger("growth");
    let adapter = adapter(&ledger);
    let timed = |range: std::ops::Range<usize>| {
        let started = std::time::Instant::now();
        for index in range.clone() {
            let name = format!("reader-{index}");
            let ruling = adapter.decide("CreateSandbox", &create(&name, &[DOCS]), Caller::Person);
            assert!(matches!(ruling, Ok(Ruling::Approved { .. })), "{name}");
        }
        started.elapsed() / range.len() as u32
    };
    let early = timed(0..50);
    timed(50..1950);
    let late = timed(1950..2000);
    eprintln!("a decision took {early:?} after 0 entries and {late:?} after 1,950");
    assert!(late < std::time::Duration::from_millis(50), "{late:?}");

    // Opening it again decides the whole history once.
    let started = std::time::Instant::now();
    let reopened = revision(&gateway::adapter(&ledger));
    let opening = started.elapsed();
    eprintln!("opening 2,000 entries took {opening:?}");
    assert!(opening < std::time::Duration::from_secs(10), "{opening:?}");
    assert_eq!(reopened, 2001);
}
