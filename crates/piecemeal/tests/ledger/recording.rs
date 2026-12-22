use crate::support::command::{on_ledger, refused, report, status, write_script};
use crate::support::plans::{check, fails, record, record_with, rejects, start, start_with};
use crate::support::{KERNEL, NEXT_PLAN, PLAN, Scratch, kernel, strings};
use piecemeal::{Decision, Kernel};
use serde_json::{Value, json};
use std::fs;

#[test]
fn continues_a_ledger() {
    let scratch = Scratch::new("continue");
    let ledger = scratch.ledger();

    let first = start(&ledger, PLAN).unwrap();
    assert!(rejects(&first));
    assert_eq!((first.baseline, first.decisions.len()), (0, 4));

    let preview = check(Some(&ledger), NEXT_PLAN).unwrap();
    assert_eq!(preview.baseline, 4);
    let route = [
        "customer-data",
        "writer",
        "docs",
        "fresh-publisher",
        "public",
    ];
    assert_eq!(
        preview.decisions,
        [
            Decision::Approve(Vec::new()),
            Decision::Reject(strings(&route))
        ]
    );
    assert_eq!(status(&ledger)["revision"], 4);

    let second = record(&ledger, NEXT_PLAN).unwrap();
    assert_eq!(second.decisions, preview.decisions);
    assert_ne!(second.head, first.head);

    let state = status(&ledger);
    assert_eq!(state["revision"], 6);
    assert_eq!(state["head"], second.head);
    let sorted = |list: &Value| {
        let mut items = list.as_array().unwrap().clone();
        items.sort_by_key(Value::to_string);
        items
    };
    assert_eq!(
        sorted(&state["exposed"]),
        sorted(&json!(["customer-data", "docs", "publisher", "writer"]))
    );
    assert_eq!(
        sorted(&state["grants"]),
        sorted(&json!([
            ["approved-export", "fresh-publisher"],
            ["docs", "publisher"],
            ["fresh-publisher", "public"],
            ["writer", "docs"]
        ]))
    );

    let rejected = report(&on_ledger(&["explain", "6", "--json"], &ledger));
    assert_eq!(rejected["decision"], "reject");
    let came_from =
        |from: &str, to: &str, revision: usize| json!({"edge": [from, to], "granted_at": revision});
    assert_eq!(
        rejected["route_edges"],
        json!([
            came_from("customer-data", "writer", 1),
            came_from("writer", "docs", 3),
            came_from("docs", "fresh-publisher", 6),
            came_from("fresh-publisher", "public", 5),
        ])
    );
    let told = on_ledger(&["explain", "6"], &ledger);
    let told = String::from_utf8_lossy(&told.stdout);
    assert!(
        told.contains("Route    customer-data → writer  granted at revision 1"),
        "{told}"
    );
    assert!(
        told.contains("         docs → fresh-publisher  requested here"),
        "{told}"
    );
    assert!(report(&on_ledger(&["explain", "5", "--json"], &ledger))["route_edges"].is_null());
    assert_eq!(
        rejected["change"],
        json!({"add": [["docs", "fresh-publisher"]]})
    );
    refused(&on_ledger(&["explain", "7"], &ledger), "no revision 7");
}

#[test]
fn head_is_stable() {
    let scratch = Scratch::new("stable");
    assert_eq!(
        start(&scratch.ledger(), PLAN).unwrap().head,
        "f111048196a8126e955b9d750a54104ecc6317fc43379d9a353cb23dc1f6f7c7"
    );
}

#[test]
fn records_all_or_nothing() {
    let scratch = Scratch::new("atomic");
    let ledger = scratch.ledger();
    start(&ledger, PLAN).unwrap();
    let before = status(&ledger);

    let other = NEXT_PLAN
        .replace("sinks: [public]", "sinks: [elsewhere]")
        .replace("nodes: [", "nodes: [public, ");
    fails(record(&ledger, &other), "different sources or sinks");
    fails(record(&ledger, "version: 1"), "missing field");

    let script = scratch.file("kernel");
    let real = fs::canonicalize(KERNEL).unwrap();
    let stopping_after = |lines: usize| {
        let body = format!(
            "for _ in $(seq {lines}); do read -r line; echo \"$line\"; done | {}\n",
            real.display()
        );
        write_script(&script, &body);
        Kernel::at_path(script.clone())
    };
    // The opening, the four recorded changes and the first of two new ones.
    let stopping = stopping_after(8);
    fails(
        record_with(&stopping, &ledger, NEXT_PLAN, None),
        "the kernel stopped",
    );
    let fresh = scratch.ledger_in("fresh");
    fails(
        start_with(&stopping_after(5), &fresh, PLAN),
        "the kernel stopped",
    );

    assert_eq!(status(&ledger), before);
    refused(&on_ledger(&["status"], &fresh), "the ledger is empty");
    assert!(rejects(&start(&fresh, PLAN).unwrap()));
    assert_eq!(status(&fresh)["revision"], 4);
}

#[test]
fn create_and_expected_head() {
    let scratch = Scratch::new("guard");
    let ledger = scratch.ledger();
    fails(record(&ledger, PLAN), "there is no ledger here");
    assert!(!ledger.exists());

    let head = start(&ledger, PLAN).unwrap().head;
    fails(start(&ledger, NEXT_PLAN), "there is a ledger here already");
    let twin = NEXT_PLAN.replace("docs", "Docs");
    fails(
        record(&ledger, &twin),
        "Docs differs only in case or punctuation from docs, which the ledger holds",
    );

    let expecting = |head: &str| record_with(&kernel(), &ledger, NEXT_PLAN, Some(head));
    fails(expecting(&"0".repeat(64)), "not the expected one");
    expecting(&head).unwrap();
    assert_eq!(status(&ledger)["revision"], 6);
    fails(expecting(&head), "not the expected one");
    assert_eq!(status(&ledger)["revision"], 6);
}

#[test]
fn explains_route_origins() {
    let scratch = Scratch::new("stood");
    let ledger = scratch.ledger();
    let plan = "version: 1
sources: [data]
sinks: [public]
nodes: [writer, docs]
steps:
  - add: [[writer, docs]]
  - remove: [[writer, docs]]
  - add: [[writer, docs]]
  - add: [[writer, docs]]
  - add: [[data, writer]]
  - add: [[docs, public]]
";
    start(&ledger, plan).unwrap();
    let explained = report(&on_ledger(&["explain", "6", "--json"], &ledger));
    let revisions: Vec<_> = (explained["route_edges"].as_array().unwrap().iter())
        .map(|step| step["granted_at"].as_u64().unwrap())
        .collect();
    assert_eq!(revisions, [5, 3, 6]);
}
