use piecemeal::Kernel;
use piecemeal::admission::{Gate, Ruling};
use piecemeal::catalog::Catalog;
use piecemeal::ledger::{self, Ledger};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

const CATALOG: &str = include_str!("../examples/release/piecemeal.yaml");

fn kernel() -> Kernel {
    Kernel::at(fs::canonicalize("dist/libexec/piecemeal/kernel").unwrap())
}

fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("piecemeal-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path.join("fleet.sqlite")
}

fn gate(ledger: &Path) -> Gate {
    let catalog = Catalog::read(CATALOG.as_bytes()).unwrap();
    Gate::new(kernel(), catalog, ledger.to_path_buf())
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
    let decide = |method: &str, operation: Value| gate.decide(method, &operation).unwrap();

    // Nothing is recorded, and no ledger started, until an operation grants something.
    let idle = decide("CreateSandbox", create("idle", &[]));
    assert_eq!(idle, Ruling::Unaffected);
    let unlisted = decide("CreateSandbox", create("probe", &["10.0.5.20"]));
    assert!(matches!(unlisted, Ruling::Unresolved(_)));
    assert!(!ledger.exists());

    let writer = decide("CreateSandbox", create("writer", &[CUSTOMERS, DOCS]));
    assert_eq!(
        writer,
        Ruling::Approved {
            revision: 1,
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
            revision: 2,
            route: names(&route),
        }
    );

    // The rejected sandbox never began, so it can be created with less.
    let reader = decide("CreateSandbox", create("publisher", &[DOCS]));
    assert_eq!(
        reader,
        Ruling::Approved {
            revision: 3,
            newly_exposed: names(&["default/publisher"]),
        }
    );
    let added = json!({"mergeOperations": [{"addRule": {"ruleName": "out", "rule":
        {"name": "out", "endpoints": [{"host": "example.com", "port": 443.0}]}}}]});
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
            revision: 4,
            route: names(&route),
        }
    );
    let replaced = decide(
        "UpdateConfig",
        update("publisher", json!({"policy": policy(&[DOCS])})),
    );
    assert_eq!(
        replaced,
        Ruling::Approved {
            revision: 5,
            newly_exposed: vec![],
        }
    );

    // A removal is not relied on until it is confirmed, so it records nothing.
    let removed = json!({"mergeOperations": [{"removeEndpoint": {"host": DOCS, "port": 443.0}}]});
    assert_eq!(
        decide("UpdateConfig", update("writer", removed)),
        Ruling::Unaffected
    );

    for (method, operation, reason) in [
        (
            "CreateSandbox",
            create("writer", &[DOCS]),
            "already in the ledger",
        ),
        (
            "CreateSandbox",
            create("Writer", &[DOCS]),
            "differs only in case",
        ),
        (
            "UpdateConfig",
            update("writer", json!({"global": true})),
            "global policy",
        ),
        ("AttachSandboxProvider", json!({}), "not an operation"),
    ] {
        match gate.decide(method, &operation).unwrap() {
            Ruling::Unresolved(found) => assert!(found.contains(reason), "{found}"),
            other => panic!("{reason}: {other:?}"),
        }
    }

    let recorded = Ledger {
        path: ledger.clone(),
        head: None,
    };
    let (history, outcome) = ledger::verified(&kernel(), &recorded).unwrap();
    assert_eq!(history.entries.len(), 5);
    assert!(outcome.exposed.contains(&"default/publisher".to_string()));

    // Another catalog would give the recorded names another meaning.
    let other = CATALOG.replace("  docs:", "  wiki:");
    let other = Gate::new(kernel(), Catalog::read(other.as_bytes()).unwrap(), ledger);
    let stale = other
        .decide("CreateSandbox", &create("late", &[DOCS]))
        .unwrap();
    assert!(matches!(stale, Ruling::Unresolved(reason) if reason.contains("another catalog")));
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
            thread::spawn(move || gate.decide("CreateSandbox", &operation).unwrap())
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
    assert_eq!(revisions, [1, 2, 3, 4]);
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
        4
    );
}
