//! One ledger and several who write to it, in this process and in others.

use crate::support::command::{on_ledger, report, status};
use crate::support::gateway::{adapter, create};
use crate::support::{
    CATALOG, COLLECTOR, CUSTOMERS, DOCS, NEXT_PLAN, PLAN, Scratch, catalog, kernel, scratch_ledger,
    verified,
};
use piecemeal::ExpectedNode;
use piecemeal::decider::{Decider, Grant, Ruling};
use piecemeal::ledger::{self};
use piecemeal::openshell::Caller;
use piecemeal::openshell::{Adapter, Mode};
use serde_json::json;
use std::fs;
use std::sync::Arc;
use std::thread;

/// Whoever loses the race to start a ledger must leave the winner's ledger alone.
#[test]
fn two_processes_starting_one_ledger_leave_one_ledger() {
    let scratch = Scratch::new("starting");
    for round in 0..25 {
        let ledger = scratch.file(&format!("{round}.sqlite"));
        let starting: Vec<_> = (0..2)
            .map(|_| {
                let ledger = ledger.clone();
                std::thread::spawn(move || on_ledger(&["record", "-", "--create"], &ledger, PLAN))
            })
            .collect();
        let mut codes: Vec<_> = starting
            .into_iter()
            .map(|process| process.join().unwrap().status.code())
            .collect();
        codes.sort();
        // The release plan ends in a rejected step, which is exit 1.
        assert_eq!(codes, [Some(1), Some(2)], "round {round}");
        assert_eq!(status(&ledger)["revision"], 4, "round {round}");
    }
}

#[test]
fn concurrent_writers_are_serialized() {
    let scratch = Scratch::new("concurrent");
    let ledger = scratch.ledger();
    on_ledger(&["record", "-", "--create"], &ledger, PLAN);
    let writers: Vec<_> = (0..6)
        .map(|writer| {
            let ledger = ledger.clone();
            std::thread::spawn(move || {
                let plan = NEXT_PLAN.replace("fresh-publisher", &format!("publisher-{writer}"));
                on_ledger(&["record", "-", "--json"], &ledger, &plan)
            })
        })
        .collect();
    let mut baselines: Vec<_> = writers
        .into_iter()
        .map(|writer| {
            report(&writer.join().unwrap())["baseline"]
                .as_u64()
                .unwrap()
        })
        .collect();
    baselines.sort();
    assert_eq!(baselines, [4, 6, 8, 10, 12, 14]);
    assert_eq!(status(&ledger)["revision"], 16);
}

#[test]
fn operations_that_arrive_together_are_decided_one_after_another() {
    let ledger = scratch_ledger("together");
    let adapter = Arc::new(adapter(&ledger));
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
            let adapter = Arc::clone(&adapter);
            thread::spawn(move || {
                adapter
                    .decide("CreateSandbox", &operation, Caller::Person)
                    .unwrap()
            })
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
    assert_eq!(verified(&ledger).0.entries.len(), 5);
}

/// Two adapters on one ledger, as when one interceptor takes over from another, each see what
/// the other recorded.
#[test]
fn two_gates_on_one_ledger_follow_each_other() {
    let ledger = scratch_ledger("shared");
    let first = adapter(&ledger);
    let second = adapter(&ledger);
    let create = |adapter: &Adapter, name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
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
    // The same creation through the other adapter is one more sandbox the name may stand for.
    let again = create(&first, "sender", &[COLLECTOR]);
    assert!(
        matches!(again, Ruling::Approved { revision: 6, .. }),
        "{again:?}"
    );

    // Of two that start it at once one does, and the other can then go on with it.
    for round in 0..40 {
        let ledger = scratch_ledger(&format!("shared-{round}"));
        let start = || {
            let catalog = catalog(CATALOG);
            Adapter::start(kernel(), catalog, ledger.clone(), Mode::Enforcing).is_ok()
        };
        let started = thread::scope(|scope| {
            let other = scope.spawn(start);
            [start(), other.join().unwrap()]
        });
        assert_ne!(started[0], started[1], "round {round}");
        let adapters = [adapter(&ledger), adapter(&ledger)];
        let rulings: Vec<_> = thread::scope(|scope| {
            let deciding: Vec<_> = adapters
                .iter()
                .enumerate()
                .map(|(index, adapter)| {
                    let name = format!("reader-{index}");
                    scope.spawn(move || create(adapter, &name, &[DOCS]))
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

/// A adapter answers from the ledger as the file holds it now, also where it would not have
/// to ask the kernel.
#[test]
fn a_gate_does_not_answer_from_a_history_another_gate_moved_on() {
    let ledger = scratch_ledger("moved");
    let catalog = || catalog(CATALOG);
    let (first, ()) = Decider::create(kernel(), catalog(), ledger.clone(), |_| Ok(())).unwrap();
    let second = Decider::open(kernel(), catalog(), ledger.clone()).unwrap();
    let grant = |subject: &str, edges: &[[&str; 2]]| Grant {
        subject: subject.into(),
        expected_node: ExpectedNode::Either,
        typed_by_person: false,
        edges: edges.iter().map(|edge| edge.map(String::from)).collect(),
        basis: None,
        always_record: false,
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
            .transaction(|transaction| transaction.end_grants("default/a", &json!({})))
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
            .transaction(|transaction| transaction.end_grants("default/a", &json!({})))
            .unwrap(),
        Some(5)
    );
    assert!(matches!(
        first.decide(&writer).unwrap(),
        Ruling::Approved { revision: 6, .. }
    ));
}

/// A ledger that goes missing or is put back as it once was has forgotten grants. The adapter
/// stops deciding and never starts a second ledger.
#[test]
fn a_ledger_that_is_removed_or_replaced_is_not_recorded_to() {
    let ledger = scratch_ledger("removed");
    let adapter = adapter(&ledger);
    let decide = |name: &str, hosts: &[&str]| {
        adapter.decide("CreateSandbox", &create(name, hosts), Caller::Person)
    };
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
    assert_eq!(gone.kind(), piecemeal::ErrorKind::Ledger);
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

/// Nobody writes to a ledger while another file is put in its place, and what was written
/// before that stops it. Whoever waited then finds the new file.
#[test]
fn a_ledger_that_was_written_to_is_not_replaced() {
    let ledger = scratch_ledger("replaced");
    let adapter = adapter(&ledger);
    let make = |name: &str| {
        let made = create(name, &[DOCS]);
        adapter.decide("CreateSandbox", &made, Caller::Person)
    };
    make("a").unwrap();
    let history = || verified(&ledger).0;
    let before = history();
    make("b").unwrap();
    let error = ledger::with_lock_at_head(&ledger, &before.head, || Ok(())).unwrap_err();
    assert!(
        error.to_string().contains("written to meanwhile"),
        "{error}"
    );

    let now = history();
    let copy = ledger.with_file_name("copy.sqlite");
    thread::scope(|scope| {
        let waiting = ledger::with_lock_at_head(&ledger, &now.head, || {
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
