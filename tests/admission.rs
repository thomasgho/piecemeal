use piecemeal::admission::{Gate, Grant, Ruling, Turn};
use piecemeal::catalog::Catalog;
use piecemeal::ledger::{self, Ledger};
use piecemeal::openshell::{self, Adapter, Mode};
use piecemeal::{Kernel, Presence};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const CATALOG: &str = include_str!("../examples/release/piecemeal.yaml");

fn kernel() -> Kernel {
    Kernel::at(fs::canonicalize("dist/libexec/piecemeal/kernel").unwrap())
}

/// A directory that goes with the test's thread, whether or not the test passes.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

thread_local! {
    static USED: RefCell<Vec<Scratch>> = const { RefCell::new(Vec::new()) };
}

fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("piecemeal-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    USED.with_borrow_mut(|used| used.push(Scratch(path.clone())));
    path.join("fleet.sqlite")
}

fn gate(ledger: &Path) -> Adapter {
    let catalog = Catalog::read(CATALOG.as_bytes()).unwrap();
    with_catalog(ledger, catalog)
}

fn with_catalog(ledger: &Path, catalog: Catalog) -> Adapter {
    let path = ledger.to_path_buf();
    let adapter = match ledger.exists() {
        true => Adapter::open(kernel(), catalog, path),
        false => Adapter::start(kernel(), catalog, path, Mode::Enforcing),
    };
    adapter.unwrap().settling_in(Duration::ZERO)
}

fn policy(hosts: &[&str]) -> Value {
    let endpoints: Vec<_> = hosts
        .iter()
        .map(|host| json!({"host": host, "port": 443.0}))
        .collect();
    json!({"version": 1.0, "networkPolicies": {"r": {"name": "r", "endpoints": endpoints}}})
}

fn create(name: &str, hosts: &[&str]) -> Value {
    json!({
        "name": name,
        "workspaceScope": {"workspace": "default"},
        "spec": {"policy": policy(hosts)},
    })
}

fn update(name: &str, fields: Value) -> Value {
    let mut operation = json!({"sandbox": name, "workspaceScope": {"workspace": "default"}});
    let fields = fields.as_object().unwrap().clone();
    operation.as_object_mut().unwrap().extend(fields);
    operation
}

fn names(nodes: &[&str]) -> Vec<String> {
    nodes.iter().map(|node| node.to_string()).collect()
}

const CUSTOMERS: &str = "customers.internal.test";
const DOCS: &str = "docs.internal.test";
const COLLECTOR: &str = "collector.public.test";

#[test]
fn a_gateway_s_operations_are_decided_against_those_before_them() {
    let ledger = scratch("gate");
    let gate = gate(&ledger);
    let decide = |method: &str, operation: Value| gate.decide(method, &operation, None).unwrap();

    // What cannot be classified records nothing and adds no entry to the one that starts the ledger. A creation is
    // recorded whatever it grants: the name then stands for a sandbox.
    let unlisted = decide("CreateSandbox", create("probe", &["10.0.5.20"]));
    assert!(matches!(unlisted, Ruling::Unresolved(_)));
    assert_eq!(revision(&gate), 1);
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
            newly_exposed: names(&["default/writer", "docs"]),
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
            route: names(&route),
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
            newly_exposed: names(&["default/publisher"]),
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
            gate.observe("CreateSandbox", &created(name, id)).unwrap(),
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
            route: names(&route),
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
            route: names(&route),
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
        match gate.decide(method, &operation, None).unwrap() {
            Ruling::Unresolved(found) => assert!(found.contains(reason), "{found}"),
            other => panic!("{reason}: {other:?}"),
        }
    }

    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let (history, outcome) = ledger::verified(&kernel(), &recorded).unwrap();
    assert_eq!(history.entries.len(), 10);
    assert!(outcome.exposed.contains(&"default/publisher".to_string()));

    // Another catalog would give the recorded names another meaning.
    let other = CATALOG.replace("  docs:", "  wiki:");
    let other = Catalog::read(other.as_bytes()).unwrap();
    let stale = Adapter::open(kernel(), other, ledger.clone());
    let stale = stale.err().unwrap().to_string();
    assert!(stale.contains("started with another catalog"), "{stale}");
}

#[test]
fn operations_that_arrive_together_are_decided_one_after_another() {
    let ledger = scratch("together");
    let gate = Arc::new(gate(&ledger));
    // Each reader alone is fine. Whichever comes after the writer completes a route.
    let operations = [
        create("writer", &[CUSTOMERS, DOCS]),
        create("a", &[DOCS, COLLECTOR]),
        create("b", &[DOCS, COLLECTOR]),
        create("c", &[DOCS, COLLECTOR]),
    ];
    let deciding: Vec<_> = operations
        .into_iter()
        .map(|operation| {
            let gate = Arc::clone(&gate);
            thread::spawn(move || gate.decide("CreateSandbox", &operation, None).unwrap())
        })
        .collect();
    let rulings: Vec<_> = deciding
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();

    let mut revisions: Vec<_> = rulings
        .iter()
        .map(|ruling| match ruling {
            Ruling::Approved { revision, .. } | Ruling::Rejected { revision, .. } => *revision,
            other => panic!("{other:?}"),
        })
        .collect();
    revisions.sort();
    assert_eq!(revisions, [2, 3, 4, 5]);
    // A reader approved first leaves the writer to complete the route, and the other way
    // round. Never both.
    let approved = |ruling: &Ruling| match ruling {
        Ruling::Approved { revision, .. } => Some(*revision),
        _ => None,
    };
    let readers: Vec<_> = rulings[1..].iter().filter_map(approved).collect();
    match approved(&rulings[0]) {
        Some(_) => assert!(readers.is_empty()),
        None => assert!(!readers.is_empty()),
    }
    let recorded = Ledger {
        path: ledger,
        head: None,
    };
    assert_eq!(
        ledger::verified(&kernel(), &recorded)
            .unwrap()
            .0
            .entries
            .len(),
        5
    );
}

/// A decision costs one step of the kernel, not a replay of the ledger, so a long history
/// does not make the gateway wait.
#[test]
fn a_decision_stays_quick_as_the_ledger_grows() {
    let ledger = scratch("growth");
    let gate = gate(&ledger);
    let timed = |range: std::ops::Range<usize>| {
        let started = std::time::Instant::now();
        for index in range.clone() {
            let name = format!("reader-{index}");
            let ruling = gate.decide("CreateSandbox", &create(&name, &[DOCS]), None);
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
    let reopened = revision(&self::gate(&ledger));
    let opening = started.elapsed();
    eprintln!("opening 2,000 entries took {opening:?}");
    assert!(opening < std::time::Duration::from_secs(10), "{opening:?}");
    assert_eq!(reopened, 2001);
}

/// A ledger that goes missing or is put back as it once was has forgotten grants. The gate
/// stops deciding and never starts a second ledger.
#[test]
fn a_ledger_that_is_removed_or_replaced_is_not_recorded_to() {
    let ledger = scratch("removed");
    let gate = gate(&ledger);
    let decide =
        |name: &str, hosts: &[&str]| gate.decide("CreateSandbox", &create(name, hosts), None);
    assert!(matches!(
        decide("writer", &[CUSTOMERS, DOCS]),
        Ok(Ruling::Approved { .. })
    ));
    let earlier = ledger.with_extension("earlier");
    fs::copy(&ledger, &earlier).unwrap();
    let rejected = decide("publisher", &[DOCS, COLLECTOR]);
    assert!(matches!(rejected, Ok(Ruling::Rejected { .. })));
    assert!(matches!(
        decide("reader", &[DOCS]),
        Ok(Ruling::Approved { revision: 4, .. })
    ));

    fs::remove_file(&ledger).unwrap();
    let gone = decide("publisher", &[DOCS, COLLECTOR]).unwrap_err();
    assert!(
        gone.to_string()
            .contains("no longer holds what was recorded"),
        "{gone}"
    );
    assert_eq!(gone.kind(), piecemeal::Kind::Ledger);
    assert!(!ledger.exists());

    fs::copy(&earlier, &ledger).unwrap();
    let restored = decide("publisher", &[DOCS, COLLECTOR]).unwrap_err();
    assert!(
        restored
            .to_string()
            .contains("no longer holds what was recorded"),
        "{restored}"
    );
}

/// Two gates on one ledger, as when one interceptor takes over from another, each see what
/// the other recorded.
#[test]
fn two_gates_on_one_ledger_follow_each_other() {
    let ledger = scratch("shared");
    let first = gate(&ledger);
    let second = gate(&ledger);
    let create = |gate: &Adapter, name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    assert!(matches!(
        create(&first, "writer", &[CUSTOMERS, DOCS]),
        Ruling::Approved { revision: 2, .. }
    ));
    assert!(matches!(
        create(&second, "reader", &[DOCS]),
        Ruling::Approved { revision: 3, .. }
    ));
    assert!(matches!(
        create(&first, "publisher", &[DOCS, COLLECTOR]),
        Ruling::Rejected { revision: 4, .. }
    ));
    assert!(matches!(
        create(&second, "sender", &[COLLECTOR]),
        Ruling::Approved { revision: 5, .. }
    ));
    // The same creation through the other gate is one more sandbox the name may stand for.
    let again = create(&first, "sender", &[COLLECTOR]);
    assert!(
        matches!(again, Ruling::Approved { revision: 6, .. }),
        "{again:?}"
    );

    // Of two that start it at once one does, and the other can then go on with it.
    for round in 0..40 {
        let ledger = scratch(&format!("shared-{round}"));
        let start = || {
            let catalog = Catalog::read(CATALOG.as_bytes()).unwrap();
            Adapter::start(kernel(), catalog, ledger.clone(), Mode::Enforcing).is_ok()
        };
        let started = thread::scope(|scope| {
            let other = scope.spawn(start);
            [start(), other.join().unwrap()]
        });
        assert_ne!(started[0], started[1], "round {round}");
        let gates = [gate(&ledger), gate(&ledger)];
        let rulings: Vec<_> = thread::scope(|scope| {
            let deciding: Vec<_> = gates
                .iter()
                .enumerate()
                .map(|(index, gate)| {
                    let name = format!("reader-{index}");
                    scope.spawn(move || create(gate, &name, &[DOCS]))
                })
                .collect();
            deciding
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect()
        });
        let mut revisions: Vec<_> = rulings
            .iter()
            .map(|ruling| match ruling {
                Ruling::Approved { revision, .. } => *revision,
                other => panic!("round {round}: {other:?}"),
            })
            .collect();
        revisions.sort();
        assert_eq!(revisions, [2, 3], "round {round}");
    }
}

fn created(name: &str, id: &str) -> Value {
    json!({"sandbox": {"metadata": {"id": id, "name": name, "workspace": "default"}}})
}

fn deleted(id: &str, outcome: &str) -> Value {
    json!({"sandboxId": id, "outcome": outcome})
}

/// A sandbox that the gateway reports deleted loses its grants, and the next sandbox under
/// its name does not inherit what it could have learned.
#[test]
fn a_deleted_sandbox_loses_its_grants_and_frees_its_name() {
    let ledger = scratch("deleted");
    let gate = gate(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    let observe = |method: &str, response: Value| gate.observe(method, &response).unwrap();
    let grants = || {
        let recorded = Ledger {
            path: ledger.clone(),
            head: None,
        };
        ledger::verified(&kernel(), &recorded).unwrap().1.grants
    };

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
    let ledger = scratch("ended");
    let gate = gate(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    let observe = |method: &str, response: Value| gate.observe(method, &response).unwrap();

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
    let ledger = scratch("pending");
    let gate = gate(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    let observe = |method: &str, response: Value| gate.observe(method, &response).unwrap();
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
    let ledger = scratch("reported");
    let gate = gate(&ledger);
    let ask = |operation: &Value, asking: Option<&str>| {
        gate.decide("UpdateConfig", operation, asking).unwrap()
    };
    let unreported = |ruling: Ruling| match ruling {
        Ruling::Unresolved(reason) => assert!(reason.contains("has not reported"), "{reason}"),
        other => panic!("{other:?}"),
    };
    let whole = |name: &str, hosts: &[&str]| update(name, json!({"policy": policy(hosts)}));

    let created_reader = gate.decide("CreateSandbox", &create("reader", &[DOCS]), None);
    assert!(matches!(
        created_reader,
        Ok(Ruling::Approved { revision: 2, .. })
    ));
    // Before the report nobody is known to speak for the name, even for what is in force.
    unreported(ask(&whole("reader", &[DOCS]), Some("id-1")));
    unreported(ask(&whole("reader", &[DOCS]), None));
    unreported(ask(&whole("legacy", &[DOCS]), Some("id-0")));
    // What grants nothing changes nothing.
    assert_eq!(ask(&whole("reader", &[]), Some("id-1")), Ruling::Unaffected);

    gate.observe("CreateSandbox", &created("reader", "id-1"))
        .unwrap();
    assert_eq!(
        ask(&whole("reader", &[DOCS]), Some("id-1")),
        Ruling::Unaffected
    );
    let wider = ask(&whole("reader", &[DOCS, "example.com"]), Some("id-1"));
    assert!(
        matches!(wider, Ruling::Approved { revision: 4, .. }),
        "{wider:?}"
    );
    // Another sandbox is not the one the name stands for.
    unreported(ask(&whole("reader", &[DOCS]), Some("id-2")));
    let widest = ask(&whole("reader", &[DOCS, COLLECTOR]), None);
    assert!(
        matches!(widest, Ruling::Approved { revision: 5, .. }),
        "{widest:?}"
    );
}

/// While nothing is enforced the gateway goes on with what was refused, so a refused
/// creation is one more sandbox the name may stand for.
#[test]
fn an_advisory_adapter_counts_the_creations_it_would_have_denied() {
    let ledger = scratch("advisory");
    let catalog = Catalog::read(CATALOG.as_bytes()).unwrap();
    let gate = Adapter::start(kernel(), catalog, ledger.clone(), Mode::Advisory).unwrap();
    let create = |hosts: &[&str]| {
        gate.decide("CreateSandbox", &create("a", hosts), None)
            .unwrap()
    };

    assert!(matches!(create(&[DOCS]), Ruling::Approved { .. }));
    assert!(matches!(
        create(&[CUSTOMERS, COLLECTOR]),
        Ruling::Rejected { .. }
    ));
    gate.observe("CreateSandbox", &created("a", "id-1"))
        .unwrap();
    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    assert_eq!(gate.observe("DeleteSandbox", &gone).unwrap(), None);
}

/// Which node a name stands for, which sandbox was reported under it and how many
/// creations it awaits are all in the ledger. An interceptor that starts again knows them
/// from the ledger alone.
#[test]
fn an_interceptor_that_starts_again_knows_the_names_from_the_ledger() {
    let ledger = scratch("names");
    let gone = |id: &str| deleted(id, "DELETION_OUTCOME_COMPLETED");
    let widen = |name: &str| {
        let added = json!({"mergeOperations": [{"addRule": {"ruleName": "out", "rule":
            {"name": "out", "endpoints": [{"host": COLLECTOR, "port": 443.0}]}}}]});
        update(name, added)
    };
    {
        let gate = gate(&ledger);
        let create = |name: &str, hosts: &[&str]| {
            gate.decide("CreateSandbox", &create(name, hosts), None)
                .unwrap()
        };
        // The first sandbox under the name reads the secret and is deleted.
        assert!(matches!(
            create("a", &[CUSTOMERS]),
            Ruling::Approved { revision: 2, .. }
        ));
        gate.observe("CreateSandbox", &created("a", "id-1"))
            .unwrap();
        assert_eq!(
            gate.observe("DeleteSandbox", &gone("id-1")).unwrap(),
            Some(4)
        );
        // The second reads the store, and a third name awaits two sandboxes.
        assert!(matches!(
            create("a", &[DOCS]),
            Ruling::Approved { revision: 5, .. }
        ));
        gate.observe("CreateSandbox", &created("a", "id-2"))
            .unwrap();
        assert!(matches!(
            create("twice", &[DOCS]),
            Ruling::Approved { revision: 7, .. }
        ));
        assert!(matches!(
            create("twice", &[DOCS]),
            Ruling::Approved { revision: 8, .. }
        ));
        gate.observe("CreateSandbox", &created("twice", "id-3"))
            .unwrap();
        // The gateway never asked to create this one. It is asked about, and reported.
        let asked = gate.decide("UpdateConfig", &widen("old"), None);
        assert!(matches!(asked, Ok(Ruling::Unresolved(_))));
        assert_eq!(
            gate.observe("CreateSandbox", &created("old", "id-0"))
                .unwrap(),
            None
        );
    }
    let gate = gate(&ledger);
    let decide = |method: &str, operation: Value| gate.decide(method, &operation, None).unwrap();
    // A report that comes again, of a sandbox that is gone, tells nothing, and one under
    // a name nothing was created under changes nothing.
    assert_eq!(
        gate.observe("CreateSandbox", &created("a", "id-1"))
            .unwrap(),
        None
    );
    assert_eq!(gate.observe("DeleteSandbox", &gone("id-1")).unwrap(), None);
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
    assert_eq!(gate.observe("DeleteSandbox", &gone("id-3")).unwrap(), None);
    // The second sandbox's deletion still ends its grants.
    assert!(
        gate.observe("DeleteSandbox", &gone("id-2"))
            .unwrap()
            .is_some()
    );
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let (history, outcome) = ledger::verified(&kernel(), &recorded).unwrap();
    let grants = outcome.grants;
    assert!(history.grants("default/a:2").is_empty());
    assert!(!history.grants("default/twice").is_empty());
    // A command that reads the ledger takes the name for the same node.
    for (name, node) in [
        ("default/a", "default/a:3"),
        ("default/twice", "default/twice"),
        ("default/z", "default/z"),
    ] {
        assert_eq!(openshell::node(&history, name).unwrap(), node);
    }
    assert!(
        grants
            .iter()
            .all(|edge| !edge.contains(&"default/a:2".to_string())),
        "{grants:?}"
    );
}

/// A gate answers from the ledger as the file holds it now, also where it would not have
/// to ask the kernel.
#[test]
fn a_gate_does_not_answer_from_a_history_another_gate_moved_on() {
    let ledger = scratch("moved");
    let catalog = || Catalog::read(CATALOG.as_bytes()).unwrap();
    let (first, ()) = Gate::create(kernel(), catalog(), ledger.clone(), |_| Ok(())).unwrap();
    let second = Gate::open(kernel(), catalog(), ledger.clone()).unwrap();
    let grant = |subject: &str, edges: &[[&str; 2]]| Grant {
        subject: subject.into(),
        presence: Presence::Any,
        typed: false,
        edges: edges.iter().map(|edge| edge.map(String::from)).collect(),
        basis: None,
        news: false,
    };
    let sender = grant(
        "default/a",
        &[["docs", "default/a"], ["default/a", "release-collector"]],
    );
    assert!(matches!(
        first.decide(&sender).unwrap(),
        Ruling::Approved { revision: 1, .. }
    ));
    assert_eq!(
        second
            .turn(|turn| turn.retire("default/a", &json!({})))
            .unwrap(),
        Some(2)
    );
    // The grant is no longer in force, so it is decided again and not waved through.
    assert!(matches!(
        first.decide(&sender).unwrap(),
        Ruling::Approved { revision: 3, .. }
    ));

    // A refusal stands only while nothing was approved since, by anyone.
    let writer = grant(
        "default/w",
        &[["customer-data", "default/w"], ["default/w", "docs"]],
    );
    assert!(matches!(
        first.decide(&writer).unwrap(),
        Ruling::Rejected { revision: 4, .. }
    ));
    assert_eq!(
        second
            .turn(|turn| turn.retire("default/a", &json!({})))
            .unwrap(),
        Some(5)
    );
    assert!(matches!(
        first.decide(&writer).unwrap(),
        Ruling::Approved { revision: 6, .. }
    ));
}

/// A catalog says what every recorded edge meant, so it is put to the whole history: what
/// was approved must be approved again from the endpoints it was decided from.
#[test]
fn a_history_is_decided_again_under_another_catalog() {
    let ledger = scratch("rebase");
    let gate = gate(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    let approved =
        |ruling: Ruling| assert!(matches!(ruling, Ruling::Approved { .. }), "{ruling:?}");

    // An agent that uses a package index cannot be given the secret.
    approved(create("agent", &["pypi.org"]));
    let secret = create("agent", &["pypi.org", CUSTOMERS]);
    assert!(matches!(secret, Ruling::Rejected { .. }));
    // A writer leaves the secret in the store and is deleted.
    approved(create("writer", &[CUSTOMERS, DOCS]));
    gate.observe("CreateSandbox", &created("writer", "id-1"))
        .unwrap();
    gate.observe(
        "DeleteSandbox",
        &deleted("id-1", "DELETION_OUTCOME_COMPLETED"),
    )
    .unwrap();
    approved(create("sender", &["x.example", COLLECTOR]));
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let history = ledger::verified(&kernel(), &recorded).unwrap().0;
    assert_eq!(history.entries.len(), 7);

    // The operator trusts the package index. The agent then reaches nothing public, under
    // every revision, and may be given the secret.
    let trusting = CATALOG.replace("trusted:", "trusted:\n  - https://pypi.org");
    let trusting = || Catalog::read(trusting.as_bytes()).unwrap();
    let out = ledger.with_file_name("trusting.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history, trusting(), "operator", &out).unwrap(),
        6
    );
    let rebased = with_catalog(&out, trusting());
    let both = self::create("agent", &["pypi.org", CUSTOMERS]);
    approved(rebased.decide("CreateSandbox", &both, None).unwrap());
    // What the deleted writer left in the store is still there.
    let publisher = rebased.decide(
        "CreateSandbox",
        &self::create("publisher", &[DOCS, COLLECTOR]),
        None,
    );
    assert!(matches!(publisher, Ok(Ruling::Rejected { .. })));
    // The old ledger is as it was, and still refuses what it refused.
    assert!(matches!(
        create("agent", &["pypi.org", CUSTOMERS]),
        Ruling::Rejected { .. }
    ));

    // A catalog that lists a secret where a sandbox already goes would have refused that
    // sandbox. It is turned down, with the revision and the route, and leaves no ledger.
    let listing = CATALOG.replace(
        "secret:",
        "secret:\n  more:\n    endpoint: https://x.example",
    );
    let listing = Catalog::read(listing.as_bytes()).unwrap();
    let refused = ledger.with_file_name("listing.sqlite");
    let error = openshell::rebase(kernel(), &history, listing, "operator", &refused).unwrap_err();
    let expected =
        "under this catalog revision 7 would have been refused: more → default/sender → ";
    assert!(error.to_string().contains(expected), "{error}");
    assert_eq!(error.kind(), piecemeal::Kind::Invalid);
    assert!(!refused.exists());

    let taken = openshell::rebase(kernel(), &history, trusting(), "operator", &out).unwrap_err();
    assert!(
        taken.to_string().contains("there is a ledger here already"),
        "{taken}"
    );
}

/// A grant that is let through is recorded for what it was decided from, also where it
/// adds no edge: under another catalog the same endpoints may lead somewhere.
#[test]
fn a_stricter_catalog_is_put_to_grants_that_added_nothing() {
    let ledger = scratch("noted");
    let trusting = CATALOG.replace("trusted:", "trusted:\n  - https://pypi.org");
    let trusting = || Catalog::read(trusting.as_bytes()).unwrap();
    let strict = || Catalog::read(CATALOG.as_bytes()).unwrap();
    let gate = with_catalog(&ledger, trusting());
    let create = |gate: &Adapter, name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    let noted = |revision| Ruling::Approved {
        revision,
        newly_exposed: vec![],
    };

    // The index is trusted, so the agent is given no edge. Its policy is recorded all the
    // same, and not again when the sandbox sends it back.
    let whole = |name: &str, hosts: &[&str]| update(name, json!({"policy": policy(hosts)}));
    let change = |operation: Value| gate.decide("UpdateConfig", &operation, None).unwrap();
    assert_eq!(create(&gate, "agent", &["pypi.org"]), noted(2));
    gate.observe("CreateSandbox", &created("agent", "id-1"))
        .unwrap();
    assert_eq!(change(whole("agent", &["pypi.org"])), Ruling::Unaffected);
    // So is a policy that names another host and gives edges that are in force already.
    let reader = create(&gate, "reader", &[DOCS]);
    assert!(matches!(reader, Ruling::Approved { revision: 4, .. }));
    gate.observe("CreateSandbox", &created("reader", "id-2"))
        .unwrap();
    assert_eq!(change(whole("reader", &[DOCS, "pypi.org"])), noted(6));
    assert_eq!(
        change(whole("reader", &[DOCS, "pypi.org"])),
        Ruling::Unaffected
    );
    // A policy that leads nowhere under any catalog is not.
    assert_eq!(change(whole("reader", &[])), Ruling::Unaffected);

    let history = |path: &Path| {
        let recorded = Ledger {
            path: path.to_path_buf(),
            head: None,
        };
        ledger::verified(&kernel(), &recorded).unwrap().0
    };
    // Without that trust the agent reaches a host nobody listed, and cannot be given the
    // secret. The same holds after going to the trusting catalog and back.
    let stricter = ledger.with_file_name("strict.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history(&ledger), strict(), "operator", &stricter).unwrap(),
        6
    );
    // Each ledger also says which one it was made from.
    let back = ledger.with_file_name("back.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history(&stricter), trusting(), "operator", &back).unwrap(),
        7
    );
    let again = ledger.with_file_name("again.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history(&back), strict(), "operator", &again).unwrap(),
        8
    );
    for rebased in [&stricter, &again] {
        let gate = with_catalog(rebased, strict());
        let secret = create(&gate, "agent", &[CUSTOMERS]);
        let route = ["customer-data", "default/agent", "public"];
        assert!(matches!(secret, Ruling::Rejected { route: found, .. } if found == route));
    }
    // Under the trusting catalog it still can.
    assert!(matches!(
        create(&gate, "agent", &[CUSTOMERS]),
        Ruling::Approved { .. }
    ));
}

/// A policy that was refused is not one the node was given. When it is approved later it
/// is recorded with what it was decided from, like any policy the node is given first.
#[test]
fn a_policy_that_was_refused_is_recorded_when_it_is_approved() {
    let ledger = scratch("refused");
    let gate = gate(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    let gone = |id: &str| deleted(id, "DELETION_OUTCOME_COMPLETED");
    // The relay passes what the store holds on to the collector. A sandbox that read the
    // secret may then not write the store.
    assert!(matches!(
        create("relay", &[DOCS, COLLECTOR]),
        Ruling::Approved { .. }
    ));
    gate.observe("CreateSandbox", &created("relay", "id-1"))
        .unwrap();
    assert!(matches!(create("x", &[CUSTOMERS]), Ruling::Approved { .. }));
    gate.observe("CreateSandbox", &created("x", "id-2"))
        .unwrap();
    let wider = update("x", json!({"policy": policy(&[CUSTOMERS, DOCS])}));
    let refused = gate.decide("UpdateConfig", &wider, None).unwrap();
    assert!(matches!(refused, Ruling::Rejected { .. }), "{refused:?}");
    // With the relay gone it may.
    assert!(
        gate.observe("DeleteSandbox", &gone("id-1"))
            .unwrap()
            .is_some()
    );
    let approved = gate.decide("UpdateConfig", &wider, None).unwrap();
    assert!(matches!(approved, Ruling::Approved { .. }), "{approved:?}");
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let history = ledger::verified(&kernel(), &recorded).unwrap().0;
    assert!(history.entries.last().unwrap().basis.is_some());
}

/// What was released for a sink is read by a publisher that has nothing else. It is held
/// to that for as long as it lives, and a release is recorded once.
#[test]
fn a_reader_of_what_was_released_is_held_to_its_sink_for_good() {
    const RELEASES: &str = "releases.internal.test";
    let ledger = scratch("released");
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://{RELEASES}");
    let catalog = Catalog::read(CATALOG.replace(endpoint, &serving).as_bytes()).unwrap();
    let gate = with_catalog(&ledger, catalog);
    let create = |name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    let whole = |name: &str, hosts: &[&str]| {
        let change = update(name, json!({"policy": policy(hosts)}));
        gate.decide("UpdateConfig", &change, None).unwrap()
    };
    let beyond = |ruling: Ruling| match ruling {
        Ruling::Unresolved(reason) => {
            assert!(
                reason.contains("may send to release-collector only"),
                "{reason}"
            )
        }
        other => panic!("{other:?}"),
    };

    // The docs hold the secret, and a publisher that reads them is refused the collector.
    assert!(matches!(
        create("writer", &[CUSTOMERS, DOCS]),
        Ruling::Approved { .. }
    ));
    assert!(matches!(
        create("leaky", &[DOCS, COLLECTOR]),
        Ruling::Rejected { .. }
    ));
    // One that reads what was released is not: nobody wrote the secret there.
    assert!(matches!(
        create("publisher", &[RELEASES, COLLECTOR]),
        Ruling::Approved { .. }
    ));
    gate.observe("CreateSandbox", &created("publisher", "id-1"))
        .unwrap();
    // It may never reach the store as well, at its creation or later.
    beyond(create("both", &[RELEASES, COLLECTOR, DOCS]));
    beyond(whole("publisher", &[RELEASES, COLLECTOR, DOCS]));
    beyond(whole("publisher", &[DOCS]));
    // A sandbox that has a store may not be given what was released either.
    assert!(matches!(create("reader", &[DOCS]), Ruling::Approved { .. }));
    gate.observe("CreateSandbox", &created("reader", "id-2"))
        .unwrap();
    beyond(whole("reader", &[RELEASES]));
    // A reader of the secret that reads it too is the kernel's to refuse.
    let secret = create("insider", &[CUSTOMERS, RELEASES, COLLECTOR]);
    let route = ["customer-data", "default/insider", "release-collector"];
    assert!(matches!(secret, Ruling::Rejected { route: found, .. } if found == route));

    let release = |sink: &str| openshell::Release {
        export: "exp_0123456789ab".into(),
        digest: "sha256:00".into(),
        sink: sink.into(),
        by: "operator".into(),
        reason: "reviewed release notes".into(),
    };
    let recorded = openshell::release(&gate, &release("release-collector")).unwrap();
    assert!(recorded.is_some());
    assert_eq!(
        openshell::release(&gate, &release("release-collector")).unwrap(),
        None
    );
    let unserved = openshell::release(&gate, &release("public")).unwrap_err();
    assert!(
        unserved
            .to_string()
            .contains("not a sink the catalog says releases are served for")
    );
    let recorded_as = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let history = ledger::verified(&kernel(), &recorded_as).unwrap().0;
    let basis = history.entries[recorded.unwrap() - 1]
        .basis
        .as_ref()
        .unwrap();
    let told = openshell::Record::read(basis).unwrap().to_string();
    assert_eq!(
        told,
        "the release of exp_0123456789ab (sha256:00) to collector.public.test:443 by operator: \
         reviewed release notes"
    );

    // The release is decided again with the rest, and not under a catalog that serves no
    // releases for its sink.
    let serves = || Catalog::read(CATALOG.replace(endpoint, &serving).as_bytes()).unwrap();
    let again = ledger.with_file_name("again.sqlite");
    let approved =
        |entry: &&ledger::Entry| matches!(entry.decision, piecemeal::Decision::Approve(_));
    let took_effect = history.entries.iter().filter(approved).count();
    assert_eq!(
        openshell::rebase(kernel(), &history, serves(), "operator", &again).unwrap(),
        took_effect
    );
    let plain = Catalog::read(CATALOG.as_bytes()).unwrap();
    let never = ledger.with_file_name("never.sqlite");
    let refused = openshell::rebase(kernel(), &history, plain, "operator", &never);
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("cannot be classified"), "{refused}");
}

/// A ledger is started for one mode. While nothing is enforced the gateway goes on with
/// what is refused and with what it could not ask, so what such a ledger holds is less
/// than the fleet, whether or not anything was refused.
#[test]
fn a_ledger_keeps_to_the_mode_it_was_started_in() {
    let catalog = || Catalog::read(CATALOG.as_bytes()).unwrap();
    let open = |ledger: &Path| Adapter::open(kernel(), catalog(), ledger.to_path_buf());
    let start =
        |ledger: &Path, mode| Adapter::start(kernel(), catalog(), ledger.to_path_buf(), mode);
    let refused = |opened: piecemeal::error::Result<Adapter>| opened.err().unwrap().to_string();
    for (name, mode) in [("advised", Mode::Advisory), ("enforced", Mode::Enforcing)] {
        let ledger = scratch(name);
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
    let ledger = scratch("advisory-refused");
    let advised = start(&ledger, Mode::Advisory).unwrap();
    let leaky = create("a", &[CUSTOMERS, COLLECTOR]);
    let ruling = advised.decide("CreateSandbox", &leaky, None).unwrap();
    assert!(matches!(ruling, Ruling::Rejected { revision: 2, .. }));
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let history = ledger::verified(&kernel(), &recorded).unwrap().0;
    let out = ledger.with_file_name("again.sqlite");
    let error = openshell::rebase(kernel(), &history, catalog(), "operator", &out).unwrap_err();
    assert!(
        error.to_string().contains("started without enforcing"),
        "{error}"
    );
    assert!(!out.exists());
}

/// Reports of two sandboxes under one name may come in either order. Neither locks the
/// other out, and a sandbox may not create one itself.
#[test]
fn a_late_report_does_not_take_a_name_from_a_living_sandbox() {
    let ledger = scratch("late");
    let gate = gate(&ledger);
    let make = |asking: Option<&str>| {
        gate.decide("CreateSandbox", &create("a", &[DOCS]), asking)
            .unwrap()
    };
    let sync = |id: &str| {
        let whole = update("a", json!({"policy": policy(&[DOCS])}));
        gate.decide("UpdateConfig", &whole, Some(id)).unwrap()
    };
    match make(Some("id-9")) {
        Ruling::Unresolved(reason) => assert!(reason.contains("may not create"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(make(None), Ruling::Approved { revision: 2, .. }));
    assert!(matches!(make(None), Ruling::Approved { revision: 3, .. }));
    for id in ["id-2", "id-1", "id-2", "id-1"] {
        gate.observe("CreateSandbox", &created("a", id)).unwrap();
    }
    assert_eq!(sync("id-2"), Ruling::Unaffected);
    assert_eq!(sync("id-1"), Ruling::Unaffected);
    assert!(matches!(sync("id-9"), Ruling::Unresolved(_)));
    // A report without an id names no sandbox.
    gate.observe("CreateSandbox", &created("a", "")).unwrap();
    assert!(matches!(sync(""), Ruling::Unresolved(_)));
    // Each was recorded once, however often it was reported.
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    assert_eq!(
        ledger::verified(&kernel(), &recorded)
            .unwrap()
            .0
            .entries
            .len(),
        5
    );
}

/// The ledger keeps every endpoint a sandbox was given, and each once, however a policy
/// is written.
#[test]
fn a_policy_written_another_way_is_not_recorded_again() {
    let ledger = scratch("spelled");
    let gate = gate(&ledger);
    let hosts = ["one.example", "two.example", "three.example"];
    let made = gate.decide("CreateSandbox", &create("a", &hosts), None);
    assert!(matches!(made, Ok(Ruling::Approved { revision: 2, .. })));
    gate.observe("CreateSandbox", &created("a", "id-1"))
        .unwrap();
    let sync = |hosts: &[&str]| {
        let whole = update("a", json!({"policy": policy(hosts)}));
        gate.decide("UpdateConfig", &whole, Some("id-1")).unwrap()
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
    let made = gate.decide("CreateSandbox", &create("b", &twice), None);
    assert!(matches!(made, Ok(Ruling::Approved { revision: 5, .. })));
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let history = ledger::verified(&kernel(), &recorded).unwrap().0;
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

/// A catalog that starts to serve releases at a host is put to everything a sandbox was
/// ever given, not to each of its policies alone.
#[test]
fn a_catalog_that_starts_to_serve_releases_is_held_to_its_rule() {
    const RELEASES: &str = "releases.internal.test";
    let ledger = scratch("serving");
    let gate = gate(&ledger);
    gate.decide("CreateSandbox", &create("a", &[DOCS]), None)
        .unwrap();
    gate.observe("CreateSandbox", &created("a", "id-1"))
        .unwrap();
    let wider = update("a", json!({"policy": policy(&[RELEASES])}));
    let wider = gate.decide("UpdateConfig", &wider, None).unwrap();
    assert!(
        matches!(wider, Ruling::Approved { revision: 4, .. }),
        "{wider:?}"
    );
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let history = ledger::verified(&kernel(), &recorded).unwrap().0;
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://{RELEASES}");
    let catalog = Catalog::read(CATALOG.replace(endpoint, &serving).as_bytes()).unwrap();
    let out = ledger.with_file_name("out.sqlite");
    let error = openshell::rebase(kernel(), &history, catalog, "operator", &out).unwrap_err();
    let expected = "revision 4 cannot be classified: a sandbox that reads what was released";
    assert!(error.to_string().contains(expected), "{error}");
}

/// What a policy calls reading may write, so where a sink's releases are served is exposed
/// like a store: by a sandbox that read a secret, and by what was there before a catalog
/// called it so.
#[test]
fn a_secret_does_not_leave_by_way_of_what_is_released() {
    const RELEASES: &str = "releases.internal.test";
    let endpoint = "    endpoint: https://collector.public.test:443";
    let releases = |host: &str| {
        let serving = format!("{endpoint}\n    releases: https://{host}");
        CATALOG.replace(endpoint, &serving)
    };
    let route = |ruling: Ruling| match ruling {
        Ruling::Rejected { route, .. } => route.join(" "),
        other => panic!("{other:?}"),
    };
    let ledger = scratch("leaves");
    let gate = with_catalog(
        &ledger,
        Catalog::read(releases(RELEASES).as_bytes()).unwrap(),
    );
    let holder = create("holder", &[CUSTOMERS, RELEASES]);
    let holder = gate.decide("CreateSandbox", &holder, None).unwrap();
    assert!(matches!(holder, Ruling::Approved { .. }), "{holder:?}");
    let publisher = create("publisher", &[RELEASES, COLLECTOR]);
    let by = "customer-data default/holder release-collector.releases default/publisher release-collector";
    assert_eq!(
        route(gate.decide("CreateSandbox", &publisher, None).unwrap()),
        by
    );

    // The docs hold the secret. Calling them releases does not make them clean.
    let ledger = scratch("renamed");
    let gate = self::gate(&ledger);
    let writer = create("writer", &[CUSTOMERS, DOCS]);
    gate.decide("CreateSandbox", &writer, None).unwrap();
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let history = ledger::verified(&kernel(), &recorded).unwrap().0;
    let docs = "  docs:\n    kind: git\n    endpoint: https://docs.internal.test:443\n";
    let renamed = releases(DOCS).replace(
        docs,
        "  other:\n    kind: git\n    endpoint: https://o.test\n",
    );
    let renamed = || Catalog::read(renamed.as_bytes()).unwrap();
    let out = ledger.with_file_name("renamed.sqlite");
    openshell::rebase(kernel(), &history, renamed(), "operator", &out).unwrap();
    let gate = with_catalog(&out, renamed());
    let publisher = create("publisher", &[DOCS, COLLECTOR]);
    let by = "customer-data default/writer release-collector.releases default/publisher release-collector";
    assert_eq!(
        route(gate.decide("CreateSandbox", &publisher, None).unwrap()),
        by
    );
}

/// Nobody writes to a ledger while another file is put in its place, and what was written
/// before that stops it. Whoever waited then finds the new file.
#[test]
fn a_ledger_that_was_written_to_is_not_replaced() {
    let ledger = scratch("replaced");
    let gate = gate(&ledger);
    let make = |name: &str| {
        let made = create(name, &[DOCS]);
        gate.decide("CreateSandbox", &made, None)
    };
    make("a").unwrap();
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let history = || ledger::verified(&kernel(), &recorded).unwrap().0;
    let before = history();
    make("b").unwrap();
    let error = ledger::while_at(&ledger, &before.head, || Ok(())).unwrap_err();
    assert!(
        error.to_string().contains("written to meanwhile"),
        "{error}"
    );

    let now = history();
    let copy = ledger.with_file_name("copy.sqlite");
    thread::scope(|scope| {
        let waiting = ledger::while_at(&ledger, &now.head, || {
            let waiting = scope.spawn(|| make("c"));
            thread::sleep(std::time::Duration::from_millis(200));
            fs::copy(&ledger, &copy).unwrap();
            fs::rename(&copy, &ledger).unwrap();
            Ok(waiting)
        });
        assert!(matches!(
            waiting.unwrap().join().unwrap(),
            Ok(Ruling::Approved { revision: 4, .. })
        ));
    });
    assert_eq!(history().entries.len(), 4);
}

/// An entry that says more than this version reads could mean something else, as those of
/// an earlier version that marked what was not enforced.
#[test]
fn an_entry_that_says_more_than_is_read_stops_the_interceptor() {
    let catalog = || Catalog::read(CATALOG.as_bytes()).unwrap();
    let ledger = scratch("more");
    let more = json!({"node": "default/a", "sandbox": "default/a", "event": "granted",
        "creating": true, "endpoints": [], "advisory": true});
    let first = |turn: &mut Turn| turn.note("default/a", &more);
    drop(Gate::create(kernel(), catalog(), ledger.clone(), first).unwrap());
    let error = Adapter::open(kernel(), catalog(), ledger);
    let error = error.err().unwrap().to_string();
    assert!(error.contains("revision 1 was not recorded by"), "{error}");
}

fn profile(id: &str, hosts: &[&str]) -> Value {
    let endpoint = |host: &&str| json!({"host": host, "port": 443.0});
    let endpoints: Vec<Value> = hosts.iter().map(endpoint).collect();
    json!({"id": id, "endpoints": endpoints})
}

/// A sandbox gets what its provider's profile reaches with its own policy, and is decided
/// for both together.
#[test]
fn a_provider_counts_for_the_sandbox_that_has_it() {
    let ledger = scratch("providers");
    let gate = gate(&ledger);
    let scope = json!({"workspace": "default"});
    let ask = |method: &str, mut operation: Value| {
        operation["workspaceScope"] = scope.clone();
        gate.decide(method, &operation, None).unwrap()
    };
    let import = |id: &str, hosts: &[&str]| {
        let mut profile = profile(id, hosts);
        profile["annotations"] = json!({"piecemeal/profile": format!("default/{id}")});
        ask(
            "ImportProviderProfiles",
            json!({"profiles": [{"profile": profile}]}),
        )
    };
    let imported = |id: &str| {
        let labelled =
            json!({"id": id, "annotations": {"piecemeal/profile": format!("default/{id}")}});
        let response = json!({"imported": true, "profiles": [labelled]});
        gate.observe("ImportProviderProfiles", &response).unwrap();
    };
    let provide = |name: &str, kind: &str| {
        let provider =
            json!({"metadata": {"name": name}, "type": kind, "profileWorkspace": "default"});
        ask("CreateProvider", json!({"provider": provider}))
    };
    let provided = |name: &str| {
        let response = json!({"provider": {"metadata": {"name": name, "workspace": "default"}}});
        gate.observe("CreateProvider", &response).unwrap();
    };
    let create = |name: &str, hosts: &[&str], provider: &str| {
        let mut operation = create(name, hosts);
        operation["spec"]["providers"] = json!([provider]);
        ask("CreateSandbox", operation)
    };
    let attach = |sandbox: &str, provider: &str| {
        let operation = json!({"sandbox": sandbox, "provider": provider});
        ask("AttachSandboxProvider", operation)
    };
    let unresolved = |ruling: Ruling, expected: &str| match ruling {
        Ruling::Unresolved(reason) => assert!(reason.contains(expected), "{reason}"),
        other => panic!("{expected}: {other:?}"),
    };
    let approved =
        |ruling: Ruling| assert!(matches!(ruling, Ruling::Approved { .. }), "{ruling:?}");

    // A provider that was there before the interceptor could be of any type.
    unresolved(create("early", &[], "mine"), "creating the provider");
    assert_eq!(revision(&gate), 1);

    approved(import("records", &[CUSTOMERS]));
    unresolved(provide("mine", "records"), "importing the provider profile");
    imported("records");
    approved(provide("mine", "records"));
    unresolved(create("early", &[], "mine"), "creating the provider");
    provided("mine");
    // Its reports told all there is to tell.
    let before = revision(&gate);
    provided("mine");
    imported("records");
    assert_eq!(provide("mine", "records"), Ruling::Unaffected);
    assert_eq!(import("records", &[CUSTOMERS]), Ruling::Unaffected);
    assert_eq!(revision(&gate), before);

    let route = names(&["customer-data", "default/agent", "release-collector"]);
    match create("agent", &[COLLECTOR], "mine") {
        Ruling::Rejected { route: found, .. } => assert_eq!(found, route),
        other => panic!("{other:?}"),
    }
    // What was refused has no provider, so the profile can still be given more.
    approved(import("records", &[CUSTOMERS, DOCS]));
    match create("agent", &[], "mine") {
        Ruling::Approved { newly_exposed, .. } => {
            assert_eq!(newly_exposed, names(&["default/agent", "docs"]));
        }
        other => panic!("{other:?}"),
    }
    let wider = import("records", &[CUSTOMERS, DOCS, COLLECTOR]);
    unresolved(wider, "has or had a provider of the type default/records");
    assert_eq!(import("records", &[DOCS]), Ruling::Unaffected);

    // A provider is attached to a sandbox the gateway reported, and is a change like another.
    approved(import("out", &[COLLECTOR]));
    imported("out");
    approved(provide("out", "out"));
    provided("out");
    unresolved(attach("agent", "out"), "has not reported creating");
    gate.observe("CreateSandbox", &created("agent", "id-1"))
        .unwrap();
    match attach("agent", "out") {
        Ruling::Rejected { route: found, .. } => assert_eq!(found, route),
        other => panic!("{other:?}"),
    }
    assert_eq!(attach("agent", "mine"), Ruling::Unaffected);

    // What a profile names that nobody can classify is said to come from it.
    approved(import("odd", &["10.0.5.20"]));
    imported("odd");
    approved(provide("odd", "odd"));
    provided("odd");
    unresolved(
        create("plain", &[], "odd"),
        "its provider default/odd may add what its profile was once allowed: 10.0.5.20",
    );

    // A profile that names no endpoint adds none, and is held to that while it is in use.
    approved(import("bare", &[]));
    imported("bare");
    approved(provide("bare", "bare"));
    provided("bare");
    approved(attach("agent", "bare"));
    unresolved(import("bare", &[COLLECTOR]), "of the type default/bare");

    // The ledger holds all of it: an interceptor that starts again answers the same, also
    // under another catalog, and a deleted sandbox no longer has a provider.
    let looser = CATALOG.replace(
        "  - https://inference",
        "  - https://other.test:443\n  - https://inference",
    );
    let read = || Catalog::read(looser.as_bytes()).unwrap();
    let out = scratch("providers-rebased");
    drop(gate);
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let (history, _) = ledger::verified(&kernel(), &recorded).unwrap();
    openshell::rebase(kernel(), &history, read(), "operator", &out).unwrap();
    for gate in [self::gate(&ledger), with_catalog(&out, read())] {
        let import = |hosts: &[&str]| {
            let mut bare = profile("bare", hosts);
            bare["annotations"] = json!({"piecemeal/profile": "default/bare"});
            let profiles = json!([{"profile": bare}]);
            let operation = json!({"profiles": profiles, "workspaceScope": scope});
            gate.decide("ImportProviderProfiles", &operation, None)
                .unwrap()
        };
        unresolved(import(&[COLLECTOR]), "default/bare");
        gate.observe(
            "DeleteSandbox",
            &deleted("id-1", "DELETION_OUTCOME_COMPLETED"),
        )
        .unwrap();
        approved(import(&[COLLECTOR]));
    }
}

fn revision(gate: &Adapter) -> usize {
    let entries = |history: &ledger::History| history.entries.len();
    gate.gate().history(entries).unwrap()
}

/// A release is of bytes for a place, and whoever read them keeps them. Another catalog
/// neither sends them elsewhere under the sink's name nor lets a reader go.
#[test]
fn another_catalog_does_not_loosen_what_was_released() {
    let catalog = |sink: &str, releases: &str, more: &str| {
        let endpoint = "    endpoint: https://collector.public.test:443";
        let serving =
            format!("    endpoint: https://{sink}\n    releases: https://{releases}{more}");
        Catalog::read(CATALOG.replace(endpoint, &serving).as_bytes()).unwrap()
    };
    let ledger = scratch("moved");
    let gate = with_catalog(&ledger, catalog(COLLECTOR, "rel.test", ""));
    let decide = |method: &str, operation: Value| gate.decide(method, &operation, None).unwrap();
    let reader = decide("CreateSandbox", create("p", &["rel.test"]));
    assert!(matches!(reader, Ruling::Approved { .. }));
    let created = created("p", "id-1");
    gate.observe("CreateSandbox", &created).unwrap();
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let rebase = |name: &str, catalog: Catalog| {
        let history = ledger::verified(&kernel(), &recorded).unwrap().0;
        let out = ledger.with_file_name(name);
        let _ = fs::remove_file(&out);
        let rebased = openshell::rebase(kernel(), &history, catalog, "operator", &out);
        assert_eq!(rebased.is_ok(), out.exists());
        rebased.map_err(|error| error.to_string())
    };
    // Nothing was released yet, so nobody holds any of it.
    rebase("before", catalog(COLLECTOR, "rel2.test", "")).unwrap();

    let release = openshell::Release {
        export: "exp_0123456789ab".into(),
        digest: "sha256:00".into(),
        sink: "release-collector".into(),
        by: "operator".into(),
        reason: "reviewed".into(),
    };
    openshell::release(&gate, &release).unwrap();
    for (name, moved) in [
        ("unlisted", catalog(COLLECTOR, "rel2.test", "")),
        (
            "another",
            catalog(
                COLLECTOR,
                "rel2.test",
                "\n  other:\n    endpoint: https://other.test\n    releases: https://rel.test",
            ),
        ),
    ] {
        let error = rebase(name, moved).unwrap_err();
        assert!(
            error.contains("served from rel.test:443, and the catalog now has them at"),
            "{name}: {error}"
        );
    }
    let old = format!("\n  old:\n    endpoint: https://{COLLECTOR}");
    let error = rebase("elsewhere", catalog("attacker.test", "rel.test", &old)).unwrap_err();
    assert!(
        error.contains("now has them at attacker.test:443 and rel.test:443"),
        "{error}"
    );
    rebase("same", catalog(COLLECTOR, "rel.test", "")).unwrap();

    // The bytes may still be served where they were, so a reader that is gone changes nothing.
    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    assert!(gate.observe("DeleteSandbox", &gone).unwrap().is_some());
    rebase("moved", catalog(COLLECTOR, "rel2.test", "")).unwrap_err();
}

/// A gate goes on from what others wrote. Releases that race are recorded once, and each
/// is made though others write all the while.
#[test]
fn releases_that_arrive_together_are_recorded_once() {
    let ledger = scratch("racing");
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://rel.test");
    let listed = CATALOG.replace(endpoint, &serving);
    let open = || with_catalog(&ledger, Catalog::read(listed.as_bytes()).unwrap());
    // A release does not start a ledger: one that is missing was lost.
    drop(open());
    let release = |export: usize| openshell::Release {
        export: format!("exp_{export:012}"),
        digest: "sha256:00".into(),
        sink: "release-collector".into(),
        by: "operator".into(),
        reason: "reviewed".into(),
    };
    let recorded = thread::scope(|scope| {
        let releasing = |_| {
            scope.spawn(|| {
                let gate = open();
                (0..8)
                    .filter(|export| {
                        openshell::release(&gate, &release(*export))
                            .unwrap()
                            .is_some()
                    })
                    .count()
            })
        };
        let running: Vec<_> = (0..4).map(releasing).collect();
        let made = running.into_iter().map(|thread| thread.join().unwrap());
        made.sum::<usize>()
    });
    assert_eq!(recorded, 8);
    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let (history, _) = ledger::verified(&kernel(), &recorded).unwrap();
    assert_eq!(history.entries.len(), 9);
}

/// An `openshell` that answers from files: what it says to a probe, and a page of sandboxes
/// for each token.
fn openshell_with(scratch: &Path, probe: &str, pages: &[(&str, &[&str])]) -> PathBuf {
    openshell_that_turns(scratch, [probe, probe], pages)
}

/// One that says something else to the second probe than to the first.
fn openshell_that_turns(
    scratch: &Path,
    [first, then]: [&str; 2],
    pages: &[(&str, &[&str])],
) -> PathBuf {
    let asked = scratch.join("asked");
    let _ = fs::remove_file(&asked);
    let asked = asked.display();
    // It is held to one gateway in every call.
    let mut script = "#!/bin/sh\n[ \"$1 $2\" = '--gateway ours' ] || exit 3\nshift 2\n".to_string();
    script += "case \"$*\" in\n";
    script += &format!(
        "  'provider profile import'*) if [ -e '{asked}' ]; then echo \"{then}\"; else \
         echo \"{first}\"; touch '{asked}'; fi >&2; exit 1 ;;\n"
    );
    // The first page is asked for without a token, so what matches it comes last.
    for (index, (token, ids)) in pages
        .iter()
        .enumerate()
        .skip(1)
        .chain(pages.iter().enumerate().take(1))
    {
        let next = pages.get(index + 1).map_or("", |(next, _)| next);
        let listed: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
        let page = json!({"sandboxes": listed, "next_page_token": next});
        let asked = match token.is_empty() {
            true => "'sandbox list --all-workspaces'*".to_string(),
            false => format!("*'--page-token {token}'"),
        };
        script += &format!("  {asked}) echo '{page}' ;;\n");
    }
    script += "  *) echo unexpected >&2; exit 2 ;;\nesac\n";
    let command = scratch.join("openshell");
    // Written by another process, so that no thread of this one holds it open for writing.
    let mut writing = std::process::Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(&command)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = writing.stdin.take().unwrap();
    std::io::Write::write_all(&mut input, script.as_bytes()).unwrap();
    drop(input);
    assert!(writing.wait().unwrap().success());
    command
}

#[test]
fn grants_end_for_sandboxes_the_right_gateway_no_longer_has() {
    let ledger = scratch("prune");
    let state = ledger.parent().unwrap();
    let serving = gate(&ledger);
    let make = |name: &str, id: &str| {
        let made = serving.decide("CreateSandbox", &create(name, &[DOCS]), None);
        assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
        if !id.is_empty() {
            serving
                .observe("CreateSandbox", &created(name, id))
                .unwrap();
        }
    };
    let catalog = Catalog::read(CATALOG.as_bytes()).unwrap();
    let pruning = Adapter::open(kernel(), catalog, ledger.clone()).unwrap();
    let prune = |command: &Path| {
        let openshell = openshell::Openshell {
            command,
            gateway: "ours",
        };
        openshell::prune(&pruning, &openshell, state)
    };
    // Nothing is asked where the ledger holds no sandbox.
    let missing = state.join("missing");
    assert_eq!(prune(&missing).unwrap(), (0, vec![]));

    make("stays", "id-1");
    make("leaves", "id-2");
    make("twice", "id-3");
    make("twice", "");
    let standing = pruning.standing().unwrap();
    assert_eq!(standing.sandboxes.len(), 3);
    assert_eq!(standing.revision, revision(&serving));
    assert_eq!(
        serving.head_at(standing.revision).unwrap(),
        Some(standing.head.clone())
    );
    assert_eq!(serving.head_at(standing.revision + 1).unwrap(), None);

    let refuses = |command: &Path, expected: &str| {
        let error = prune(command).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(revision(&serving), standing.revision);
        assert_eq!(
            fs::read_dir(state)
                .unwrap()
                .filter(|entry| {
                    let name = entry.as_ref().unwrap().file_name();
                    name.to_string_lossy().starts_with(".probe")
                })
                .count(),
            0
        );
    };
    refuses(&missing, "No such file");
    // Another gateway has none of these sandboxes, whether or not it asks an interceptor.
    let empty: &[(&str, &[&str])] = &[("", &[])];
    let elsewhere = openshell_with(state, "id is not a valid profile id", empty);
    refuses(
        &elsewhere,
        "did not answer as one that asks the interceptor",
    );
    let said =
        |revision: usize, head: &str| format!("PM003: revision {revision} has the head {head}");
    let zeros = "0".repeat(64);
    for other in [
        said(standing.revision, &zeros),
        said(standing.revision + 1, &standing.head),
        format!("another matter: {}", standing.head),
        // The ledger's own head, in a message that is not the interceptor's answer.
        said(standing.revision, &standing.head).replace("PM003: ", "previous "),
    ] {
        refuses(&openshell_with(state, &other, empty), "did not answer");
    }

    // The answer as the command prints it, broken over lines behind a border.
    let (start, end) = standing.head.split_at(40);
    let answer = format!(
        "  | PM003: revision {} has\n  | the head {start}\n  | {end}",
        standing.revision
    );
    refuses(&openshell_with(state, &answer, &[]), "were not listed");
    refuses(
        &openshell_with(state, &answer, &[("", &["id-1", ""])]),
        "not one this version reads",
    );
    refuses(
        &openshell_with(state, &answer, &[("", &["id-1", "id-2 "])]),
        "not one this version reads",
    );

    let pages: &[(&str, &[&str])] = &[("", &["id-9"]), ("next", &["id-1"])];
    let circle: &[(&str, &[&str])] = &[("", &["id-1"]), ("next", &["id-2"]), ("next", &[])];
    refuses(&openshell_with(state, &answer, circle), "in a circle");
    // The name is given to another gateway while the sandboxes are listed.
    let turned = openshell_that_turns(state, [&answer, "id is not valid"], pages);
    refuses(&turned, "did not answer");
    let (held, gone) = prune(&openshell_with(state, &answer, pages)).unwrap();
    assert_eq!(held, 3);
    let told: Vec<_> = gone
        .iter()
        .map(|gone| (gone.sandbox.as_str(), gone.ended.is_some()))
        .collect();
    // A second creation under a name may still be to come, so it keeps its grants.
    assert_eq!(told, [("default/leaves", true), ("default/twice", false)]);
    let grants = |node: &str| {
        let read = |history: &ledger::History| history.grants(node).len();
        serving.gate().history(read).unwrap()
    };
    assert_eq!((grants("default/stays"), grants("default/leaves")), (2, 0));
    assert_eq!(grants("default/twice"), 2);

    // The interceptor goes on from there: the name is of a new sandbox.
    make("leaves", "id-4");
    assert_eq!(grants("default/leaves:2"), 2);
}

/// Another process ends grants while an interceptor decides. What is decided for a name is
/// for the sandbox it stands for in the ledger the decision is recorded in.
#[test]
fn a_decision_is_for_the_sandbox_a_name_stands_for_when_it_is_recorded() {
    let ledger = scratch("interleaved");
    let serving = gate(&ledger);
    let make = |name: &str| {
        let made = serving.decide("CreateSandbox", &create(name, &[DOCS]), None);
        assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
    };
    // The end comes first in a third of the rounds, the creation in another, and in the rest
    // they race.
    let ending = gate(&ledger);
    for round in 0..200 {
        let (name, id) = (format!("n{round}"), format!("id-{round}"));
        make(&name);
        serving
            .observe("CreateSandbox", &created(&name, &id))
            .unwrap();
        let end = || ending.gone(&id).map(drop).unwrap();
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
    let recorded = Ledger {
        path: ledger,
        head: None,
    };
    let (history, _) = ledger::verified(&kernel(), &recorded).unwrap();
    let mut ended = std::collections::BTreeSet::new();
    let mut after = 0;
    for entry in &history.entries[1..] {
        let basis = entry.basis.as_ref().unwrap();
        let record = openshell::Record::read(basis).unwrap();
        let node = match ended.contains(&record.sandbox) {
            true => format!("{}:2", record.sandbox),
            false => record.sandbox.clone(),
        };
        assert_eq!(record.node, node);
        after += usize::from(node != record.sandbox);
        if basis["event"] == "deleted" {
            ended.insert(record.sandbox);
        }
    }
    assert!((67..=133).contains(&after), "{after} of 200 came after");
}

/// The gateway looks a sandbox up by its name once a change was let through, and by then the
/// name may be of the next sandbox. So a name that was given back rests for a while.
#[test]
fn a_change_on_its_way_does_not_reach_the_next_sandbox_of_the_name() {
    let ledger = scratch("settling");
    let open = |settles| gate(&ledger).settling_in(settles);
    let serving = open(Duration::from_secs(60));
    let make = |serving: &Adapter, hosts: &[&str]| {
        serving
            .decide("CreateSandbox", &create("a", hosts), None)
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
    let own = serving.decide("UpdateConfig", &same, Some("id-2")).unwrap();
    assert_eq!(own, Ruling::Unaffected);
    end(&serving, "id-2");
    approved(make(&serving, &[CUSTOMERS]));
    serving
        .observe("CreateSandbox", &created("a", "id-3"))
        .unwrap();
    // A person's change may be on its way though it tells nothing new.
    let again = serving.decide("UpdateConfig", &same, None).unwrap();
    assert_eq!(again, Ruling::Unaffected);
    end(&serving, "id-3");
    rests(make(&serving, &[DOCS]));
    thread::sleep(settles);
    approved(make(&serving, &[DOCS]));
}

/// A catalog says what a place is now, and a rebase puts it to a time when places were
/// others. A secret that moved must not leave what was learned at its old place behind.
#[test]
fn a_secret_that_moved_is_still_known_where_it_was_learned() {
    let ledger = scratch("moved-secret");
    let serving = gate(&ledger);
    let make = |gate: &Adapter, name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
            .unwrap()
    };
    make(&serving, "writer", &[CUSTOMERS, DOCS]);
    serving
        .observe("CreateSandbox", &created("writer", "id-1"))
        .unwrap();
    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    serving.observe("DeleteSandbox", &gone).unwrap().unwrap();
    let recorded = |path: &Path| {
        let ledger = Ledger {
            path: path.to_path_buf(),
            head: None,
        };
        ledger::verified(&kernel(), &ledger).unwrap()
    };
    let (history, _) = recorded(&ledger);
    let rebase = |name: &str, listed: &str| {
        let out = ledger.with_file_name(name);
        let catalog = Catalog::read(listed.as_bytes()).unwrap();
        openshell::rebase(kernel(), &history, catalog, "operator", &out).map(|_| out)
    };
    let old = "endpoint: https://customers.internal.test:443";
    let new = "endpoint: https://new.internal.test";
    let lost = rebase("lost", &CATALOG.replace(old, new)).unwrap_err();
    let lost = lost.to_string();
    assert!(
        lost.contains("customer-data may hold a secret at customers.internal.test:443"),
        "{lost}"
    );
    assert!(!ledger.with_file_name("lost").exists());

    let both = CATALOG.replace(old, &format!("{new}\n    also: [https://{CUSTOMERS}]"));
    let out = rebase("both", &both).unwrap();
    let (after, outcome) = recorded(&out);
    assert!(outcome.exposed.contains(&"docs".to_string()));
    // The new ledger says which one it was made from, and who made it.
    let last = after.entries.last().unwrap().basis.as_ref().unwrap();
    assert_eq!(
        (&last["event"], &last["from"], &last["by"]),
        (&json!("rebased"), &json!(history.head), &json!("operator"))
    );
    let both = with_catalog(&out, Catalog::read(both.as_bytes()).unwrap());
    for hosts in [&["new.internal.test", COLLECTOR][..], &[DOCS, COLLECTOR]] {
        let ruling = make(&both, "publisher", hosts);
        assert!(matches!(ruling, Ruling::Rejected { .. }), "{ruling:?}");
    }
}

/// What a place may hold stays with the place, through any number of catalogs and whatever
/// they call it.
#[test]
fn no_catalog_makes_a_place_clean_that_may_hold_a_secret() {
    let docs = "docs:\n    kind: git\n    endpoint: https://docs.internal.test:443";
    let mirrored = CATALOG.replace(docs, &format!("{docs}\n    also: [https://mirror.test]"));
    let ledger = scratch("places-kept");
    let serving = with_catalog(&ledger, Catalog::read(mirrored.as_bytes()).unwrap());
    let ruling = serving
        .decide("CreateSandbox", &create("writer", &[CUSTOMERS, DOCS]), None)
        .unwrap();
    assert!(matches!(ruling, Ruling::Approved { .. }));
    serving
        .observe("CreateSandbox", &created("writer", "id-1"))
        .unwrap();
    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    serving.observe("DeleteSandbox", &gone).unwrap().unwrap();
    let history = |path: &Path| {
        let ledger = Ledger {
            path: path.to_path_buf(),
            head: None,
        };
        ledger::verified(&kernel(), &ledger).unwrap().0
    };
    let rebase = |history: &ledger::History, name: &str, listed: &str| {
        let out = ledger.with_file_name(name);
        let catalog = Catalog::read(listed.as_bytes()).unwrap();
        let rebased = openshell::rebase(kernel(), history, catalog, "operator", &out);
        assert_eq!(rebased.is_ok(), out.exists());
        rebased.map(|_| out).map_err(|error| error.to_string())
    };
    let recorded = history(&ledger);

    // One store becomes two, and nothing was ever written to the second by its name.
    let archive = "archive:\n    kind: git\n    endpoint: https://mirror.test";
    let split = CATALOG.replace(docs, &format!("{docs}\n  {archive}"));
    let error = rebase(&recorded, "split", &split).unwrap_err();
    assert!(
        error.contains("docs may hold a secret at mirror.test:443"),
        "{error}"
    );
    // Nor does the place become one that nobody looks at.
    let trusted = CATALOG.replace("trusted:", "trusted:\n  - https://mirror.test");
    for listed in [CATALOG, &trusted] {
        rebase(&recorded, "dropped", listed).unwrap_err();
    }

    // A store that is a secret for a while is still not clean as a store.
    let secret = CATALOG
        .replace(&format!("  {docs}\n"), "  wiki:\n    kind: git\n    endpoint: https://wiki.test\n")
        .replace("secret:\n", "secret:\n  docs:\n    endpoint: https://docs.internal.test\n    also: [https://mirror.test]\n");
    let between = rebase(&recorded, "between", &secret).unwrap();
    let moved = mirrored.replace(CUSTOMERS, "new.internal.test");
    let error = rebase(&history(&between), "back", &moved).unwrap_err();
    assert!(error.contains("may hold a secret at"), "{error}");
    // With the old place of the secret kept it goes back, and docs is as it was.
    let kept = mirrored.replace(
        "endpoint: https://customers.internal.test:443",
        "endpoint: https://new.internal.test\n    also: [https://customers.internal.test]",
    );
    rebase(&history(&between), "kept", &kept).unwrap();

    // A history that was exported is the same history.
    let agent = with_catalog(&ledger, Catalog::read(mirrored.as_bytes()).unwrap());
    let ruling = agent
        .decide("CreateSandbox", &create("agent", &[CUSTOMERS]), None)
        .unwrap();
    assert!(matches!(ruling, Ruling::Approved { .. }));
    let live = history(&ledger);
    let read = ledger::History::read(serde_json::to_vec(&live).unwrap().as_slice()).unwrap();
    assert_eq!(read.grants("default/agent"), live.grants("default/agent"));
    assert!(!read.grants("default/agent").is_empty());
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
    let ledger = scratch("places");
    let gate = with_catalog(&ledger, Catalog::read(listed.as_bytes()).unwrap());
    let make = |name: &str, hosts: &[&str]| {
        gate.decide("CreateSandbox", &create(name, hosts), None)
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
