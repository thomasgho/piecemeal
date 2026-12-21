//! Which sandbox a name stands for, as sandboxes are created and deleted under it.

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

/// A sandbox that the gateway reports deleted loses its grants, and the next sandbox under
/// its name does not inherit what it could have learned.
#[test]
fn a_deleted_sandbox_loses_its_grants_and_frees_its_name() {
    let ledger = scratch_ledger("deleted");
    let adapter = adapter(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    let observe = |method: &str, response: Value| adapter.observe(method, &response).unwrap();
    let grants = || verified(&ledger).1.grants;

    assert!(matches!(
        create("reader", &[CUSTOMERS]),
        Ruling::Approved { revision: 2, .. }
    ));
    assert_eq!(observe("CreateSandbox", created("reader", "id-1")), None);
    // While it lives, the name is the sandbox that could have read the secret.
    assert!(matches!(
        create("reader", &[CUSTOMERS, COLLECTOR]),
        Ruling::Rejected { revision: 4, .. }
    ));

    // A deletion that is only accepted may leave the sandbox running. So may one whose id
    // was never reported.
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

    // The name now stands for a sandbox that has read nothing.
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

/// What the old sandbox wrote stays exposed, and a sandbox that is created under the name
/// before the gateway reports the old one gone keeps the old node.
#[test]
fn a_deletion_ends_grants_and_nothing_else() {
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
    // The store it wrote to could still hold the secret.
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
    // The gateway is asked about the next sandbox under the name before it reports the
    // first one gone. The grants of both went to one node, so none are ended.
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

/// The gateway is asked about two sandboxes under one name before it reports either. It
/// may commit the second after the first is deleted, so the first one's deletion ends no
/// grants: the second sandbox lives on them.
#[test]
fn a_deletion_ends_no_grants_a_sandbox_still_to_come_was_given() {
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
    // The first is created and deleted. The second is then created.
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

    // Which of the two the name stands for is not known again, so it keeps its node.
    assert_eq!(observe("CreateSandbox", created("a", "id-2")), None);
    assert_eq!(observe("DeleteSandbox", gone("id-2")), None);
    assert!(matches!(create("a", &[CUSTOMERS]), Ruling::Rejected { .. }));

    // A report of an older sandbox that arrives late does not end a newer one's grants.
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

/// A change is decided for the sandbox the gateway reported creating under the name, asked
/// for by that sandbox or by someone who is not a sandbox. A sandbox sends its policy as
/// it starts, and sends it again if that comes before the report.
#[test]
fn a_sandbox_is_changed_once_the_gateway_reports_it() {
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
    // Before the report nobody is known to speak for the name, even for what is in force.
    unreported(ask(&whole("reader", &[DOCS]), Caller::Sandbox("id-1")));
    unreported(ask(&whole("reader", &[DOCS]), Caller::Person));
    unreported(ask(&whole("legacy", &[DOCS]), Caller::Sandbox("id-0")));
    // What grants nothing changes nothing.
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
    // Another sandbox is not the one the name stands for.
    unreported(ask(&whole("reader", &[DOCS]), Caller::Sandbox("id-2")));
    let widest = ask(&whole("reader", &[DOCS, COLLECTOR]), Caller::Person);
    assert!(
        matches!(widest, Ruling::Approved { revision: 5, .. }),
        "{widest:?}"
    );
}

/// While nothing is enforced the gateway goes on with what was refused, so a refused
/// creation is one more sandbox the name may stand for.
#[test]
fn an_advisory_adapter_counts_the_creations_it_would_have_denied() {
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

/// Which node a name stands for, which sandbox was reported under it and how many
/// creations it awaits are all in the ledger. An interceptor that starts again knows them
/// from the ledger alone.
#[test]
fn an_interceptor_that_starts_again_knows_the_names_from_the_ledger() {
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
        // The first sandbox under the name reads the secret and is deleted.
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
        // The second reads the store, and a third name awaits two sandboxes.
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
        // The gateway never asked to create this one. It is asked about, and reported.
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
    // A report that comes again, of a sandbox that is gone, tells nothing, and one under
    // a name nothing was created under changes nothing.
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
    // The living sandbox under the name is the second, on a node of its own: it can be
    // given the collector, which the first could not have been.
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
    // A name that awaits two sandboxes keeps its node when one of them is gone.
    assert_eq!(
        adapter.observe("DeleteSandbox", &gone("id-3")).unwrap(),
        None
    );
    // The second sandbox's deletion still ends its grants.
    assert!(
        adapter
            .observe("DeleteSandbox", &gone("id-2"))
            .unwrap()
            .is_some()
    );
    let (history, outcome) = verified(&ledger);
    let grants = outcome.grants;
    assert!(history.edges_in_force("default/a:2").is_empty());
    assert!(!history.edges_in_force("default/twice").is_empty());
    // A command that reads the ledger takes the name for the same node.
    for (name, node) in [
        ("default/a", "default/a:3"),
        ("default/twice", "default/twice"),
        ("default/z", "default/z"),
    ] {
        assert_eq!(openshell::current_node(&history, name).unwrap(), node);
    }
    assert!(
        grants
            .iter()
            .all(|edge| !edge.contains(&"default/a:2".to_string())),
        "{grants:?}"
    );
}

/// Reports of two sandboxes under one name may come in either order. Neither locks the
/// other out, and a sandbox may not create one itself.
#[test]
fn a_late_report_does_not_take_a_name_from_a_living_sandbox() {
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
    // A report without an id names no sandbox.
    adapter.observe("CreateSandbox", &created("a", "")).unwrap();
    assert!(matches!(sync(""), Ruling::Unresolved(_)));
    // Each was recorded once, however often it was reported.
    assert_eq!(verified(&ledger).0.entries.len(), 5);
}

/// Another process ends grants while an interceptor decides. What is decided for a name is
/// for the sandbox it stands for in the ledger the decision is recorded in.
#[test]
fn a_decision_is_for_the_sandbox_a_name_stands_for_when_it_is_recorded() {
    let ledger = scratch_ledger("interleaved");
    let serving = adapter(&ledger);
    let make = |name: &str| {
        let made = serving.decide("CreateSandbox", &create(name, &[DOCS]), Caller::Person);
        assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
    };
    // The end comes first in a third of the rounds, the creation in another, and in the rest
    // they race.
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
    // Each grant is of the node the name stood for by the entries before it.
    let (history, _) = verified(&ledger);
    let mut ended = std::collections::BTreeSet::new();
    let mut after = 0;
    for entry in &history.entries[1..] {
        let basis = entry.basis.as_ref().unwrap();
        let record = openshell::Basis::read(basis).unwrap();
        let node = match ended.contains(&record.sandbox_name) {
            true => format!("{}:2", record.sandbox_name),
            false => record.sandbox_name.clone(),
        };
        assert_eq!(record.node, node);
        after += usize::from(node != record.sandbox_name);
        if basis["event"] == "sandbox_deleted" {
            ended.insert(record.sandbox_name);
        }
    }
    assert!((67..=133).contains(&after), "{after} of 200 came after");
}

/// The gateway looks a sandbox up by its name once a change was let through, and by then the
/// name may be of the next sandbox. So a name that was given back rests for a while.
#[test]
fn a_change_on_its_way_does_not_reach_the_next_sandbox_of_the_name() {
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
            assert!(reason.contains("may still be on its way"), "{reason}")
        }
        other => panic!("{other:?}"),
    };
    let approved =
        |ruling: Ruling| assert!(matches!(ruling, Ruling::Approved { .. }), "{ruling:?}");
    let end = |serving: &Adapter, id: &str| {
        let gone = deleted(id, "DELETION_OUTCOME_COMPLETED");
        assert!(serving.observe("DeleteSandbox", &gone).unwrap().is_some());
    };
    // A name nobody had before is free at once.
    approved(make(&serving, &[DOCS]));
    serving
        .observe("CreateSandbox", &created("a", "id-1"))
        .unwrap();
    end(&serving, "id-1");
    // One that starts again does not know what the last one let through.
    rests(make(&serving, &[CUSTOMERS]));

    let settles = Duration::from_millis(400);
    let serving = open(settles);
    thread::sleep(settles);
    approved(make(&serving, &[CUSTOMERS]));
    serving
        .observe("CreateSandbox", &created("a", "id-2"))
        .unwrap();
    // The gateway holds a sandbox that asks to its own id, so its changes do not count.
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
    // A person's change may be on its way though it tells nothing new.
    let again = serving
        .decide("UpdateConfig", &same, Caller::Person)
        .unwrap();
    assert_eq!(again, Ruling::Unaffected);
    end(&serving, "id-3");
    rests(make(&serving, &[DOCS]));
    thread::sleep(settles);
    approved(make(&serving, &[DOCS]));
}
