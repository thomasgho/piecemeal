use crate::support::command::{installed, on_ledger, refused, report, run, status, with_command};
use crate::support::{KERNEL, NEXT_PLAN, PLAN, Scratch};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn continues_a_ledger() {
    let scratch = Scratch::new("continue");
    let ledger = scratch.ledger();

    let first = on_ledger(&["record", "-", "--create", "--json"], &ledger, PLAN);
    assert_eq!(first.status.code(), Some(1));
    let first = report(&first);
    assert_eq!(first["baseline"], 0);
    assert_eq!(first["steps"].as_array().unwrap().len(), 4);

    let preview = on_ledger(&["check", "-", "--json"], &ledger, NEXT_PLAN);
    assert_eq!(preview.status.code(), Some(1));
    let preview = report(&preview);
    assert_eq!(preview["baseline"], 4);
    assert_eq!(preview["steps"][0]["decision"], "approve");
    let route = [
        "customer-data",
        "writer",
        "docs",
        "fresh-publisher",
        "public",
    ];
    assert_eq!(preview["steps"][1]["route"], json!(route));
    assert_eq!(status(&ledger)["revision"], 4);

    let second = report(&on_ledger(&["record", "-", "--json"], &ledger, NEXT_PLAN));
    assert_eq!(second["steps"], preview["steps"]);
    assert_ne!(second["head"], first["head"]);

    let state = status(&ledger);
    assert_eq!(state["revision"], 6);
    assert_eq!(state["head"], second["head"]);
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

    let rejected = report(&on_ledger(&["explain", "6", "--json"], &ledger, ""));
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
    let told = on_ledger(&["explain", "6"], &ledger, "");
    let told = String::from_utf8_lossy(&told.stdout);
    assert!(
        told.contains("Route    customer-data → writer  granted at revision 1"),
        "{told}"
    );
    assert!(
        told.contains("         docs → fresh-publisher  requested here"),
        "{told}"
    );
    assert!(report(&on_ledger(&["explain", "5", "--json"], &ledger, ""))["route_edges"].is_null());
    assert_eq!(
        rejected["change"],
        json!({"add": [["docs", "fresh-publisher"]]})
    );
    refused(&on_ledger(&["explain", "7"], &ledger, ""), "no revision 7");
}

#[test]
fn head_is_stable() {
    let scratch = Scratch::new("stable");
    let recorded = report(&on_ledger(
        &["record", "-", "--create", "--json"],
        &scratch.ledger(),
        PLAN,
    ));
    assert_eq!(
        recorded["head"],
        "f111048196a8126e955b9d750a54104ecc6317fc43379d9a353cb23dc1f6f7c7"
    );
}

#[test]
fn records_all_or_nothing() {
    let scratch = Scratch::new("atomic");
    let ledger = scratch.ledger();
    on_ledger(&["record", "-", "--create"], &ledger, PLAN);
    let before = status(&ledger);

    let other = NEXT_PLAN
        .replace("sinks: [public]", "sinks: [elsewhere]")
        .replace("nodes: [", "nodes: [public, ");
    refused(
        &on_ledger(&["record", "-"], &ledger, &other),
        "different sources or sinks",
    );
    refused(
        &on_ledger(&["record", "-"], &ledger, "version: 1"),
        "missing field",
    );

    let broken = scratch.file("broken");
    fs::create_dir_all(broken.join("bin")).unwrap();
    fs::create_dir_all(broken.join("libexec/piecemeal")).unwrap();
    let binary = broken.join("bin/piecemeal");
    let kernel = broken.join("libexec/piecemeal/kernel");
    let copied = Command::new("cp").arg(installed()).arg(&binary).status();
    assert!(copied.unwrap().success());
    let real = fs::canonicalize(KERNEL).unwrap();
    let stop_after = |lines: usize| {
        let script = format!(
            "#!/bin/sh\nfor _ in $(seq {lines}); do read -r line; echo \"$line\"; done | {}\n",
            real.display()
        );
        fs::write(&kernel, script).unwrap();
        fs::set_permissions(&kernel, fs::Permissions::from_mode(0o755)).unwrap();
    };
    // The opening, the four recorded changes and the first of two new ones.
    stop_after(8);
    refused(
        &with_command(&binary, &["record", "-"], &ledger, NEXT_PLAN),
        "the kernel stopped",
    );
    let fresh = scratch.file("fresh.sqlite");
    stop_after(5);
    refused(
        &with_command(&binary, &["record", "-", "--create"], &fresh, PLAN),
        "the kernel stopped",
    );

    assert_eq!(status(&ledger), before);
    refused(&on_ledger(&["status"], &fresh, ""), "the ledger is empty");
    assert_eq!(
        on_ledger(&["record", "-", "--create"], &fresh, PLAN)
            .status
            .code(),
        Some(1)
    );
    assert_eq!(status(&fresh)["revision"], 4);
}

#[test]
fn ledger_is_always_a_file() {
    let scratch = Scratch::new("names");
    let record = |name: &str| {
        let mut command = Command::new(installed());
        command.current_dir(scratch.file(""));
        run(
            command.args(["record", "-", "--create", "--ledger", name]),
            PLAN,
        )
    };
    refused(&record(""), "a value is required for '--ledger <FILE>'");
    for name in [":memory:", "file:fleet.sqlite?mode=memory"] {
        assert_eq!(record(name).status.code(), Some(1), "{name}");
        assert_eq!(status(&scratch.file(name))["revision"], 4, "{name}");
    }
}

#[test]
fn create_and_expected_head() {
    let scratch = Scratch::new("guard");
    let ledger = scratch.ledger();
    refused(
        &on_ledger(&["record", "-"], &ledger, PLAN),
        "pass --create to start one",
    );
    assert!(!ledger.exists());

    let first = report(&on_ledger(
        &["record", "-", "--create", "--json"],
        &ledger,
        PLAN,
    ));
    let head = first["head"].as_str().unwrap();
    refused(
        &on_ledger(&["record", "-", "--create"], &ledger, NEXT_PLAN),
        "there is a ledger here already",
    );
    let twin = NEXT_PLAN.replace("docs", "Docs");
    refused(
        &on_ledger(&["record", "-"], &ledger, &twin),
        "Docs differs only in case or punctuation from docs, which the ledger holds",
    );

    let stale = "0".repeat(64);
    for args in [
        &["status"][..],
        &["explain", "1"],
        &["check", "-"],
        &["record", "-"],
    ] {
        let expecting = |expected: &str| {
            let args = [args, &["--expected-head", expected]].concat();
            on_ledger(&args, &ledger, NEXT_PLAN)
        };
        refused(&expecting(&stale), "not the expected one");
        assert_ne!(expecting(head).status.code(), Some(2), "{args:?}");
    }
    assert_eq!(status(&ledger)["revision"], 6);
    refused(
        &on_ledger(
            &["record", "-", "--expected-head", head],
            &ledger,
            NEXT_PLAN,
        ),
        "not the expected one",
    );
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
    on_ledger(&["record", "-", "--create"], &ledger, plan);
    let explained = report(&on_ledger(&["explain", "6", "--json"], &ledger, ""));
    let revisions: Vec<_> = (explained["route_edges"].as_array().unwrap().iter())
        .map(|step| step["granted_at"].as_u64().unwrap())
        .collect();
    assert_eq!(revisions, [5, 3, 6]);
}
