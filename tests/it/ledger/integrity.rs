//! A ledger that was changed is refused, by its triggers, its heads or the kernel.

use super::{chain, link};
use crate::support::command::{on_ledger, refused, status};
use crate::support::{NEXT_PLAN, PLAN, Scratch};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// Runs a statement the triggers would refuse, then puts the triggers back.
fn alter(ledger: &Path, statement: &str, parameters: &[&str]) {
    let connection = Connection::open(ledger).unwrap();
    let triggers: Vec<String> = connection
        .prepare("SELECT sql FROM sqlite_schema WHERE name LIKE 'entry_%'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(triggers.len(), 2);
    connection
        .execute_batch("DROP TRIGGER entry_update; DROP TRIGGER entry_delete;")
        .unwrap();
    connection
        .execute(statement, rusqlite::params_from_iter(parameters))
        .unwrap();
    connection.execute_batch(&triggers.join(";")).unwrap();
}

#[test]
fn plain_updates_and_deletes_are_refused() {
    let scratch = Scratch::new("fixed");
    let ledger = scratch.ledger();
    on_ledger(&["record", "-", "--create"], &ledger, PLAN);
    let connection = Connection::open(&ledger).unwrap();
    for statement in [
        "UPDATE entry SET decision = '{\"approve\":[]}' WHERE revision = 4",
        "DELETE FROM entry WHERE revision = 4",
        "UPDATE fleet SET sinks = '[]'",
        "DELETE FROM fleet",
    ] {
        assert!(connection.execute(statement, []).is_err(), "{statement}");
    }
}

#[test]
fn a_ledger_that_was_altered_is_refused() {
    let scratch = Scratch::new("altered");
    let ledger = scratch.ledger();
    on_ledger(&["record", "-", "--create"], &ledger, PLAN);

    let approve = "UPDATE entry SET decision = '{\"approve\":[]}' WHERE revision = 4";
    alter(&ledger, approve, &[]);
    for args in [
        &["status"][..],
        &["explain", "1"],
        &["check", "-"],
        &["record", "-"],
    ] {
        refused(
            &on_ledger(args, &ledger, NEXT_PLAN),
            "revision 4 does not match its recorded head",
        );
    }
    let out = scratch.file("out.pma");
    let export = on_ledger(
        &["audit", "export", "--out", out.to_str().unwrap()],
        &ledger,
        "",
    );
    refused(&export, "does not match its recorded head");
    assert!(!out.exists());

    let decision = "{\"approve\":[]}";
    let change = "{\"add\":[[\"publisher\",\"public\"]]}";
    let connection = Connection::open(&ledger).unwrap();
    let previous: String = connection
        .query_row("SELECT head FROM entry WHERE revision = 3", [], |row| {
            row.get(0)
        })
        .unwrap();
    let forged = link(&previous, [change, decision]);
    drop(connection);
    alter(
        &ledger,
        "UPDATE entry SET head = ?1 WHERE revision = 4",
        &[&forged],
    );
    refused(
        &on_ledger(&["status"], &ledger, ""),
        "revision 4 was recorded as {\"approve\":[]} and replays as {\"reject\":",
    );

    let other = scratch.file("other.sqlite");
    Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE unrelated (x)")
        .unwrap();
    refused(
        &on_ledger(&["record", "-", "--create"], &other, PLAN),
        "not a ledger",
    );
    refused(
        &on_ledger(&["status"], &scratch.file("missing.sqlite"), ""),
        "",
    );
    assert!(!scratch.file("missing.sqlite").exists());
}

#[test]
fn a_replaced_row_or_a_changed_schema_is_refused() {
    let scratch = Scratch::new("schema");
    let replaced = scratch.file("replaced.sqlite");
    on_ledger(&["record", "-", "--create"], &replaced, PLAN);
    let replace = "INSERT OR REPLACE INTO entry (revision, change, decision, head)
        SELECT revision, change, '{\"approve\":[]}', head FROM entry WHERE revision = 4";
    Connection::open(&replaced)
        .unwrap()
        .execute(replace, [])
        .unwrap();
    refused(
        &on_ledger(&["status"], &replaced, ""),
        "revision 4 does not match its recorded head",
    );

    let swallowing = scratch.file("swallowing.sqlite");
    on_ledger(&["record", "-", "--create"], &swallowing, PLAN);
    Connection::open(&swallowing)
        .unwrap()
        .execute_batch(
            "ALTER TABLE entry RENAME TO kept;
             CREATE VIEW entry AS SELECT * FROM kept;
             CREATE TRIGGER swallow INSTEAD OF INSERT ON entry BEGIN SELECT 1; END;",
        )
        .unwrap();
    refused(
        &on_ledger(&["record", "-"], &swallowing, NEXT_PLAN),
        "were changed",
    );
    refused(&on_ledger(&["status"], &swallowing, ""), "were changed");

    let unguarded = scratch.file("unguarded.sqlite");
    on_ledger(&["record", "-", "--create"], &unguarded, PLAN);
    Connection::open(&unguarded)
        .unwrap()
        .execute_batch("DROP TRIGGER entry_update")
        .unwrap();
    refused(&on_ledger(&["status"], &unguarded, ""), "were changed");

    let planted = scratch.file("planted.sqlite");
    on_ledger(&["record", "-", "--create"], &planted, PLAN);
    Connection::open(&planted)
        .unwrap()
        .execute_batch("CREATE TABLE sqliteX_stat (x)")
        .unwrap();
    refused(&on_ledger(&["status"], &planted, ""), "were changed");

    let analyzed = scratch.file("analyzed.sqlite");
    on_ledger(&["record", "-", "--create"], &analyzed, PLAN);
    let connection = Connection::open(&analyzed).unwrap();
    connection.execute_batch("ANALYZE; VACUUM;").unwrap();
    drop(connection);
    assert_eq!(status(&analyzed)["revision"], 4);
}

// A ledger or bundle is not a plan, so its names reach the kernel without a plan's checks.
// Each history here would be sent as text that reads as an innocent one.
#[test]
fn a_recorded_name_that_would_be_read_as_something_else_is_refused() {
    let scratch = Scratch::new("crafted");
    let file = scratch.file("crafted.pma");
    let entry = |change: Value, decision: Value| json!({"change": change, "decision": decision});
    for entries in [
        vec![
            entry(
                json!({"add": [["worker", "public\napprove\nremove worker public"]]}),
                json!({"approve": []}),
            ),
            entry(
                json!({"add": [["secret", "worker"]]}),
                json!({"approve": ["worker"]}),
            ),
        ],
        vec![
            entry(json!({"remove": [["w", "x"]]}), json!({"approve": []})),
            entry(
                json!({"add": [["secret", "w x"], ["w x", "public"]]}),
                json!({"approve": ["w"]}),
            ),
        ],
        vec![
            entry(
                json!({"add": [["worker", "public"]]}),
                json!({"approve": []}),
            ),
            entry(
                json!({"add": [["secret", "x"]]}),
                json!({"approve": ["x\nremove worker public\napprove"]}),
            ),
            entry(
                json!({"add": [["secret", "worker"]]}),
                json!({"approve": ["worker"]}),
            ),
        ],
        vec![entry(
            json!({"add": [["secret", "docs"], ["secret", "cache"]]}),
            json!({"approve": ["docs cache"]}),
        )],
    ] {
        let mut bundle = json!({
            "version": 1,
            "protocol": "piecemeal/1",
            "sources": ["secret"],
            "sinks": ["public"],
            "entries": entries,
        });
        let head = chain(&bundle);
        bundle["head"] = json!(head);
        fs::write(&file, bundle.to_string()).unwrap();
        let args = [
            "audit",
            "replay",
            file.to_str().unwrap(),
            "--expected-head",
            &head,
        ];
        refused(&on_ledger(&args, &file, ""), "invalid node name");
    }
}
