use crate::support::command::{installed, refused, report, status};
use crate::support::gateway::{self, create};
use crate::support::plans::start;
use crate::support::{CATALOG, CATALOG_PATH, COLLECTOR, CUSTOMERS, DOCS, PLAN, Scratch, top};
use piecemeal::decider::Ruling;
use piecemeal::openshell::Caller;
use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const WRITER: &str = top!("examples/shared-store/writer-policy.yaml");
const PUBLISHER: &str = top!("examples/shared-store/publisher-policy.yaml");

/// A served fleet where the writer was approved and the publisher refused.
struct Fleet {
    scratch: Scratch,
}

impl Fleet {
    fn new() -> Self {
        let fleet = Self {
            scratch: Scratch::new("policies"),
        };
        let adapter = gateway::adapter(&fleet.ledger());
        let decide = |name: &str, hosts: &[&str]| {
            let operation = create(name, hosts);
            adapter.decide("CreateSandbox", &operation, Caller::Person)
        };
        let writer = decide("writer", &[CUSTOMERS, DOCS]).unwrap();
        assert!(matches!(writer, Ruling::Approved { .. }), "{writer:?}");
        let publisher = decide("publisher", &[DOCS, COLLECTOR]).unwrap();
        assert!(
            matches!(publisher, Ruling::Rejected { .. }),
            "{publisher:?}"
        );
        fleet
    }

    fn empty() -> Self {
        Self {
            scratch: Scratch::new("no-history"),
        }
    }

    fn ledger(&self) -> PathBuf {
        self.scratch.ledger()
    }

    fn file(&self, name: &str, text: &str) -> String {
        let file = self.scratch.file(name);
        fs::write(&file, text).unwrap();
        file.to_str().unwrap().to_string()
    }

    fn check(&self, sandbox: [&str; 2], policy: &str, more: &[&str]) -> Output {
        let mut command = Command::new(installed());
        command.args(["check", policy, sandbox[0], sandbox[1]]);
        if self.ledger().exists() {
            command.arg("--state").arg(self.scratch.file(""));
        } else {
            // Only the default state may hold no ledger yet.
            command.env("HOME", self.scratch.file("home"));
            command.env_remove("XDG_STATE_HOME");
        }
        if !more.contains(&"--catalog") {
            command.args(["--catalog", CATALOG_PATH]);
        }
        command.args(more).output().unwrap()
    }

    fn check_json(&self, sandbox: [&str; 2], policy: &str) -> (Option<i32>, serde_json::Value) {
        let output = self.check(sandbox, policy, &["--json"]);
        (output.status.code(), report(&output))
    }
}

fn new(name: &str) -> [&str; 2] {
    ["--new-sandbox", name]
}

fn known(name: &str) -> [&str; 2] {
    ["--sandbox", name]
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn trusting(fleet: &Fleet) -> String {
    let trusting = CATALOG
        .replace(
            "stores:\n  docs:\n    endpoint: https://docs.internal.test:443\n",
            "",
        )
        .replace("trusted:", "trusted:\n  - https://docs.internal.test:443");
    assert_ne!(trusting, CATALOG);
    fleet.file("trusting.yaml", &trusting)
}

#[test]
fn decides_against_earlier_grants() {
    let fleet = Fleet::new();
    let (code, decided) = fleet.check_json(new("default/publisher"), PUBLISHER);
    assert_eq!(code, Some(1));
    assert_eq!(decided["baseline"], 3);
    let route = [
        "customer-data",
        "default/writer",
        "docs",
        "default/publisher",
        "release-collector",
    ];
    assert_eq!(decided["route"], json!(route));
    let (code, widened) = fleet.check_json(known("default/writer"), PUBLISHER);
    assert_eq!(code, Some(1));
    assert_eq!(
        widened["route"],
        json!(["customer-data", "default/writer", "release-collector"])
    );
    let (code, again) = fleet.check_json(known("default/writer"), WRITER);
    assert_eq!(code, Some(0));
    assert_eq!(again["newly_exposed"], json!([]));
    assert_eq!(status(&fleet.ledger())["revision"], 3);

    let told = text(&fleet.check(new("default/publisher"), PUBLISHER, &[]));
    let ledger = fleet.ledger();
    let title = format!("after entry 3 of {}", ledger.display());
    assert!(told.contains(&title), "{told}");
    assert!(told.contains("4  REJECT   PM001"), "{told}");
}

#[test]
fn sandbox_names() {
    let fleet = Fleet::new();
    for (flag, name, reason) in [
        (
            "--sandbox",
            "writer",
            "goes by WORKSPACE/NAME, such as default/writer",
        ),
        (
            "--new-sandbox",
            "writer",
            "goes by WORKSPACE/NAME, such as default/writer",
        ),
        (
            "--sandbox",
            "default/writr",
            "is not in the ledger, so it is new",
        ),
        ("--sandbox", "default/publisher", "is not in the ledger"),
        (
            "--new-sandbox",
            "default/writer",
            "is already in the ledger, so it is not new",
        ),
        (
            "--new-sandbox",
            "default/Writer",
            "differs only in case or punctuation",
        ),
    ] {
        refused(&fleet.check([flag, name], PUBLISHER, &[]), reason);
    }

    let empty = Fleet::empty();
    let idle = empty.file("idle.yaml", "version: 1\n");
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
            refused(&empty.check(new(name), policy, &[]), reason);
        }
    }
    refused(
        &empty.check(known("writer"), WRITER, &[]),
        "writer is not known without a ledger",
    );
    let approved = empty.check(new("writer"), WRITER, &[]);
    assert!(approved.status.success());
    assert!(
        text(&approved).contains("· no ledger in"),
        "{}",
        text(&approved)
    );
}

#[test]
fn named_state_needs_a_ledger() {
    let empty = Fleet::empty();
    let named = Command::new(installed())
        .args([
            "check",
            WRITER,
            "--new-sandbox",
            "writer",
            "--catalog",
            CATALOG_PATH,
        ])
        .arg("--state")
        .arg(empty.scratch.file("typo"))
        .output()
        .unwrap();
    refused(&named, "typo: there is no ledger here");
}

#[test]
fn rejects_other_catalog() {
    let fleet = Fleet::new();
    let trusting = trusting(&fleet);
    refused(
        &fleet.check(new("default/a"), PUBLISHER, &["--catalog", &trusting]),
        "the ledger was started with another catalog",
    );

    let plain = Fleet::empty();
    start(&plain.ledger(), PLAN).unwrap();
    refused(
        &plain.check(new("probe"), WRITER, &[]),
        "the ledger was started without a catalog",
    );
    let state = plain.ledger().parent().unwrap().to_path_buf();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    let rebase = Command::new(installed())
        .args(["rebase", "--catalog", CATALOG_PATH, "--state"])
        .arg(&state)
        .output()
        .unwrap();
    refused(&rebase, "this ledger was not started with a catalog");
}

#[test]
fn rejects_unclassifiable_policy() {
    let fleet = Fleet::new();
    let unlisted = fleet.file(
        "unlisted.yaml",
        "version: 1\nnetwork_policies: {r: {endpoints: [{host: 10.0.5.20, port: 443}]}}\n",
    );
    let output = fleet.check(new("default/probe"), &unlisted, &[]);
    let message = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{message}");
    assert!(output.stdout.is_empty());
    assert!(
        message.starts_with("piecemeal: unresolved: ")
            && message.contains("10.0.5.20 is or could match an address"),
        "{message}"
    );
    let bad = fleet.file("bad.yaml", "version: 1\nextra: 1\n");
    refused(
        &fleet.check(new("default/probe"), &bad, &[]),
        "unknown field",
    );
}

#[test]
fn empty_policy_reaches_nothing() {
    let fleet = Fleet::new();
    let idle = fleet.file("idle.yaml", "version: 1\n");
    let nothing = fleet.check(new("default/idle"), &idle, &[]);
    assert_eq!(nothing.status.code(), Some(0));
    assert!(text(&nothing).ends_with("Reaches nothing on the network\n"));
    refused(
        &fleet.check(known("default/ghost"), &idle, &[]),
        "default/ghost is not in the ledger",
    );
}

#[test]
fn approval_names_unlisted_hosts() {
    let fleet = Fleet::new();
    let policy = "version: 1\nnetwork_policies: {r: {endpoints: [{host: a.example, port: 443}]}}\n";
    let policy = fleet.file("open.yaml", policy);
    let approved = fleet.check(new("default/a"), &policy, &[]);
    assert!(approved.status.success());
    let told = text(&approved);
    assert!(
        told.contains("taken to hold no secret: a.example:443"),
        "{told}"
    );
}

#[test]
fn refusal_names_public_hosts_only_when_asked_for() {
    let fleet = Fleet::new();
    let adapter = gateway::adapter(&fleet.ledger());
    let open = create("a", &["a.example"]);
    let made = adapter.decide("CreateSandbox", &open, Caller::Person);
    assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
    drop(adapter);
    let closed = "version: 1\nnetwork_policies: {r: {endpoints: [{host: customers.internal.test, \
                  port: 443}]}}\n";
    let closed = fleet.file("closed.yaml", closed);
    let refused = fleet.check(known("default/a"), &closed, &[]);
    assert_eq!(refused.status.code(), Some(1));
    let told = text(&refused);
    assert!(
        told.contains("customer-data → default/a → public") && !told.contains("here is"),
        "{told}"
    );
}

#[test]
fn release_rule_applies() {
    let fleet = Fleet::empty();
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://releases.internal.test");
    let listed = CATALOG.replace(endpoint, &serving);
    let catalog = fleet.file("catalog.yaml", &listed);
    let adapter = gateway::with_catalog(&fleet.ledger(), crate::support::catalog(&listed));
    let reads = create("p", &["releases.internal.test"]);
    let made = adapter.decide("CreateSandbox", &reads, Caller::Person);
    assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
    drop(adapter);
    let policy = |name: &str, host: &str| {
        let text = format!(
            "version: 1\nnetwork_policies: {{r: {{endpoints: [{{host: {host}, port: 443}}]}}}}\n"
        );
        fleet.file(name, &text)
    };
    let check = |policy: &str| fleet.check(known("default/p"), policy, &["--catalog", &catalog]);
    for host in ["docs.internal.test", "example.com"] {
        let output = check(&policy("wider.yaml", host));
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(3), "{message}");
        assert!(
            message.contains("may send to release-collector only"),
            "{message}"
        );
    }
    let sends = check(&policy("sends.yaml", "collector.public.test"));
    assert_eq!(sends.status.code(), Some(0));
}

#[test]
fn defaults_to_the_service_files() {
    let scratch = Scratch::new("defaults");
    let home = scratch.file("home");
    let config = home.join(".config/piecemeal");
    fs::create_dir_all(&config).unwrap();
    fs::copy(CATALOG_PATH, config.join("catalog.yaml")).unwrap();
    let state = home.join(".local/state/piecemeal");
    let ledger = state.join("ledger.sqlite");
    fs::create_dir_all(&state).unwrap();
    let adapter = gateway::adapter(&ledger);
    let writer = create("writer", &[CUSTOMERS, DOCS]);
    let made = adapter.decide("CreateSandbox", &writer, Caller::Person);
    assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
    drop(adapter);

    let run = |args: &[&str]| -> Output {
        let mut command = Command::new(installed());
        command.args(args).env("HOME", &home);
        command
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME");
        command.output().unwrap()
    };
    let refused = run(&["check", PUBLISHER, "--new-sandbox", "default/publisher"]);
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused));
    let said = text(&run(&["status"]));
    assert!(
        said.contains(&format!("Ledger   {}", ledger.display())),
        "{said}"
    );
    assert!(text(&run(&["explain", "2"])).contains("Entry 2 of"));
    assert!(Path::new(&ledger).exists());
}
