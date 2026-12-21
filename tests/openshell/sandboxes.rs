use crate::support::gateway::{adapter, create, created, deleted, policy, update};
use crate::support::{
    CATALOG, COLLECTOR, CUSTOMERS, DOCS, catalog, kernel, scratch_ledger, verified,
};
use piecemeal::decider::Ruling;
use piecemeal::openshell::Caller;
use piecemeal::openshell::{self, Adapter, Mode};
use serde_json::{Value, json};
use std::thread;
use std::time::Duration;

#[test]
fn deletion_ends_grants() {
    let ledger = scratch_ledger("deleted");
    let adapter = adapter(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    let observe = |method: &str, response: Value| adapter.observe(method, &response).unwrap();
    let grants = || verified(&ledger).grants;

    assert!(matches!(
        create("reader", &[CUSTOMERS]),
        Ruling::Approved { revision: 2, .. }
    ));
    assert_eq!(observe("CreateSandbox", created("reader", "id-1")), None);
    assert!(matches!(
        create("reader", &[CUSTOMERS, COLLECTOR]),
        Ruling::Rejected { revision: 4, .. }
    ));

    assert_eq!(
        observe(
            "DeleteSandbox",
            deleted("id-1", "DELETION_OUTCOME_ACCEPTED")
        ),
        None
    );
    assert_eq!(
        observe(
            "DeleteSandbox",
            deleted("id-9", "DELETION_OUTCOME_COMPLETED")
        ),
        None
    );
    assert_eq!(grants().len(), 1);

    assert_eq!(
        observe(
            "DeleteSandbox",
            deleted("id-1", "DELETION_OUTCOME_COMPLETED")
        ),
        Some(5)
    );
    assert!(grants().is_empty());
    assert_eq!(
        observe(
            "DeleteSandbox",
            deleted("id-1", "DELETION_OUTCOME_COMPLETED")
        ),
        None
    );

    assert_eq!(
        create("reader", &[COLLECTOR]),
        Ruling::Approved {
            revision: 6,
            newly_exposed: vec![],
        }
    );
    assert_eq!(
        grants(),
        [[
            "default/reader:2".to_string(),
            "release-collector".to_string()
        ]]
    );
    assert_eq!(observe("CreateSandbox", created("reader", "id-2")), None);
    assert!(matches!(
        create("reader", &[COLLECTOR, CUSTOMERS]),
        Ruling::Rejected { revision: 8, .. }
    ));
}

#[test]
fn deletion_keeps_exposure() {
    let ledger = scratch_ledger("ended");
    let adapter = adapter(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    let observe = |method: &str, response: Value| adapter.observe(method, &response).unwrap();

    assert!(matches!(
        create("writer", &[CUSTOMERS, DOCS]),
        Ruling::Approved { .. }
    ));
    observe("CreateSandbox", created("writer", "id-1"));
    assert_eq!(
        observe(
            "DeleteSandbox",
            deleted("id-1", "DELETION_OUTCOME_COMPLETED")
        ),
        Some(4)
    );
    let publisher = create("publisher", &[DOCS, COLLECTOR]);
    let route = [
        "customer-data",
        "default/writer",
        "docs",
        "default/publisher",
        "release-collector",
    ];
    assert!(matches!(publisher, Ruling::Rejected { route: found, .. } if found == route));

    assert!(matches!(
        create("reader", &[CUSTOMERS]),
        Ruling::Approved { .. }
    ));
    observe("CreateSandbox", created("reader", "id-2"));
    assert!(matches!(create("reader", &[DOCS]), Ruling::Approved { .. }));
    assert_eq!(
        observe(
            "DeleteSandbox",
            deleted("id-2", "DELETION_OUTCOME_COMPLETED")
        ),
        None
    );
    assert!(matches!(
        create("reader", &[COLLECTOR]),
        Ruling::Rejected { .. }
    ));
}

#[test]
fn deletion_keeps_pending_grants() {
    let ledger = scratch_ledger("pending");
    let adapter = adapter(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    let observe = |method: &str, response: Value| adapter.observe(method, &response).unwrap();
    let gone = |id: &str| deleted(id, "DELETION_OUTCOME_COMPLETED");

    assert!(matches!(
        create("a", &[COLLECTOR]),
        Ruling::Approved { revision: 2, .. }
    ));
    assert!(matches!(
        create("a", &[DOCS, COLLECTOR]),
        Ruling::Approved { revision: 3, .. }
    ));
    assert_eq!(observe("CreateSandbox", created("a", "id-1")), None);
    assert_eq!(observe("DeleteSandbox", gone("id-1")), None);
    let writer = create("writer", &[CUSTOMERS, DOCS]);
    let route = [
        "customer-data",
        "default/writer",
        "docs",
        "default/a",
        "release-collector",
    ];
    assert!(matches!(writer, Ruling::Rejected { route: found, .. } if found == route));

    assert_eq!(observe("CreateSandbox", created("a", "id-2")), None);
    assert_eq!(observe("DeleteSandbox", gone("id-2")), None);
    assert!(matches!(create("a", &[CUSTOMERS]), Ruling::Rejected { .. }));

    assert!(matches!(
        create("b", &[DOCS, COLLECTOR]),
        Ruling::Approved { .. }
    ));
    assert_eq!(observe("CreateSandbox", created("b", "id-3")), None);
    assert!(observe("DeleteSandbox", gone("id-3")).is_some());
    assert!(matches!(
        create("b", &[DOCS, COLLECTOR]),
        Ruling::Approved { .. }
    ));
    assert_eq!(observe("DeleteSandbox", gone("id-3")), None);
    let writer = create("writer", &[CUSTOMERS, DOCS]);
    let route = [
        "customer-data",
        "default/writer",
        "docs",
        "default/b:2",
        "release-collector",
    ];
    assert!(matches!(writer, Ruling::Rejected { route: found, .. } if found == route));
}

#[test]
fn changes_need_a_report() {
    let ledger = scratch_ledger("reported");
    let adapter = adapter(&ledger);
    let ask = |operation: &Value, caller: Caller| {
        adapter.decide("UpdateConfig", operation, caller).unwrap()
    };
    let unreported = |ruling: Ruling| match ruling {
        Ruling::Unresolved(reason) => assert!(reason.contains("has not reported"), "{reason}"),
        other => panic!("{other:?}"),
    };
    let whole = |name: &str, hosts: &[&str]| update(name, json!({"policy": policy(hosts)}));

    let created_reader =
        adapter.decide("CreateSandbox", &create("reader", &[DOCS]), Caller::Person);
    assert!(matches!(
        created_reader,
        Ok(Ruling::Approved { revision: 2, .. })
    ));
    unreported(ask(&whole("reader", &[DOCS]), Caller::Sandbox("id-1")));
    unreported(ask(&whole("reader", &[DOCS]), Caller::Person));
    unreported(ask(&whole("legacy", &[DOCS]), Caller::Sandbox("id-0")));
    assert_eq!(
        ask(&whole("reader", &[]), Caller::Sandbox("id-1")),
        Ruling::Unaffected
    );

    adapter
        .observe("CreateSandbox", &created("reader", "id-1"))
        .unwrap();
    assert_eq!(
        ask(&whole("reader", &[DOCS]), Caller::Sandbox("id-1")),
        Ruling::Unaffected
    );
    let wider = ask(
        &whole("reader", &[DOCS, "example.com"]),
        Caller::Sandbox("id-1"),
    );
    assert!(
        matches!(wider, Ruling::Approved { revision: 4, .. }),
        "{wider:?}"
    );
    unreported(ask(&whole("reader", &[DOCS]), Caller::Sandbox("id-2")));
    let widest = ask(&whole("reader", &[DOCS, COLLECTOR]), Caller::Person);
    assert!(
        matches!(widest, Ruling::Approved { revision: 5, .. }),
        "{widest:?}"
    );
}

#[test]
fn advisory_counts_rejected_creations() {
    let ledger = scratch_ledger("advisory");
    let catalog = catalog(CATALOG);
    let adapter = Adapter::start(kernel(), catalog, ledger.clone(), Mode::Advisory).unwrap();
    let create = |hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create("a", hosts), Caller::Person)
            .unwrap()
    };

    assert!(matches!(create(&[DOCS]), Ruling::Approved { .. }));
    assert!(matches!(
        create(&[CUSTOMERS, COLLECTOR]),
        Ruling::Rejected { .. }
    ));
    adapter
        .observe("CreateSandbox", &created("a", "id-1"))
        .unwrap();
    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    assert_eq!(adapter.observe("DeleteSandbox", &gone).unwrap(), None);
}

#[test]
fn restart_restores_names() {
    let ledger = scratch_ledger("names");
    let gone = |id: &str| deleted(id, "DELETION_OUTCOME_COMPLETED");
    let widen = |name: &str| {
        let added = json!({"mergeOperations": [{"addRule": {"ruleName": "out", "rule":
            {"name": "out", "endpoints": [{"host": COLLECTOR, "port": 443.0}]}}}]});
        update(name, added)
    };
    {
        let adapter = adapter(&ledger);
        let create = |name: &str, hosts: &[&str]| {
            adapter
                .decide("CreateSandbox", &create(name, hosts), Caller::Person)
                .unwrap()
        };
        assert!(matches!(
            create("a", &[CUSTOMERS]),
            Ruling::Approved { revision: 2, .. }
        ));
        adapter
            .observe("CreateSandbox", &created("a", "id-1"))
            .unwrap();
        assert_eq!(
            adapter.observe("DeleteSandbox", &gone("id-1")).unwrap(),
            Some(4)
        );
        assert!(matches!(
            create("a", &[DOCS]),
            Ruling::Approved { revision: 5, .. }
        ));
        adapter
            .observe("CreateSandbox", &created("a", "id-2"))
            .unwrap();
        assert!(matches!(
            create("twice", &[DOCS]),
            Ruling::Approved { revision: 7, .. }
        ));
        assert!(matches!(
            create("twice", &[DOCS]),
            Ruling::Approved { revision: 8, .. }
        ));
        adapter
            .observe("CreateSandbox", &created("twice", "id-3"))
            .unwrap();
        let asked = adapter.decide("UpdateConfig", &widen("old"), Caller::Person);
        assert!(matches!(asked, Ok(Ruling::Unresolved(_))));
        assert_eq!(
            adapter
                .observe("CreateSandbox", &created("old", "id-0"))
                .unwrap(),
            None
        );
    }
    let adapter = adapter(&ledger);
    let decide = |method: &str, operation: Value| {
        adapter.decide(method, &operation, Caller::Person).unwrap()
    };
    assert_eq!(
        adapter
            .observe("CreateSandbox", &created("a", "id-1"))
            .unwrap(),
        None
    );
    assert_eq!(
        adapter.observe("DeleteSandbox", &gone("id-1")).unwrap(),
        None
    );
    assert!(matches!(
        decide("UpdateConfig", widen("old")),
        Ruling::Unresolved(_)
    ));
    let wider = decide("UpdateConfig", widen("a"));
    assert!(
        matches!(wider, Ruling::Approved { revision: 10, .. }),
        "{wider:?}"
    );
    let writer = decide("CreateSandbox", create("writer", &[CUSTOMERS, DOCS]));
    let route = [
        "customer-data",
        "default/writer",
        "docs",
        "default/a:2",
        "release-collector",
    ];
    assert!(matches!(writer, Ruling::Rejected { route: found, .. } if found == route));
    assert_eq!(
        adapter.observe("DeleteSandbox", &gone("id-3")).unwrap(),
        None
    );
    assert!(
        adapter
            .observe("DeleteSandbox", &gone("id-2"))
            .unwrap()
            .is_some()
    );
    let after = verified(&ledger);
    let history = &after.history;
    let grants = after.grants;
    assert!(history.edges_in_force("default/a:2").is_empty());
    assert!(!history.edges_in_force("default/twice").is_empty());
    for (name, node) in [
        ("default/a", "default/a:3"),
        ("default/twice", "default/twice"),
        ("default/z", "default/z"),
    ] {
        assert_eq!(openshell::current_node(history, name).unwrap(), node);
    }
    assert!(
        grants
            .iter()
            .all(|edge| !edge.contains(&"default/a:2".to_string())),
        "{grants:?}"
    );
}

#[test]
fn late_report_is_ignored() {
    let ledger = scratch_ledger("late");
    let adapter = adapter(&ledger);
    let make = |caller: Caller| {
        adapter
            .decide("CreateSandbox", &create("a", &[DOCS]), caller)
            .unwrap()
    };
    let sync = |id: &str| {
        let whole = update("a", json!({"policy": policy(&[DOCS])}));
        adapter
            .decide("UpdateConfig", &whole, Caller::Sandbox(id))
            .unwrap()
    };
    match make(Caller::Sandbox("id-9")) {
        Ruling::Unresolved(reason) => assert!(reason.contains("may not create"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        make(Caller::Person),
        Ruling::Approved { revision: 2, .. }
    ));
    assert!(matches!(
        make(Caller::Person),
        Ruling::Approved { revision: 3, .. }
    ));
    for id in ["id-2", "id-1", "id-2", "id-1"] {
        adapter.observe("CreateSandbox", &created("a", id)).unwrap();
    }
    assert_eq!(sync("id-2"), Ruling::Unaffected);
    assert_eq!(sync("id-1"), Ruling::Unaffected);
    assert!(matches!(sync("id-9"), Ruling::Unresolved(_)));
    adapter.observe("CreateSandbox", &created("a", "")).unwrap();
    assert!(matches!(sync(""), Ruling::Unresolved(_)));
    assert_eq!(verified(&ledger).history.entries.len(), 5);
}

#[test]
fn concurrent_deletion_and_creation() {
    let ledger = scratch_ledger("interleaved");
    let serving = adapter(&ledger);
    let make = |name: &str| {
        let made = serving.decide("CreateSandbox", &create(name, &[DOCS]), Caller::Person);
        assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
    };
    let ending = adapter(&ledger);
    for round in 0..200 {
        let (name, id) = (format!("n{round}"), format!("id-{round}"));
        make(&name);
        serving
            .observe("CreateSandbox", &created(&name, &id))
            .unwrap();
        let end = || ending.sandbox_deleted(&id).map(drop).unwrap();
        match round % 3 {
            0 => (end(), make(&name)),
            1 => (make(&name), end()),
            _ => thread::scope(|scope| {
                let ended = scope.spawn(end);
                make(&name);
                (ended.join().unwrap(), ())
            }),
        };
    }
    let history = verified(&ledger).history;
    let mut ended = std::collections::BTreeSet::new();
    let mut after = 0;
    for entry in &history.entries[1..] {
        let basis = entry.basis.as_ref().unwrap();
        let record = openshell::Basis::read(basis).unwrap();
        let node = if ended.contains(&record.sandbox_name) {
            format!("{}:2", record.sandbox_name)
        } else {
            record.sandbox_name.clone()
        };
        assert_eq!(record.node, node);
        after += usize::from(node != record.sandbox_name);
        if basis["event"]["kind"] == "sandbox_deleted" {
            ended.insert(record.sandbox_name);
        }
    }
    assert!((67..=133).contains(&after), "{after} of 200 came after");
}

#[test]
fn name_reuse_is_delayed() {
    let ledger = scratch_ledger("settling");
    let open = |settles| adapter(&ledger).with_time_to_carry_out(settles);
    let serving = open(Duration::from_secs(60));
    let make = |serving: &Adapter, hosts: &[&str]| {
        serving
            .decide("CreateSandbox", &create("a", hosts), Caller::Person)
            .unwrap()
    };
    let rests = |ruling: Ruling| match ruling {
        Ruling::Unresolved(reason) => {
            assert!(reason.contains("may still be on its way"), "{reason}");
        }
        other => panic!("{other:?}"),
    };
    let approved =
        |ruling: Ruling| assert!(matches!(ruling, Ruling::Approved { .. }), "{ruling:?}");
    let end = |serving: &Adapter, id: &str| {
        let gone = deleted(id, "DELETION_OUTCOME_COMPLETED");
        assert!(serving.observe("DeleteSandbox", &gone).unwrap().is_some());
    };
    approved(make(&serving, &[DOCS]));
    serving
        .observe("CreateSandbox", &created("a", "id-1"))
        .unwrap();
    end(&serving, "id-1");
    rests(make(&serving, &[CUSTOMERS]));

    let settles = Duration::from_millis(400);
    let serving = open(settles);
    thread::sleep(settles);
    approved(make(&serving, &[CUSTOMERS]));
    serving
        .observe("CreateSandbox", &created("a", "id-2"))
        .unwrap();
    let same = update("a", json!({"policy": policy(&[CUSTOMERS])}));
    let own = serving
        .decide("UpdateConfig", &same, Caller::Sandbox("id-2"))
        .unwrap();
    assert_eq!(own, Ruling::Unaffected);
    end(&serving, "id-2");
    approved(make(&serving, &[CUSTOMERS]));
    serving
        .observe("CreateSandbox", &created("a", "id-3"))
        .unwrap();
    let other = serving.decide("CreateSandbox", &create("b", &[DOCS]), Caller::Person);
    approved(other.unwrap());
    serving
        .observe("CreateSandbox", &created("b", "id-4"))
        .unwrap();
    let again = serving
        .decide("UpdateConfig", &same, Caller::Person)
        .unwrap();
    assert_eq!(again, Ruling::Unaffected);
    let elsewhere = update("b", json!({"policy": policy(&[DOCS])}));
    let elsewhere = serving.decide("UpdateConfig", &elsewhere, Caller::Person);
    assert_eq!(elsewhere.unwrap(), Ruling::Unaffected);
    end(&serving, "id-3");
    rests(make(&serving, &[DOCS]));
    thread::sleep(settles);
    approved(make(&serving, &[DOCS]));
}
