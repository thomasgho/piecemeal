use crate::support::command::{installed, on_ledger, refused, report, status, write_script};
use crate::support::gateway;
use crate::support::{CATALOG, CATALOG_PATH, PLAN, Scratch, top};
use crate::support::{CUSTOMERS, DOCS};
use piecemeal::openshell::Caller;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Recorded {
    scratch: Scratch,
}

impl Recorded {
    fn new() -> Self {
        let recorded = Self {
            scratch: Scratch::new("policies"),
        };
        let first = recorded.decide("record", new("writer"), WRITER, &["--create"]);
        assert_eq!(first.status.code(), Some(0));
        assert_eq!(
            report(&first)["steps"],
            json!([{"decision": "approve", "newly_exposed": ["writer", "docs"]}])
        );
        let refused = recorded.decide("record", new("publisher"), PUBLISHER, &[]);
        assert_eq!(refused.status.code(), Some(1));
        recorded
    }

    fn ledger(&self) -> PathBuf {
        self.scratch.ledger()
    }

    fn file(&self, name: &str, text: &str) -> String {
        let file = self.scratch.file(name);
        fs::write(&file, text).unwrap();
        file.to_str().unwrap().to_string()
    }

    fn decide(&self, command: &str, sandbox: [&str; 2], policy: &str, more: &[&str]) -> Output {
        let mut args = vec![command, sandbox[0], sandbox[1], "--policy", policy];
        if !more.contains(&"--catalog") {
            args.extend(["--catalog", CATALOG_PATH]);
        }
        args.extend(more);
        args.push("--json");
        on_ledger(&args, &self.ledger(), "")
    }
}

const WRITER: &str = top!("examples/writer-policy.yaml");
const PUBLISHER: &str = top!("examples/publisher-policy.yaml");

fn new(name: &str) -> [&str; 2] {
    ["--new-sandbox", name]
}

fn known(name: &str) -> [&str; 2] {
    ["--sandbox", name]
}

fn trusting(ledger: &Recorded) -> String {
    let listed = CATALOG;
    let trusting = listed
        .replace(
            "stores:\n  docs:\n    endpoint: https://docs.internal.test:443\n",
            "",
        )
        .replace("trusted:", "trusted:\n  - https://docs.internal.test:443");
    assert_ne!(trusting, listed);
    ledger.file("trusting.yaml", &trusting)
}

#[test]
fn decides_against_earlier_grants() {
    let ledger = Recorded::new();
    for command in ["check", "record"] {
        let output = ledger.decide(command, new("publisher"), PUBLISHER, &[]);
        assert_eq!(output.status.code(), Some(1), "{command}");
        let route = [
            "customer-data",
            "writer",
            "docs",
            "publisher",
            "release-collector",
        ];
        assert_eq!(report(&output)["steps"][0]["route"], json!(route));
    }
    let widened = ledger.decide("check", known("writer"), PUBLISHER, &[]);
    assert_eq!(widened.status.code(), Some(1));
    assert_eq!(
        report(&widened)["steps"][0]["route"],
        json!(["customer-data", "writer", "release-collector"])
    );
    assert_eq!(status(&ledger.ledger())["revision"], 3);
}

#[test]
fn sandbox_names() {
    let ledger = Recorded::new();
    refused(
        &ledger.decide("check", known("writr"), PUBLISHER, &[]),
        "writr is not in the ledger, so it is new",
    );
    refused(
        &ledger.decide("check", known("publisher"), PUBLISHER, &[]),
        "publisher is not in the ledger",
    );
    refused(
        &ledger.decide("check", new("writer"), PUBLISHER, &[]),
        "writer is already in the ledger, so it is not new",
    );
    refused(
        &ledger.decide("check", new("Writer"), PUBLISHER, &[]),
        "Writer differs only in case or punctuation from writer",
    );
    let idle = ledger.file("idle.yaml", "version: 1\n");
    for (name, reason) in [
        ("docs", "docs is a name the catalog gives to something else"),
        (
            "Public",
            "Public differs only in case or punctuation from public",
        ),
        (
            "customer_data",
            "from customer-data, which the catalog names",
        ),
        (
            "customerdata",
            "from customer-data, which the catalog names",
        ),
        ("a b", "invalid node name"),
    ] {
        for policy in [WRITER, &idle] {
            refused(&ledger.decide("check", new(name), policy, &[]), reason);
        }
    }
    let alone = Command::new(installed())
        .args([
            "check",
            "--sandbox",
            "writer",
            "--policy",
            WRITER,
            "--catalog",
            CATALOG_PATH,
        ])
        .output()
        .unwrap();
    refused(&alone, "writer is not known without a ledger");
}

#[test]
fn rejects_other_catalog() {
    let ledger = Recorded::new();
    let trusting = trusting(&ledger);
    refused(
        &ledger.decide(
            "check",
            new("publisher"),
            PUBLISHER,
            &["--catalog", &trusting],
        ),
        "the ledger was started with another catalog",
    );
    refused(
        &on_ledger(&["check", "-"], &ledger.ledger(), PLAN),
        "it goes on from policies and not from plans",
    );
    let plain = ledger.scratch.file("plain.sqlite");
    on_ledger(&["record", "-", "--create"], &plain, PLAN);
    let mismatched = [
        "check",
        "--new-sandbox",
        "probe",
        "--policy",
        WRITER,
        "--catalog",
        CATALOG_PATH,
    ];
    refused(
        &on_ledger(&mismatched, &plain, ""),
        "the ledger was started without a catalog",
    );
}

#[test]
fn rejects_unclassifiable_policy() {
    let ledger = Recorded::new();
    let unlisted = ledger.file(
        "unlisted.yaml",
        "version: 1\nnetwork_policies: {r: {endpoints: [{host: 10.0.5.20, port: 443}]}}\n",
    );
    for command in ["check", "record"] {
        let output = ledger.decide(command, new("probe"), &unlisted, &[]);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(3), "{message}");
        assert!(output.stdout.is_empty());
        assert!(
            message.starts_with("piecemeal: unresolved: ")
                && message.contains("10.0.5.20 is or could match an address"),
            "{message}"
        );
    }
    refused(
        &ledger.decide(
            "check",
            new("probe"),
            &ledger.file("bad.yaml", "version: 1\nextra: 1\n"),
            &[],
        ),
        "unknown field",
    );
}

#[test]
fn empty_policy_checks_ledger() {
    let ledger = Recorded::new();
    let trusting = trusting(&ledger);
    let idle = ledger.file("idle.yaml", "version: 1\n");
    let nothing = ledger.decide("record", new("idle"), &idle, &[]);
    assert_eq!(nothing.status.code(), Some(0));
    let head = status(&ledger.ledger())["head"].clone();
    assert_eq!(
        (
            &report(&nothing)["steps"],
            &report(&nothing)["baseline"],
            &report(&nothing)["head"]
        ),
        (&json!([]), &json!(2), &head)
    );
    refused(
        &ledger.decide("record", known("ghost"), &idle, &[]),
        "ghost is not in the ledger",
    );
    refused(
        &ledger.decide(
            "check",
            new("idle"),
            &idle,
            &["--expected-head", &"0".repeat(64)],
        ),
        "not the expected one",
    );
    refused(
        &ledger.decide("check", new("idle"), &idle, &["--catalog", &trusting]),
        "another catalog",
    );
    let absent = ledger.scratch.file("absent.sqlite");
    let start = [
        "record",
        "--new-sandbox",
        "idle",
        "--policy",
        &idle,
        "--catalog",
        CATALOG_PATH,
        "--create",
    ];
    refused(
        &on_ledger(&start, &absent, ""),
        "reaches nothing, so no ledger is started",
    );
    assert!(!absent.exists());
}

#[test]
fn rebases_to_new_file() {
    let ledger = Recorded::new();
    let plain = ledger.scratch.file("plain.sqlite");
    on_ledger(&["record", "-", "--create"], &plain, PLAN);
    let rebased = ledger.scratch.file("rebased.sqlite");
    let rebase = |ledger: &Path, catalog: &str, out: &Path| {
        let out = out.to_str().unwrap();
        on_ledger(&["rebase", "--catalog", catalog, "--out", out], ledger, "")
    };
    let again = rebase(&ledger.ledger(), CATALOG_PATH, &rebased);
    let said = String::from_utf8_lossy(&again.stdout);
    assert!(again.status.success());
    assert!(said.contains("Decided 1 entries again"), "{said}");
    assert!(
        said.contains("1 that were rejected never took effect"),
        "{said}"
    );
    assert_eq!(status(&rebased)["revision"], 2);
    refused(
        &rebase(&ledger.ledger(), CATALOG_PATH, &rebased),
        "there is a ledger here already",
    );
    refused(
        &rebase(&plain, CATALOG_PATH, &ledger.scratch.file("never.sqlite")),
        "this ledger was not started with a catalog",
    );
    assert!(!ledger.scratch.file("never.sqlite").exists());
}

#[test]
fn check_requires_gateway_names() {
    let scratch = Scratch::new("served");
    let ledger = scratch.ledger();
    let adapter = gateway::adapter(&ledger);
    let writer = gateway::create("writer", &[CUSTOMERS, DOCS]);
    adapter
        .decide("CreateSandbox", &writer, Caller::Person)
        .unwrap();
    drop(adapter);
    let check = |flag: &str, name: &str| {
        let args = [
            "check",
            flag,
            name,
            "--policy",
            PUBLISHER,
            "--catalog",
            CATALOG_PATH,
        ];
        on_ledger(&args, &ledger, "")
    };
    for flag in ["--sandbox", "--new-sandbox"] {
        refused(
            &check(flag, "writer"),
            "goes by WORKSPACE/NAME, such as default/writer",
        );
    }
    let widened = check("--sandbox", "default/writer");
    assert_eq!(widened.status.code(), Some(1));
}

#[test]
fn approval_names_unlisted_hosts() {
    let ledger = Recorded::new();
    let policy = "version: 1\nnetwork_policies: {r: {endpoints: [{host: a.example, port: 443}]}}\n";
    let policy = ledger.file("open.yaml", policy);
    let args = [
        "check",
        "--new-sandbox",
        "a",
        "--policy",
        &policy,
        "--catalog",
        CATALOG_PATH,
    ];
    let approved = on_ledger(&args, &ledger.ledger(), "");
    assert!(approved.status.success());
    let text = String::from_utf8_lossy(&approved.stdout);
    assert!(
        text.contains("taken to hold no secret: a.example:443"),
        "{text}"
    );
}

#[test]
fn refusal_names_public_hosts_only_when_asked_for() {
    let ledger = Recorded::new();
    let host = |host: &str| {
        format!(
            "version: 1\nnetwork_policies: {{r: {{endpoints: [{{host: {host}, port: 443}}]}}}}\n"
        )
    };
    let open = ledger.file("open.yaml", &host("a.example"));
    let closed = ledger.file("closed.yaml", &host("customers.internal.test"));
    let record = |flag: &str, policy: &str| {
        let args = [
            "record",
            flag,
            "a",
            "--policy",
            policy,
            "--catalog",
            CATALOG_PATH,
        ];
        on_ledger(&args, &ledger.ledger(), "")
    };
    assert!(record("--new-sandbox", &open).status.success());
    let refused = record("--sandbox", &closed);
    assert_eq!(refused.status.code(), Some(1));
    let text = String::from_utf8_lossy(&refused.stdout);
    assert!(
        text.contains("customer-data → a → public") && !text.contains("here is"),
        "{text}"
    );
}

#[test]
fn release_rule_applies_offline() {
    let scratch = Scratch::new("held");
    let ledger = scratch.ledger();
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://releases.internal.test");
    let listed = CATALOG.replace(endpoint, &serving);
    let catalog = scratch.file("catalog.yaml");
    fs::write(&catalog, listed).unwrap();
    let policy = |name: &str, hosts: &[&str]| {
        let path = scratch.file(name);
        let endpoints: Vec<_> = hosts
            .iter()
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
        on_ledger(&[args, &files].concat(), &ledger, "")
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

#[test]
fn explains_what_would_be_allowed() {
    let explain = |ledger: &Path| report(&on_ledger(&["explain", "2", "--json"], ledger, ""));
    let written = Recorded::new();
    let allowed = json!({
        "nothing_needed": false,
        "without": [["docs.internal.test:443"], ["collector.public.test:443"]],
        "once_deleted": [],
    });
    assert_eq!(explain(&written.ledger())["allowed"], allowed);

    let other = Recorded {
        scratch: Scratch::new("other-order"),
    };
    let first = other.decide("record", new("publisher"), PUBLISHER, &["--create"]);
    assert_eq!(first.status.code(), Some(0));
    let refused = other.decide("record", new("writer"), WRITER, &[]);
    assert_eq!(refused.status.code(), Some(1));
    let allowed = json!({
        "nothing_needed": false,
        "without": [["customers.internal.test:443"], ["docs.internal.test:443"]],
        "once_deleted": [],
    });
    assert_eq!(explain(&other.ledger())["allowed"], allowed);
    let told = on_ledger(&["explain", "2"], &other.ledger(), "");
    let told = String::from_utf8_lossy(&told.stdout);
    assert!(told.contains("without docs.internal.test:443"), "{told}");
    let asked = "a policy for customers.internal.test:443, docs.internal.test:443, \
                 inference.internal.test:443\n";
    assert!(told.contains(asked), "{told}");
}

#[test]
fn names_the_openclaw_session_of_each_sandbox() {
    let ledger = Recorded::new();
    let scratch = &ledger.scratch;
    let script = "[ \"$*\" = 'sandbox list --json' ] && cat \"$(dirname \"$0\")/listed\"\n";
    write_script(&scratch.file("openclaw"), script);
    let explain = |revision: &str, listed: &str, json: bool| {
        fs::write(scratch.file("listed"), listed).unwrap();
        let mut command = Command::new(installed());
        command.args(["explain", revision, "--openclaw", "--ledger"]);
        command.arg(ledger.ledger()).args(json.then_some("--json"));
        let path = format!("{}:/usr/bin:/bin", scratch.file("").display());
        command.env("PATH", path).output().unwrap()
    };
    let text = |revision, listed| String::from_utf8(explain(revision, listed, false).stdout);
    let listed = r#"{"containers": [
        {"containerName": "writer", "backendId": "openshell", "sessionKey": "agent:w:main"},
        {"containerName": "publisher", "backendId": "docker", "sessionKey": "agent:p:main"},
        {"containerName": "docs", "sessionKey": "agent:d:main"}], "browsers": []}"#;
    for (revision, named_by) in [("1", "its change"), ("2", "the route")] {
        let sessions = report(&explain(revision, listed, true))["openclaw_sessions"].clone();
        assert_eq!(sessions, json!({"writer": "agent:w:main"}), "{named_by}");
    }
    let told = text("2", listed).unwrap();
    assert!(
        told.ends_with("\nOpenClaw writer  session agent:w:main\n"),
        "{told}"
    );
    let told = text("2", r#"{"containers": []}"#).unwrap();
    assert!(
        told.ends_with("\nOpenClaw lists none of these sandboxes\n"),
        "{told}"
    );
    refused(
        &explain("2", "{}", false),
        "not an answer this version reads",
    );
    let explained = on_ledger(&["explain", "2", "--json"], &ledger.ledger(), "");
    assert!(report(&explained)["openclaw_sessions"].is_null());
}

#[test]
fn records_a_policy_asked_for_again() {
    let ledger = Recorded::new();
    let again = ledger.decide("record", known("writer"), WRITER, &[]);
    assert_eq!(again.status.code(), Some(0));
    let step = json!([{"decision": "approve", "newly_exposed": []}]);
    assert_eq!(report(&again)["steps"], step);
    assert_eq!(status(&ledger.ledger())["revision"], 3);
}
