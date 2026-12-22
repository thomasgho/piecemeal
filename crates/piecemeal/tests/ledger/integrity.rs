use crate::support::command::{on_ledger, refused, status};
use crate::support::{CATALOG_PATH, NEXT_PLAN, PLAN, Scratch, top};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

struct Forgery {
    connection: Connection,
}

/// Someone who can write the file, and knows how the entries are chained.
impl Forgery {
    fn of(ledger: &Path) -> Self {
        let connection = Connection::open(ledger).unwrap();
        connection
            .execute_batch(
                "DROP TRIGGER entry_update; DROP TRIGGER entry_delete;
                 DROP TRIGGER fleet_update; DROP TRIGGER fleet_delete;",
            )
            .unwrap();
        Self { connection }
    }

    fn set(&self, statement: &str, values: &[&str]) -> &Self {
        let values = rusqlite::params_from_iter(values);
        assert_eq!(self.connection.execute(statement, values).unwrap(), 1);
        self
    }

    fn chain_again(&self) {
        let fleet: (String, String, String, Option<String>) = self
            .connection
            .query_row(
                "SELECT protocol, sources, sinks, catalog FROM fleet",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        let mut head = link(&fleet.0, [&fleet.1, &fleet.2]);
        if let Some(catalog) = fleet.3 {
            head = link(&head, ["catalog", &catalog]);
        }
        let entries: Vec<(i64, String, String, Option<String>)> = self
            .connection
            .prepare("SELECT revision, change, decision, basis FROM entry ORDER BY revision")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (revision, change, decision, basis) in entries {
            head = link(&head, [&change, &decision]);
            if let Some(basis) = basis {
                head = link(&head, ["basis", &basis]);
            }
            let update = "UPDATE entry SET head = ?1 WHERE revision = ?2";
            self.connection.execute(update, (&head, revision)).unwrap();
        }
    }
}

fn link(previous: &str, parts: [&str; 2]) -> String {
    let mut digest = Sha256::new();
    for part in [previous, parts[0], parts[1]] {
        digest.update(part.as_bytes());
        digest.update(b"\n");
    }
    let bytes = digest.finalize();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn recorded(scratch: &Scratch, name: &str) -> PathBuf {
    let ledger = scratch.file(name);
    on_ledger(&["record", "-", "--create"], &ledger, PLAN);
    ledger
}

#[test]
fn triggers_block_changes() {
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

const FORGE: &str = "UPDATE entry SET decision = ?1 WHERE revision = 4";
const APPROVE: &str = r#"{"approve":[]}"#;

#[test]
fn detects_altered_entry() {
    let scratch = Scratch::new("altered");
    let ledger = recorded(&scratch, "altered.sqlite");
    let head = status(&ledger)["head"].as_str().unwrap().to_string();
    let forgery = Forgery::of(&ledger);
    forgery.set(FORGE, &[APPROVE]);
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
    forgery.chain_again();
    refused(
        &on_ledger(&["status"], &ledger, ""),
        "revision 4 was recorded as {\"approve\":[]} and replays as {\"reject\":",
    );

    forgery.set("DELETE FROM entry WHERE revision = 4", &[]);
    assert_eq!(status(&ledger)["revision"], 3);
    refused(
        &on_ledger(&["status", "--expected-head", &head], &ledger, ""),
        "not the expected one",
    );
}

const WRITER: [&str; 8] = [
    "record",
    "--create",
    "--new-sandbox",
    "writer",
    "--policy",
    top!("examples/writer-policy.yaml"),
    "--catalog",
    CATALOG_PATH,
];

#[test]
fn chains_catalog_and_basis() {
    let scratch = Scratch::new("chained");
    for (index, (statement, values)) in [
        (
            "UPDATE entry SET basis = replace(basis, 'customers.internal.test', ?1)",
            &["example.com"][..],
        ),
        ("UPDATE entry SET basis = NULL", &[]),
        ("UPDATE fleet SET catalog = NULL", &[]),
        (
            "UPDATE fleet SET catalog = replace(catalog, 'docs.internal.test', ?1)",
            &["example.com"],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let ledger = scratch.file(&format!("{index}.sqlite"));
        assert!(on_ledger(&WRITER, &ledger, "").status.success());
        Forgery::of(&ledger).set(statement, values);
        refused(
            &on_ledger(&["status"], &ledger, ""),
            "revision 1 does not match its recorded head",
        );
    }
}

#[test]
fn keeps_the_catalogs_sources_and_sinks() {
    let scratch = Scratch::new("fleet");
    for column in ["sources", "sinks"] {
        let ledger = scratch.file(&format!("{column}.sqlite"));
        assert!(on_ledger(&WRITER, &ledger, "").status.success());
        let statement =
            format!("UPDATE fleet SET {column} = json_insert({column}, '$[#]', 'other')");
        Forgery::of(&ledger).set(&statement, &[]).chain_again();
        refused(
            &on_ledger(&["status"], &ledger, ""),
            "the ledger's sources and sinks are not its catalog's",
        );
    }
}

#[test]
fn detects_replaced_rows() {
    let scratch = Scratch::new("schema");
    let replaced = recorded(&scratch, "replaced.sqlite");
    let replace = "INSERT OR REPLACE INTO entry (revision, change, decision, head)
        SELECT revision, change, '{\"approve\":[]}', head FROM entry WHERE revision = 4";
    let connection = Connection::open(&replaced).unwrap();
    connection.execute(replace, []).unwrap();
    refused(
        &on_ledger(&["status"], &replaced, ""),
        "revision 4 does not match its recorded head",
    );

    let swallowing = recorded(&scratch, "swallowing.sqlite");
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
        "the entry was not stored",
    );
    assert_eq!(status(&swallowing)["revision"], 4);

    let analyzed = recorded(&scratch, "analyzed.sqlite");
    let connection = Connection::open(&analyzed).unwrap();
    connection.execute_batch("ANALYZE; VACUUM;").unwrap();
    assert_eq!(status(&analyzed)["revision"], 4);
}

#[test]
fn rejects_other_files() {
    let scratch = Scratch::new("other");
    let other = scratch.file("other.sqlite");
    let connection = Connection::open(&other).unwrap();
    connection
        .execute_batch("CREATE TABLE unrelated (x)")
        .unwrap();
    let start = on_ledger(&["record", "-", "--create"], &other, PLAN);
    refused(&start, "not a ledger");
    let missing = scratch.file("missing.sqlite");
    refused(&on_ledger(&["status"], &missing, ""), "there is no ledger");
    assert!(!missing.exists());

    let later = recorded(&scratch, "later.sqlite");
    let connection = Connection::open(&later).unwrap();
    connection.pragma_update(None, "user_version", 2).unwrap();
    refused(
        &on_ledger(&["status"], &later, ""),
        "a ledger of format 2, and this version of piecemeal reads format 1 only",
    );

    let foreign = recorded(&scratch, "foreign.sqlite");
    let forgery = Forgery::of(&foreign);
    forgery.set("UPDATE fleet SET protocol = 'piecemeal/2'", &[]);
    forgery.chain_again();
    refused(
        &on_ledger(&["status"], &foreign, ""),
        "written for piecemeal/2",
    );
}

#[test]
fn rejects_injected_names() {
    let scratch = Scratch::new("crafted");
    for (index, (change, decision)) in [
        (
            r#"{"add":[["docs","public\nremove docs public"]]}"#,
            r#"{"approve":[]}"#,
        ),
        (r#"{"remove":[["docs","a b"]]}"#, r#"{"approve":[]}"#),
        (r#"{"add":[["docs",""]]}"#, r#"{"approve":[]}"#),
        (r#"{"add":[["docs","café"]]}"#, r#"{"approve":[]}"#),
    ]
    .into_iter()
    .enumerate()
    {
        let ledger = recorded(&scratch, &format!("{index}.sqlite"));
        let forgery = Forgery::of(&ledger);
        let statement = "UPDATE entry SET change = ?1, decision = ?2 WHERE revision = 4";
        forgery.set(statement, &[change, decision]).chain_again();
        refused(&on_ledger(&["status"], &ledger, ""), "invalid node name");
    }
    let ledger = recorded(&scratch, "decision.sqlite");
    let forgery = Forgery::of(&ledger);
    let forged = r#"{"approve":["docs publisher"]}"#;
    let statement = "UPDATE entry SET decision = ?1 WHERE revision = 3";
    forgery.set(statement, &[forged]).chain_again();
    refused(
        &on_ledger(&["status"], &ledger, ""),
        "revision 3 was recorded as",
    );
}
