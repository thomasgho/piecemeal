mod common;

use common::run;
use piecemeal::Kernel;
use piecemeal::catalog::Catalog;
use piecemeal::openshell::{Adapter, Mode};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const RELEASE: &str = include_str!("../examples/release/plan.yaml");
const NEXT: &str = "version: 1
sources: [customer-data]
sinks: [public]
nodes: [docs, approved-export, fresh-publisher]
steps:
  - add: [[approved-export, fresh-publisher], [fresh-publisher, public]]
  - add: [[docs, fresh-publisher]]
";

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("piecemeal-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn ledger(&self) -> PathBuf {
        self.file("fleet.sqlite")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn piecemeal(binary: &Path, args: &[&str], ledger: &Path, input: &str) -> Output {
    let mut command = Command::new(binary);
    command.args(args);
    if args.first() != Some(&"audit") || args.get(1) == Some(&"export") {
        command.arg("--ledger").arg(ledger);
    }
    run(&mut command, input)
}

fn installed() -> PathBuf {
    fs::canonicalize("dist/bin/piecemeal").unwrap()
}

fn cli(args: &[&str], ledger: &Path, input: &str) -> Output {
    piecemeal(&installed(), args, ledger, input)
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
}

fn status(ledger: &Path) -> Value {
    let output = cli(&["status", "--json"], ledger, "");
    assert_eq!(output.status.code(), Some(0));
    report(&output)
}

fn refused(output: &Output, reason: &str) {
    let message = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{message}");
    assert!(output.stdout.is_empty());
    assert!(message.contains(reason), "{message}");
}

fn link(previous: &str, parts: [&str; 2]) -> String {
    let mut digest = Sha256::new();
    for part in [previous, parts[0], parts[1]] {
        digest.update(part.as_bytes());
        digest.update(b"\n");
    }
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn chain(bundle: &Value) -> String {
    let compact = |value: &Value| value.to_string();
    let mut head = link(
        bundle["protocol"].as_str().unwrap(),
        [&compact(&bundle["sources"]), &compact(&bundle["sinks"])],
    );
    for entry in bundle["entries"].as_array().unwrap() {
        head = link(
            &head,
            [&compact(&entry["change"]), &compact(&entry["decision"])],
        );
    }
    head
}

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
fn recording_continues_where_the_ledger_stopped() {
    let scratch = Scratch::new("continue");
    let ledger = scratch.ledger();

    let first = cli(&["record", "-", "--create", "--json"], &ledger, RELEASE);
    assert_eq!(first.status.code(), Some(1));
    let first = report(&first);
    assert_eq!(first["baseline"], 0);
    assert_eq!(first["steps"].as_array().unwrap().len(), 4);

    let preview = cli(&["check", "-", "--json"], &ledger, NEXT);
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
    assert_eq!(preview["steps"][1]["witness"], json!(route));
    assert_eq!(status(&ledger)["revision"], 4);

    let second = report(&cli(&["record", "-", "--json"], &ledger, NEXT));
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

    let rejected = report(&cli(&["explain", "6", "--json"], &ledger, ""));
    assert_eq!(rejected["decision"], "reject");
    // The route is followed through the history: the writer's access to the secret was
    // ended since, and the last step was granted after it.
    let came_from =
        |from: &str, to: &str, revision: usize| json!({"edge": [from, to], "revision": revision});
    assert_eq!(
        rejected["route"],
        json!([
            came_from("customer-data", "writer", 1),
            came_from("writer", "docs", 3),
            came_from("docs", "fresh-publisher", 6),
            came_from("fresh-publisher", "public", 5),
        ])
    );
    let told = cli(&["explain", "6"], &ledger, "");
    let told = String::from_utf8_lossy(&told.stdout);
    assert!(
        told.contains("Route    customer-data → writer  granted at revision 1"),
        "{told}"
    );
    assert!(
        told.contains("         docs → fresh-publisher  asked for here"),
        "{told}"
    );
    assert!(report(&cli(&["explain", "5", "--json"], &ledger, ""))["route"].is_null());
    assert_eq!(
        rejected["change"],
        json!({"add": [["docs", "fresh-publisher"]]})
    );
    refused(&cli(&["explain", "7"], &ledger, ""), "no revision 7");
}

#[test]
fn the_head_of_a_known_history_is_stable() {
    let scratch = Scratch::new("stable");
    let recorded = report(&cli(
        &["record", "-", "--create", "--json"],
        &scratch.ledger(),
        RELEASE,
    ));
    assert_eq!(
        recorded["head"],
        "f111048196a8126e955b9d750a54104ecc6317fc43379d9a353cb23dc1f6f7c7"
    );
}

#[test]
fn nothing_is_recorded_unless_every_step_is_decided() {
    let scratch = Scratch::new("atomic");
    let ledger = scratch.ledger();
    cli(&["record", "-", "--create"], &ledger, RELEASE);
    let before = status(&ledger);

    let other = NEXT
        .replace("sinks: [public]", "sinks: [elsewhere]")
        .replace("nodes: [", "nodes: [public, ");
    refused(
        &cli(&["record", "-"], &ledger, &other),
        "different sources or sinks",
    );
    refused(
        &cli(&["record", "-"], &ledger, "version: 1"),
        "missing field",
    );

    let broken = scratch.file("broken");
    fs::create_dir_all(broken.join("bin")).unwrap();
    fs::create_dir_all(broken.join("libexec/piecemeal")).unwrap();
    // Other commands write the two programs. Written from here, a file could still be
    // open for writing in a child another test starts just then, and could not be run.
    let binary = broken.join("bin/piecemeal");
    let kernel = broken.join("libexec/piecemeal/kernel");
    let copied = Command::new("cp").arg(installed()).arg(&binary).status();
    assert!(copied.unwrap().success());
    let script = "printf '#!/bin/sh\\nexit 1\\n' > \"$1\" && chmod 755 \"$1\"";
    let written = Command::new("sh")
        .args(["-c", script, "sh"])
        .arg(&kernel)
        .status();
    assert!(written.unwrap().success());
    refused(
        &piecemeal(&binary, &["record", "-"], &ledger, NEXT),
        "is not the kernel this command was built with",
    );
    let fresh = scratch.file("fresh.sqlite");
    refused(
        &piecemeal(&binary, &["record", "-", "--create"], &fresh, RELEASE),
        "is not the kernel this command was built with",
    );

    assert_eq!(status(&ledger), before);
    // The file that was made for the ledger stays, since removing it could remove a ledger
    // another process started in it meanwhile. It holds none and can still be started.
    refused(&cli(&["status"], &fresh, ""), "the ledger is empty");
    assert_eq!(
        cli(&["record", "-", "--create"], &fresh, RELEASE)
            .status
            .code(),
        Some(1)
    );
    assert_eq!(status(&fresh)["revision"], 4);
}

#[test]
fn plain_updates_and_deletes_are_refused() {
    let scratch = Scratch::new("fixed");
    let ledger = scratch.ledger();
    cli(&["record", "-", "--create"], &ledger, RELEASE);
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
    cli(&["record", "-", "--create"], &ledger, RELEASE);

    let approve = "UPDATE entry SET decision = '{\"approve\":[]}' WHERE revision = 4";
    alter(&ledger, approve, &[]);
    for args in [
        &["status"][..],
        &["explain", "1"],
        &["check", "-"],
        &["record", "-"],
    ] {
        refused(
            &cli(args, &ledger, NEXT),
            "revision 4 does not match its recorded head",
        );
    }
    let out = scratch.file("out.pma");
    let export = cli(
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
        &cli(&["status"], &ledger, ""),
        "revision 4 was recorded as {\"approve\":[]} and replays as {\"reject\":",
    );

    let other = scratch.file("other.sqlite");
    Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE unrelated (x)")
        .unwrap();
    refused(
        &cli(&["record", "-", "--create"], &other, RELEASE),
        "not a ledger",
    );
    refused(&cli(&["status"], &scratch.file("missing.sqlite"), ""), "");
    assert!(!scratch.file("missing.sqlite").exists());
}

#[test]
fn a_replaced_row_or_a_changed_schema_is_refused() {
    let scratch = Scratch::new("schema");
    let replaced = scratch.file("replaced.sqlite");
    cli(&["record", "-", "--create"], &replaced, RELEASE);
    let replace = "INSERT OR REPLACE INTO entry (revision, change, decision, head)
        SELECT revision, change, '{\"approve\":[]}', head FROM entry WHERE revision = 4";
    Connection::open(&replaced)
        .unwrap()
        .execute(replace, [])
        .unwrap();
    refused(
        &cli(&["status"], &replaced, ""),
        "revision 4 does not match its recorded head",
    );

    let swallowing = scratch.file("swallowing.sqlite");
    cli(&["record", "-", "--create"], &swallowing, RELEASE);
    Connection::open(&swallowing)
        .unwrap()
        .execute_batch(
            "ALTER TABLE entry RENAME TO kept;
             CREATE VIEW entry AS SELECT * FROM kept;
             CREATE TRIGGER swallow INSTEAD OF INSERT ON entry BEGIN SELECT 1; END;",
        )
        .unwrap();
    refused(&cli(&["record", "-"], &swallowing, NEXT), "were changed");
    refused(&cli(&["status"], &swallowing, ""), "were changed");

    let unguarded = scratch.file("unguarded.sqlite");
    cli(&["record", "-", "--create"], &unguarded, RELEASE);
    Connection::open(&unguarded)
        .unwrap()
        .execute_batch("DROP TRIGGER entry_update")
        .unwrap();
    refused(&cli(&["status"], &unguarded, ""), "were changed");

    let planted = scratch.file("planted.sqlite");
    cli(&["record", "-", "--create"], &planted, RELEASE);
    Connection::open(&planted)
        .unwrap()
        .execute_batch("CREATE TABLE sqliteX_stat (x)")
        .unwrap();
    refused(&cli(&["status"], &planted, ""), "were changed");

    let analyzed = scratch.file("analyzed.sqlite");
    cli(&["record", "-", "--create"], &analyzed, RELEASE);
    let connection = Connection::open(&analyzed).unwrap();
    connection.execute_batch("ANALYZE; VACUUM;").unwrap();
    drop(connection);
    assert_eq!(status(&analyzed)["revision"], 4);
}

#[test]
fn a_ledger_is_always_a_file_with_the_name_given() {
    let scratch = Scratch::new("names");
    let record = |name: &str| {
        let mut command = Command::new(installed());
        command.current_dir(&scratch.0);
        run(
            command.args(["record", "-", "--create", "--ledger", name]),
            RELEASE,
        )
    };
    refused(&record(""), "the ledger needs a file name");
    for name in [":memory:", "file:fleet.sqlite?mode=memory"] {
        assert_eq!(record(name).status.code(), Some(1), "{name}");
        assert_eq!(status(&scratch.file(name))["revision"], 4, "{name}");
    }
}

#[test]
fn a_ledger_starts_only_when_asked_and_keeps_an_expected_head() {
    let scratch = Scratch::new("guard");
    let ledger = scratch.ledger();
    refused(
        &cli(&["record", "-"], &ledger, RELEASE),
        "pass --create to start one",
    );
    assert!(!ledger.exists());

    let first = report(&cli(
        &["record", "-", "--create", "--json"],
        &ledger,
        RELEASE,
    ));
    let head = first["head"].as_str().unwrap();
    refused(
        &cli(&["record", "-", "--create"], &ledger, NEXT),
        "the ledger already exists",
    );
    let twin = NEXT.replace("docs", "Docs");
    refused(
        &cli(&["record", "-"], &ledger, &twin),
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
            cli(&args, &ledger, NEXT)
        };
        refused(&expecting(&stale), "not the expected one");
        assert_ne!(expecting(head).status.code(), Some(2), "{args:?}");
    }
    assert_eq!(status(&ledger)["revision"], 6);
    refused(
        &cli(&["record", "-", "--expected-head", head], &ledger, NEXT),
        "not the expected one",
    );
    assert_eq!(status(&ledger)["revision"], 6);
}

#[test]
fn an_exported_history_verifies_only_against_its_own_head() {
    let scratch = Scratch::new("audit");
    let ledger = scratch.ledger();
    cli(&["record", "-", "--create"], &ledger, RELEASE);
    let head = status(&ledger)["head"].as_str().unwrap().to_string();
    let out = scratch.file("fleet.pma");
    let path = out.to_str().unwrap();

    let export = cli(&["audit", "export", "--out", path], &ledger, "");
    assert_eq!(export.status.code(), Some(0));
    for private in [&ledger, &out] {
        let mode =
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(private).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600, "{}", private.display());
    }
    assert!(String::from_utf8_lossy(&export.stdout).contains(&head));
    let again = cli(&["audit", "export", "--out", path], &ledger, "");
    refused(&again, "exists");

    let replay = |file: &Path, expected: &str| {
        let args = [
            "audit",
            "replay",
            file.to_str().unwrap(),
            "--expected-head",
            expected,
        ];
        cli(&args, &ledger, "")
    };
    let verified = replay(&out, &head);
    assert_eq!(verified.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&verified.stdout).contains("Verified 4 decisions"));
    assert_eq!(replay(&out, &"0".repeat(64)).status.code(), Some(1));

    let bundle: Value = serde_json::from_slice(&fs::read(&out).unwrap()).unwrap();
    assert_eq!(chain(&bundle), head);
    let altered = scratch.file("altered.pma");
    let mismatch = |bundle: &Value, expected: &str, reason: &str| {
        fs::write(&altered, bundle.to_string()).unwrap();
        let output = replay(&altered, expected);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(output.stdout.is_empty());
        assert!(message.contains(reason), "{message}");
    };

    let mut approved = bundle.clone();
    approved["entries"][3]["decision"] = json!({"approve": []});
    mismatch(&approved, &head, "the entries chain to head");
    let forged = chain(&approved);
    approved["head"] = json!(forged);
    mismatch(&approved, &forged, "revision 4 was recorded as");
    mismatch(&approved, &head, "the bundle has head");

    let mut shorter = bundle.clone();
    shorter["entries"].as_array_mut().unwrap().pop();
    mismatch(&shorter, &head, "the entries chain to head");

    let mut later = bundle.clone();
    later["version"] = json!(2);
    mismatch(&later, &head, "unsupported format 2");

    fs::write(&altered, "not a bundle").unwrap();
    refused(&replay(&altered, &head), "expected");
}

#[test]
fn a_policy_is_decided_against_what_earlier_policies_were_granted() {
    let scratch = Scratch::new("policies");
    let ledger = scratch.ledger();
    let example = |name: &str| format!("examples/release/{name}");
    let (writer, publisher) = (example("writer.yaml"), example("publisher.yaml"));
    let catalog = example("piecemeal.yaml");
    let decide = |command: &str, sandbox: [&str; 2], policy: &str, more: &[&str]| {
        let mut args = vec![command, sandbox[0], sandbox[1], "--policy", policy];
        if !more.contains(&"--catalog") {
            args.extend(["--catalog", &catalog]);
        }
        args.extend(more);
        args.push("--json");
        cli(&args, &ledger, "")
    };
    let new = |name| ["--new-sandbox", name];
    let known = |name| ["--sandbox", name];

    let first = decide("record", new("writer"), &writer, &["--create"]);
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(
        report(&first)["steps"],
        json!([{"decision": "approve", "newly_exposed": ["writer", "docs"]}])
    );

    for command in ["check", "record"] {
        let output = decide(command, new("publisher"), &publisher, &[]);
        assert_eq!(output.status.code(), Some(1), "{command}");
        let route = [
            "customer-data",
            "writer",
            "docs",
            "publisher",
            "release-collector",
        ];
        assert_eq!(report(&output)["steps"][0]["witness"], json!(route));
    }
    let widened = decide("check", known("writer"), &publisher, &[]);
    assert_eq!(widened.status.code(), Some(1));
    assert_eq!(
        report(&widened)["steps"][0]["witness"],
        json!(["customer-data", "writer", "release-collector"])
    );

    // A sandbox is the node it was when first approved. One that was rejected never began.
    refused(
        &decide("check", known("writr"), &publisher, &[]),
        "writr is not in the ledger, so it is new",
    );
    refused(
        &decide("check", known("publisher"), &publisher, &[]),
        "publisher is not in the ledger",
    );
    refused(
        &decide("check", new("writer"), &publisher, &[]),
        "writer is already in the ledger, so it is not new",
    );
    refused(
        &decide("check", new("Writer"), &publisher, &[]),
        "Writer differs only in case or punctuation from writer",
    );

    let file = |name: &str, text: &str| {
        let file = scratch.file(name);
        fs::write(&file, text).unwrap();
        file.to_str().unwrap().to_string()
    };
    // What a destination is must not change under a history that was decided with it.
    let listed = fs::read_to_string(&catalog).unwrap();
    let trusting = listed
        .replace(
            "stores:\n  docs:\n    kind: git\n    endpoint: https://docs.internal.test:443\n",
            "",
        )
        .replace("trusted:", "trusted:\n  - https://docs.internal.test:443");
    assert_ne!(trusting, listed);
    let trusting = file("trusting.yaml", &trusting);
    refused(
        &decide(
            "check",
            new("publisher"),
            &publisher,
            &["--catalog", &trusting],
        ),
        "the ledger was started with another catalog",
    );
    refused(
        &cli(&["check", "-"], &ledger, RELEASE),
        "started with a catalog and continues from policies",
    );
    let plain = scratch.file("plain.sqlite");
    cli(&["record", "-", "--create"], &plain, RELEASE);
    let mismatched = [
        "check",
        "--new-sandbox",
        "probe",
        "--policy",
        &writer,
        "--catalog",
        &catalog,
    ];
    refused(
        &cli(&mismatched, &plain, ""),
        "the ledger was started without a catalog",
    );

    let unlisted = file(
        "unlisted.yaml",
        "version: 1\nnetwork_policies: {r: {endpoints: [{host: 10.0.5.20, port: 443}]}}\n",
    );
    for command in ["check", "record"] {
        let output = decide(command, new("probe"), &unlisted, &[]);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(3), "{message}");
        assert!(output.stdout.is_empty());
        assert!(
            message.starts_with("piecemeal: unresolved: ")
                && message.contains("10.0.5.20 is or could match an address"),
            "{message}"
        );
    }

    // A policy that reaches nothing is still held to the ledger it names.
    let idle = file("idle.yaml", "version: 1\n");
    let nothing = decide("record", new("idle"), &idle, &[]);
    assert_eq!(nothing.status.code(), Some(0));
    let head = status(&ledger)["head"].clone();
    assert_eq!(
        (
            &report(&nothing)["steps"],
            &report(&nothing)["baseline"],
            &report(&nothing)["head"]
        ),
        (&json!([]), &json!(2), &head)
    );
    refused(
        &decide("record", known("ghost"), &idle, &[]),
        "ghost is not in the ledger",
    );
    refused(
        &decide(
            "check",
            new("idle"),
            &idle,
            &["--expected-head", &"0".repeat(64)],
        ),
        "not the expected one",
    );
    refused(
        &decide("check", new("idle"), &idle, &["--catalog", &trusting]),
        "another catalog",
    );
    let absent = scratch.file("absent.sqlite");
    let start = [
        "record",
        "--new-sandbox",
        "idle",
        "--policy",
        &idle,
        "--catalog",
        &catalog,
        "--create",
    ];
    refused(
        &cli(&start, &absent, ""),
        "reaches nothing, so no ledger is started",
    );
    assert!(!absent.exists());

    refused(
        &decide("check", new("docs"), &writer, &[]),
        "docs is too close to docs, which the catalog names",
    );
    refused(
        &decide(
            "check",
            new("probe"),
            &file("bad.yaml", "version: 1\nextra: 1\n"),
            &[],
        ),
        "unknown field",
    );
    let alone = Command::new(installed())
        .args([
            "check",
            "--sandbox",
            "writer",
            "--policy",
            &writer,
            "--catalog",
            &catalog,
        ])
        .output()
        .unwrap();
    refused(&alone, "writer is not known without a ledger");
    assert_eq!(status(&ledger)["revision"], 2);

    // The history is chained to the catalog it was decided with.
    let exported = scratch.file("policies.pma");
    let out = exported.to_str().unwrap();
    assert!(
        cli(&["audit", "export", "--out", out], &ledger, "")
            .status
            .success()
    );
    let head = status(&ledger)["head"].as_str().unwrap().to_string();
    let replay = |file: &Path| {
        cli(
            &[
                "audit",
                "replay",
                file.to_str().unwrap(),
                "--expected-head",
                &head,
            ],
            &ledger,
            "",
        )
    };
    assert!(replay(&exported).status.success());
    let bundle: Value = serde_json::from_slice(&fs::read(&exported).unwrap()).unwrap();
    assert!(bundle["catalog"].is_string());
    // The history can be decided again under another catalog, into a ledger of its own.
    let rebased = scratch.file("rebased.sqlite");
    let rebase = |ledger: &Path, catalog: &str, out: &Path| {
        let out = out.to_str().unwrap();
        cli(&["rebase", "--catalog", catalog, "--out", out], ledger, "")
    };
    let again = rebase(&ledger, &catalog, &rebased);
    let said = String::from_utf8_lossy(&again.stdout);
    assert!(again.status.success());
    assert!(said.contains("Decided 1 entries again"), "{said}");
    assert!(
        said.contains("1 that were rejected never took effect"),
        "{said}"
    );
    // The second says which ledger it was made from.
    assert_eq!(status(&rebased)["revision"], 2);
    refused(
        &rebase(&ledger, &catalog, &rebased),
        "there is a ledger here already",
    );
    refused(
        &rebase(&plain, &catalog, &scratch.file("never.sqlite")),
        "this ledger was not started with a catalog",
    );
    assert!(!scratch.file("never.sqlite").exists());

    // So is what each entry was decided from.
    let basis = &bundle["entries"][0]["basis"];
    assert_eq!(basis["node"], "writer");
    assert_eq!(basis["endpoints"][0]["host"], "customers.internal.test");
    let mut forged = bundle.clone();
    forged["entries"][0]["basis"]["endpoints"][0]["host"] = json!("example.com");
    let mut dropped = bundle.clone();
    dropped["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("basis");
    for other in [forged, dropped] {
        let altered = scratch.file("altered.pma");
        fs::write(&altered, other.to_string()).unwrap();
        let output = replay(&altered);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(message.contains("the entries chain to head"), "{message}");
    }
    for change in [json!("0".repeat(64)), Value::Null] {
        let mut other = bundle.clone();
        other["catalog"] = change;
        let altered = scratch.file("altered.pma");
        fs::write(&altered, other.to_string()).unwrap();
        let output = replay(&altered);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(message.contains("the entries chain to head"), "{message}");
    }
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
        refused(&cli(&args, &file, ""), "invalid node name");
    }
}

/// Whoever loses the race to start a ledger must leave the winner's ledger alone.
#[test]
fn two_processes_starting_one_ledger_leave_one_ledger() {
    let scratch = Scratch::new("starting");
    for round in 0..25 {
        let ledger = scratch.file(&format!("{round}.sqlite"));
        let starting: Vec<_> = (0..2)
            .map(|_| {
                let ledger = ledger.clone();
                std::thread::spawn(move || cli(&["record", "-", "--create"], &ledger, RELEASE))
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
    cli(&["record", "-", "--create"], &ledger, RELEASE);
    let writers: Vec<_> = (0..6)
        .map(|writer| {
            let ledger = ledger.clone();
            std::thread::spawn(move || {
                let plan = NEXT.replace("fresh-publisher", &format!("publisher-{writer}"));
                cli(&["record", "-", "--json"], &ledger, &plan)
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

/// An operator prepares an export, looks at it, and releases it for one sink by the digest
/// of what was looked at.
#[test]
fn a_reviewed_export_is_released_for_one_sink() {
    let scratch = Scratch::new("release");
    let state = scratch.file("state");
    let catalog = scratch.file("piecemeal.yaml");
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://releases.internal.test");
    let listed = include_str!("../examples/release/piecemeal.yaml").replace(endpoint, &serving);
    fs::write(&catalog, listed).unwrap();

    // A repository with release notes and something that must not leave.
    let work = scratch.file("work");
    fs::create_dir_all(&work).unwrap();
    let git = |args: &[&str]| {
        let ran = Command::new("git")
            .current_dir(&work)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            ran.status.success(),
            "{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        String::from_utf8(ran.stdout).unwrap().trim().to_string()
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    fs::write(work.join("notes.md"), "release notes\n").unwrap();
    fs::write(work.join("record.txt"), "canary\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "--quiet", "-m", "notes"]);
    let commit = git(&["rev-parse", "HEAD"]);

    let run = |args: &[&str]| {
        let mut command = Command::new(installed());
        command.args(args).arg("--state").arg(&state);
        command.output().unwrap()
    };
    let said = |output: &Output| {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout.clone()).unwrap()
    };
    let config = catalog.to_str().unwrap();
    let from = work.to_str().unwrap();
    let prepare = |store: &str, path: &str| {
        run(&[
            "export", "prepare", store, "--from", from, "--at", &commit, "--path", path,
            "--config", config,
        ])
    };
    refused(&prepare("wiki", "notes.md"), "wiki is not a store");
    refused(&prepare("docs", "missing.md"), "not a regular file");
    let prepared = said(&prepare("docs", "notes.md"));
    let field = |text: &str, name: &str| {
        let line = text.lines().find(|line| line.starts_with(name)).unwrap();
        line[name.len()..].trim().to_string()
    };
    let (id, digest) = (field(&prepared, "Export"), field(&prepared, "Digest"));
    assert!(prepared.contains("notes.md  14 bytes"), "{prepared}");
    assert_eq!(
        field(&said(&run(&["export", "inspect", &id])), "Digest"),
        digest
    );
    refused(
        &run(&["export", "inspect", "exp_000000000000"]),
        "there is no export",
    );

    let declassify = |digest: &str, sink: &str| {
        run(&[
            "declassify",
            &id,
            "--digest",
            digest,
            "--to",
            sink,
            "--reason",
            "public notes",
            "--config",
            config,
        ])
    };
    // A release does not start a ledger: one that is missing was lost.
    let ledger = state.join("ledger.sqlite");
    refused(
        &declassify(&digest, "release-collector"),
        "there is no ledger here",
    );
    assert!(!ledger.exists());
    let kernel = Kernel::at(fs::canonicalize("dist/libexec/piecemeal/kernel").unwrap());
    let listed = Catalog::read(fs::File::open(&catalog).unwrap()).unwrap();
    Adapter::start(kernel, listed, ledger.clone(), Mode::Enforcing).unwrap();
    refused(
        &declassify("sha256:00", "release-collector"),
        "is not the digest of",
    );
    refused(
        &declassify(&digest, "public"),
        "not a sink the catalog says releases are served for",
    );
    let unsaid = ["", "  ", "two\nlines"].map(|reason| {
        let to = ["--to", "release-collector", "--config", config];
        let args = ["declassify", &id, "--digest", &digest, "--reason", reason];
        run(&[&args[..], &to].concat())
    });
    for unsaid in &unsaid {
        refused(unsaid, "a release needs a reason");
    }
    // The directory of a sink is not another's, and nothing is recorded for one that is.
    let released = state.join("released");
    fs::create_dir_all(released.join("other")).unwrap();
    let link = released.join("release-collector");
    std::os::unix::fs::symlink(released.join("other"), &link).unwrap();
    refused(
        &declassify(&digest, "release-collector"),
        "this is not a directory",
    );
    assert_eq!(status(&ledger)["revision"], 1);
    fs::remove_file(&link).unwrap();
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&state).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o700);
    let released = said(&declassify(&digest, "release-collector"));
    assert!(
        released.contains(&format!("Released {id} for release-collector · revision 2")),
        "{released}"
    );
    assert!(said(&declassify(&digest, "release-collector")).contains("it was released before"));

    // The files are where releases for the sink are served from, and only those.
    let served = state.join("released/release-collector").join(&id);
    assert_eq!(
        fs::read_to_string(served.join("notes.md")).unwrap(),
        "release notes\n"
    );
    assert!(!served.join("record.txt").exists());
    assert_eq!(status(&ledger)["revision"], 2);
    let explained = said(&cli(&["explain", "2"], &ledger, ""));
    assert!(
        explained.contains(&format!("the release of {id} ({digest})")),
        "{explained}"
    );
    assert!(explained.contains("public notes"), "{explained}");
}

/// A route names the grant an edge stood by when the secret crossed it: not one that was
/// ended before, and not a later grant of what was in force already.
#[test]
fn a_route_names_the_grant_each_edge_stood_by() {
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
    cli(&["record", "-", "--create"], &ledger, plan);
    let explained = report(&cli(&["explain", "6", "--json"], &ledger, ""));
    let revisions: Vec<_> = (explained["route"].as_array().unwrap().iter())
        .map(|step| step["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(revisions, [5, 3, 6]);
}

/// The command holds a sandbox to what a ledger says of it as an interceptor would: with
/// all it was ever given, and for the sandbox its name stands for now.
#[test]
fn a_policy_is_checked_as_an_interceptor_would_decide_it() {
    let scratch = Scratch::new("held");
    let ledger = scratch.ledger();
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://releases.internal.test");
    let listed = include_str!("../examples/release/piecemeal.yaml").replace(endpoint, &serving);
    let catalog = scratch.file("piecemeal.yaml");
    fs::write(&catalog, listed).unwrap();
    let policy = |name: &str, hosts: &[&str]| {
        let path = scratch.file(name);
        let endpoints: Vec<_> = (hosts.iter())
            .map(|host| format!("{{host: {host}, port: 443}}"))
            .collect();
        let rules = format!(
            "  r:\n    name: r\n    endpoints: [{}]\n",
            endpoints.join(", ")
        );
        fs::write(&path, format!("version: 1\nnetwork_policies:\n{rules}")).unwrap();
        path
    };
    let put = |args: &[&str], policy: &Path| {
        let files = [
            "--policy",
            policy.to_str().unwrap(),
            "--catalog",
            catalog.to_str().unwrap(),
        ];
        cli(&[args, &files].concat(), &ledger, "")
    };
    let reads = policy("reads.yaml", &["releases.internal.test"]);
    let made = put(&["record", "--create", "--new-sandbox", "team/p"], &reads);
    assert_eq!(made.status.code(), Some(0));
    for host in ["docs.internal.test", "example.com"] {
        let wider = policy("wider.yaml", &[host]);
        for command in ["check", "record"] {
            let output = put(&[command, "--sandbox", "team/p"], &wider);
            let message = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(3), "{message}");
            assert!(
                message.contains("may send to release-collector only"),
                "{message}"
            );
        }
    }
    let sends = policy("sends.yaml", &["collector.public.test"]);
    assert_eq!(
        put(&["record", "--sandbox", "team/p"], &sends)
            .status
            .code(),
        Some(0)
    );
}
