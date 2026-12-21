//! The installed command as an interceptor, asked over its socket as a gateway would.

use crate::support::command::installed;
use crate::support::gateway::create;
use crate::support::served::{Served, structure};
use crate::support::{COLLECTOR, CUSTOMERS, DOCS, scratch_ledger};
use piecemeal::openshell::proto::interceptor_evaluation::Phase;
use piecemeal::openshell::proto::{
    DescribeRequest, GatewayInterceptorPhase, InterceptorEvaluation, PeerMetadata,
    PostCommitEvaluation, ProtocolVersion, ValidateEvaluation, from_json,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What `serve --enforce` says when it refuses to start. One that starts instead is
/// stopped, so that a fault fails the test and does not hang it.
fn refuses_to_serve(state: &Path, catalog: &str) -> String {
    refuses_with(state, &["--enforce", "--catalog", catalog])
}

fn refuses_with(state: &Path, flags: &[&str]) -> String {
    let mut child = Command::new(installed())
        .args(["serve", "--state"])
        .arg(state)
        .args(flags)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(10) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("serve started on {}", state.display());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn head(state: &Path) -> String {
    status(state)["head"].as_str().unwrap().to_string()
}

fn status(state: &Path) -> Value {
    let ledger = state.join("ledger.sqlite");
    let output = Command::new("dist/bin/piecemeal")
        .args(["status", "--json", "--ledger"])
        .arg(ledger)
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn an_interceptor_says_what_it_is_to_be_asked_and_told() {
    let served = Served::start("described", &["--enforce"]);
    let manifest = served.describe(DescribeRequest::default()).unwrap();
    assert_eq!(manifest.name, "piecemeal");
    assert_eq!(manifest.failure_policy, "fail_closed");
    let bound: Vec<_> = manifest
        .bindings
        .iter()
        .map(|binding| binding.selector.as_ref().unwrap().rpc.as_str())
        .collect();
    assert!(bound.contains(&"openshell.v1.OpenShell/CreateSandbox"));
    assert!(bound.contains(&"openshell.v1.OpenShell/UpdateConfig"));
    use GatewayInterceptorPhase as P;
    let phases_of = |phases: &[P]| phases.iter().map(|phase| *phase as i32).collect::<Vec<_>>();
    let phases = |method: &str| {
        let named =
            |binding: &&piecemeal::openshell::proto::InterceptorBinding| binding.id == method;
        let binding = manifest.bindings.iter().find(named).unwrap();
        (binding.phases.clone(), binding.failure_policy.clone())
    };
    assert_eq!(
        phases("CreateSandbox"),
        (
            phases_of(&[P::Validate, P::PostCommit]),
            "fail_closed".into()
        )
    );
    assert_eq!(
        phases("UpdateConfig"),
        (phases_of(&[P::Validate]), "fail_closed".into())
    );
    assert_eq!(
        phases("ImportProviderProfiles"),
        (
            phases_of(&[P::ModifyOperation, P::Validate, P::PostCommit]),
            "fail_closed".into()
        )
    );
    assert_eq!(
        phases("DeleteSandbox"),
        (phases_of(&[P::PostCommit]), "fail_open".into())
    );
    assert_eq!(manifest.bindings.len(), 11);
    let extension = manifest.extension.unwrap();
    assert_eq!(extension.protocol_version.unwrap().major, 1);
    assert_eq!(
        extension.supported_capabilities,
        ["openshell.gateway-interceptor.contract"]
    );
    served.stop();
}

#[test]
fn a_gateway_that_needs_what_is_not_offered_is_told_so() {
    let served = Served::start("unmet", &["--enforce"]);
    let gateway = |major: u32, required: &[&str]| DescribeRequest {
        gateway: Some(PeerMetadata {
            protocol_version: Some(ProtocolVersion { major, minor: 3 }),
            required_capabilities: required.iter().map(|needed| needed.to_string()).collect(),
            ..Default::default()
        }),
    };
    let contract = "openshell.gateway-interceptor.contract";
    let described = served.describe(gateway(1, &[contract]));
    assert_eq!(described.unwrap().name, "piecemeal");
    for unmet in [gateway(1, &[contract, "openshell.other"]), gateway(2, &[])] {
        let refused = served.describe(unmet);
        assert_eq!(refused.unwrap_err().code(), tonic::Code::FailedPrecondition);
    }

    served.stop();
}

#[test]
fn an_import_is_labelled_and_a_probe_answered() {
    let served = Served::start("labelled", &["--enforce"]);
    // An import is made to say which profile it is of, which its report does not.
    let import = json!({"workspaceScope": {"workspace": "team"},
        "profiles": [{"profile": {"id": "git", "annotations": {"own": "1"}}}]});
    let refused = served.evaluate("ImportProviderProfiles", "user", import.clone());
    assert!(
        !refused.allowed && refused.reason.contains("lacks its annotation"),
        "{refused:?}"
    );
    let modified = served.modify("ImportProviderProfiles", import.clone());
    let [patch] = modified.patches.as_slice() else {
        panic!("{modified:?}");
    };
    assert_eq!(
        (patch.op.as_str(), patch.path.as_str()),
        ("add", "/profiles/0/profile/annotations")
    );
    let labelled = json!({"own": "1", "piecemeal/profile": "team/git"});
    assert_eq!(patch.value, Some(from_json(&labelled)));
    // What asks whose interceptor this is is refused, and by nothing else than an answer.
    let probe = json!({"profiles": [{"profile": {"id": "piecemeal:0"}}]});
    for answer in [
        served.modify("ImportProviderProfiles", probe.clone()),
        served.evaluate("ImportProviderProfiles", "user", probe.clone()),
    ] {
        assert!(!answer.allowed && answer.patches.is_empty());
        assert!(
            answer.reason.starts_with("PM003: revision 0 has the head "),
            "{answer:?}"
        );
    }
    let nothing = served.modify("ImportProviderProfiles", json!({"profiles": 1.0}));
    assert!(nothing.allowed && nothing.patches.is_empty());
    served.stop();
}

/// The caller learns the route, but of the sandboxes only those of the workspace it acts in,
/// and a sandbox that asks for itself learns nothing of the fleet.
#[test]
fn a_refusal_says_what_its_caller_may_know() {
    let served = Served::start("refusals", &["--enforce"]);
    let writer = served.evaluate(
        "CreateSandbox",
        "user",
        create("writer", &[CUSTOMERS, DOCS]),
    );
    assert!(writer.allowed && writer.reason.is_empty() && writer.status_code.is_empty());
    assert_eq!(writer.log_annotations["piecemeal.decision"], "approve");
    assert_eq!(writer.log_annotations["piecemeal.revision"], "2");
    let publisher = served.evaluate(
        "CreateSandbox",
        "user",
        create("publisher", &[DOCS, COLLECTOR]),
    );
    assert!(!publisher.allowed);
    assert_eq!(publisher.status_code, "PERMISSION_DENIED");
    assert_eq!(
        publisher.reason,
        "PM001: this would let customer-data reach release-collector: customer-data → \
         default/writer → docs → default/publisher → release-collector"
    );

    // A sandbox asking for itself is told that it was refused, not what else there is.
    let hidden = served.evaluate("CreateSandbox", "sandbox", create("probe", &["10.0.5.20"]));
    assert_eq!(hidden.reason, "PM002: the change cannot be classified");

    let unlisted = served.evaluate("CreateSandbox", "user", create("probe", &["10.0.5.20"]));
    assert!(!unlisted.allowed);
    assert_eq!(unlisted.status_code, "FAILED_PRECONDITION");
    assert!(
        unlisted
            .reason
            .starts_with("PM002: 10.0.5.20 is or could match an address"),
        "{}",
        unlisted.reason
    );
    // Where the sandbox asked about reaches public itself, the caller is told which of its
    // destinations nobody listed.
    let open = served.evaluate(
        "CreateSandbox",
        "user",
        create("leaky", &[CUSTOMERS, "example.com", "pypi.org"]),
    );
    assert_eq!(
        open.reason,
        "PM001: this would let customer-data reach public: customer-data → default/leaky → \
         public. public here is example.com:443, pypi.org:443"
    );
    // A route names the sandboxes of the workspace the caller acts in, and no others.
    let mut elsewhere = create("publisher", &[DOCS, COLLECTOR]);
    elsewhere["workspaceScope"]["workspace"] = json!("partners");
    let elsewhere = served.evaluate("CreateSandbox", "user", elsewhere);
    assert_eq!(
        elsewhere.reason,
        "PM001: this would let customer-data reach release-collector: customer-data → \
         a sandbox of another workspace → docs → partners/publisher → release-collector"
    );
    let provider = served.evaluate("AttachSandboxProvider", "user", json!({"name": "writer"}));
    assert!(
        !provider.allowed && provider.reason.starts_with("PM002: "),
        "{}",
        provider.reason
    );
    served.stop();
}

#[test]
fn what_is_not_asked_about_is_not_approved() {
    let served = Served::start("unasked", &["--enforce"]);
    let mut other = InterceptorEvaluation {
        service: "openshell.v1.SandboxUpdates".into(),
        method: "UpdateSandbox".into(),
        principal: BTreeMap::from([("kind".to_string(), "user".to_string())]),
        phase: Some(Phase::Validate(ValidateEvaluation::default())),
        ..Default::default()
    };
    let foreign = served.answer(other.clone()).unwrap();
    assert!(
        !foreign.allowed && foreign.reason.contains("not a service"),
        "{}",
        foreign.reason
    );
    // A phase that is not bound is not answered, so that the gateway does not go on.
    other.phase = None;
    let unasked = served.answer(other);
    assert_eq!(unasked.unwrap_err().code(), tonic::Code::InvalidArgument);
    served.stop();
}

#[test]
fn a_sandbox_speaks_for_itself_once_it_is_reported() {
    let served = Served::start("speaking", &["--enforce"]);
    let writer = served.evaluate(
        "CreateSandbox",
        "user",
        create("writer", &[CUSTOMERS, DOCS]),
    );
    assert!(writer.allowed);
    // A sandbox sends its policy as it starts. Until the gateway has reported creating the
    // sandbox, nobody speaks for its name.
    let policy = create("writer", &[CUSTOMERS, DOCS])["spec"]["policy"].clone();
    let scope = json!({"workspace": "default"});
    let sync = json!({"sandbox": "writer", "workspaceScope": scope, "policy": policy});
    let early = served.evaluate("UpdateConfig", "sandbox", sync.clone());
    assert!(!early.allowed);
    assert_eq!(early.reason, "PM002: the change cannot be classified");
    let early = served.evaluate("UpdateConfig", "user", sync.clone());
    assert!(
        !early.allowed && early.reason.contains("has not reported"),
        "{}",
        early.reason
    );
    // The gateway reports the writer created and then deleted, which ends its grants.
    let metadata = json!({"id": "id-1", "name": "writer", "workspace": "default"});
    let created = served.observe("CreateSandbox", json!({"sandbox": {"metadata": metadata}}));
    assert!(created.allowed);
    assert_eq!(created.log_annotations["piecemeal.decision"], "observed");
    // Now the writer is the sandbox with that id, and its policy is in force already.
    // Another sandbox does not speak for it.
    let own = served.evaluate("UpdateConfig", "sandbox", sync.clone());
    assert!(own.allowed);
    assert_eq!(own.log_annotations["piecemeal.decision"], "unaffected");
    let other = served.evaluate_as("UpdateConfig", "sandbox", "id-2", sync.clone());
    assert!(!other.allowed);
    // Neither does a caller of a kind that is not known to be a person.
    assert!(
        !served
            .evaluate_as("UpdateConfig", "supervisor", "", sync.clone())
            .allowed
    );
    let mut wider = sync;
    wider["policy"] = create("writer", &[COLLECTOR])["spec"]["policy"].clone();
    let own = served.evaluate("UpdateConfig", "sandbox", wider);
    assert!(!own.allowed);
    assert_eq!(
        own.reason,
        "PM001: refused by the fleet's information-flow rules"
    );
    assert_eq!(own.log_annotations["piecemeal.revision"], "4");
    let completed = json!({"sandboxId": "id-1", "outcome": "DELETION_OUTCOME_COMPLETED"});
    // Only the service that keeps the sandboxes says when one is gone.
    let foreign = InterceptorEvaluation {
        service: "openshell.v1.SandboxUpdates".into(),
        method: "DeleteSandbox".into(),
        phase: Some(Phase::PostCommit(PostCommitEvaluation {
            committed_response: Some(structure(&completed)),
        })),
        ..Default::default()
    };
    let foreign = served.answer(foreign).unwrap();
    assert_eq!(foreign.log_annotations["piecemeal.decision"], "not-asked");
    let deleted = served.observe("DeleteSandbox", completed);
    assert_eq!(deleted.log_annotations["piecemeal.revision"], "5");
    served.stop();
}

#[test]
fn what_an_interceptor_keeps_is_its_owners_alone() {
    let served = Served::start("private", &["--enforce"]);
    let trace = served.state.join("trace.jsonl");
    assert!(!trace.exists());
    let state = served.stop();
    assert!(!state.join("interceptor.sock").exists());
    let ledger = fs::metadata(state.join("ledger.sqlite")).unwrap();
    assert_eq!(ledger.permissions().mode() & 0o777, 0o600);
    // A state directory others can write to could be given an older ledger.
    fs::set_permissions(&state, fs::Permissions::from_mode(0o750)).unwrap();
    let message = refuses_to_serve(&state, "examples/release/piecemeal.yaml");
    assert!(message.contains("open to other users"), "{message}");
}

/// A ledger that was lost, cut to nothing or put back as it was does not pass for the one that
/// was served.
#[test]
fn an_interceptor_notices_that_its_ledger_is_not_the_one_it_kept() {
    let served = Served::start("kept", &["--enforce"]);
    let made = |served: &Served, name: &str| {
        served.evaluate("CreateSandbox", "user", create(name, &[DOCS]))
    };
    assert!(made(&served, "a").allowed);
    let catalog = "examples/release/piecemeal.yaml";
    let state = served.stop();
    let ledger = state.join("ledger.sqlite");
    let older = fs::read(&ledger).unwrap();

    let flags = ["--enforce", "--catalog", catalog, "--expected-head"];
    let expecting = |head: &str| [&flags[..], &[head]].concat().join(" ");
    let first = head(&state);
    let served = Served::resume(state, &expecting(&first).split(' ').collect::<Vec<_>>());
    assert!(made(&served, "b").allowed);
    let state = served.stop();
    let second = head(&state);
    fs::write(&ledger, older).unwrap();
    let message = refuses_with(&state, &expecting(&second).split(' ').collect::<Vec<_>>());
    assert!(message.contains("not the expected one"), "{message}");

    // A ledger that was being created when the process was killed is an empty file.
    fs::write(&ledger, "").unwrap();
    let lost = refuses_to_serve(&state, catalog);
    assert!(lost.contains("there is no history here"), "{lost}");
    let served = Served::resume(state, &["--create", "--enforce", "--catalog", catalog]);
    assert!(made(&served, "a").allowed);
    served.stop();
}

#[test]
fn an_advisory_interceptor_allows_everything_and_says_what_it_would_refuse() {
    let trace = scratch_ledger("trace").with_file_name("trace.jsonl");
    let served = Served::start("advisory", &["--trace", trace.to_str().unwrap()]);
    let manifest = served.describe(DescribeRequest::default()).unwrap();
    assert_eq!(manifest.failure_policy, "fail_open");

    served.evaluate(
        "CreateSandbox",
        "user",
        create("writer", &[CUSTOMERS, DOCS]),
    );
    let publisher = served.evaluate(
        "CreateSandbox",
        "user",
        create("publisher", &[DOCS, COLLECTOR]),
    );
    assert!(publisher.allowed && publisher.reason.is_empty() && publisher.status_code.is_empty());
    assert_eq!(publisher.log_annotations["piecemeal.decision"], "reject");
    assert_eq!(publisher.log_annotations["piecemeal.mode"], "advisory");
    assert!(publisher.log_annotations["piecemeal.reason"].starts_with("PM001: "));
    let unlisted = served.evaluate("CreateSandbox", "user", create("probe", &["10.0.5.20"]));
    assert!(unlisted.allowed);
    assert_eq!(unlisted.log_annotations["piecemeal.decision"], "unresolved");

    let state = served.stop();
    // A trace holds what sandboxes are given, so one that others can read is not added to.
    fs::set_permissions(&trace, fs::Permissions::from_mode(0o644)).unwrap();
    let flags = [
        "--catalog",
        "examples/release/piecemeal.yaml",
        "--trace",
        trace.to_str().unwrap(),
    ];
    assert!(refuses_with(&state, &flags).contains("open to other users"));
    fs::set_permissions(&trace, fs::Permissions::from_mode(0o600)).unwrap();
    // A state that was lost does not pass for a new one.
    let catalog = "examples/release/piecemeal.yaml";
    let lost = refuses_to_serve(&state.join("elsewhere"), catalog);
    assert!(lost.contains("there is no history here"), "{lost}");
    assert!(!state.join("elsewhere").exists());
    // The other files of the state do not stand in for its ledger.
    let ledger = state.join("ledger.sqlite");
    fs::rename(&ledger, state.join("kept")).unwrap();
    assert!(state.join("lock").exists());
    let lost = refuses_to_serve(&state, catalog);
    assert!(lost.contains("there is no history here"), "{lost}");
    fs::rename(state.join("kept"), &ledger).unwrap();
    let again = Command::new("dist/bin/piecemeal")
        .args(["serve", "--create", "--catalog", catalog, "--state"])
        .arg(&state)
        .output()
        .unwrap();
    assert_eq!(again.status.code(), Some(2));
    // What was recorded while nothing was enforced knows less than the fleet does.
    let message = refuses_to_serve(&state, "examples/release/piecemeal.yaml");
    assert!(message.contains("started in advisory mode"), "{message}");
    let traced: Vec<Value> = fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(traced.len(), 3);
    assert_eq!(traced[1]["decision"], "reject");
    assert_eq!(traced[1]["allowed"], true);
    assert_eq!(traced[1]["operation"]["name"], "publisher");
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&trace).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
}

/// An operator who trusts a host that a sandbox uses stops the interceptor, puts the new
/// catalog to the history, and starts it again on the ledger that results.
#[test]
fn a_served_ledger_is_decided_again_under_another_catalog() {
    let catalog = "examples/release/piecemeal.yaml";
    let served = Served::start("rebased", &["--enforce"]);
    let agent = |served: &Served, hosts: &[&str]| {
        served.evaluate("CreateSandbox", "user", create("agent", hosts))
    };
    assert!(agent(&served, &["pypi.org"]).allowed);
    assert!(!agent(&served, &["pypi.org", CUSTOMERS]).allowed);
    let reader = served.evaluate("CreateSandbox", "user", create("reader", &[DOCS]));
    assert!(reader.allowed);
    let metadata = json!({"id": "id-7", "name": "reader", "workspace": "default"});
    served.observe("CreateSandbox", json!({"sandbox": {"metadata": metadata}}));

    let trusting = served.state.join("trusting.yaml");
    let listed = fs::read_to_string(catalog).unwrap();
    fs::write(
        &trusting,
        listed.replace("trusted:", "trusted:\n  - https://pypi.org"),
    )
    .unwrap();
    let rebase = |state: &Path| {
        Command::new("dist/bin/piecemeal")
            .args(["rebase", "--catalog", trusting.to_str().unwrap(), "--state"])
            .arg(state)
            .output()
            .unwrap()
    };
    // One interceptor serves a state, held by a lock and not by the socket's file.
    let config = "examples/release/piecemeal.yaml";
    fs::rename(served.socket(), served.state.join("moved.sock")).unwrap();
    let second = refuses_to_serve(&served.state, config);
    assert!(
        second.contains("an interceptor is serving this state"),
        "{second}"
    );
    fs::rename(served.state.join("moved.sock"), served.socket()).unwrap();
    let serving = rebase(&served.state);
    assert_eq!(serving.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&serving.stderr).contains("Stop it first"));

    let state = served.stop();
    // What a rebase that was cut short left behind is cleared away by the next.
    fs::write(state.join("ledger.sqlite.rebased"), "").unwrap();
    // A file that happens to have the name the ledger is kept under is not taken for it.
    let ledger = state.join("ledger.sqlite");
    let backup = format!("ledger.sqlite.{}", &head(&state)[..12]);
    fs::write(state.join(&backup), "something else").unwrap();
    let blocked = rebase(&state);
    assert_eq!(blocked.status.code(), Some(2));
    let blocked = String::from_utf8_lossy(&blocked.stderr).into_owned();
    assert!(blocked.contains(&backup), "{blocked}");
    let before = fs::read(&ledger).unwrap();
    fs::remove_file(state.join(&backup)).unwrap();
    // Nor is a link, which would lead to the new ledger once that is in its place.
    std::os::unix::fs::symlink("ledger.sqlite", state.join(&backup)).unwrap();
    assert_eq!(rebase(&state).status.code(), Some(2));
    assert_eq!(fs::read(&ledger).unwrap(), before);
    fs::remove_file(state.join(&backup)).unwrap();
    let decided = rebase(&state);
    let said = String::from_utf8_lossy(&decided.stdout);
    assert!(
        decided.status.success(),
        "{}",
        String::from_utf8_lossy(&decided.stderr)
    );
    assert!(said.contains("Decided 4 entries again"), "{said}");
    assert_eq!(fs::read(state.join(&backup)).unwrap(), before);
    assert_ne!(fs::read(&ledger).unwrap(), before);

    // Under the old catalog the new ledger is another fleet's, and is not served.
    let message = refuses_to_serve(&state, catalog);
    assert!(
        message.contains("started with another catalog"),
        "{message}"
    );

    let again = Served::resume(
        state,
        &["--enforce", "--catalog", trusting.to_str().unwrap()],
    );
    assert!(agent(&again, &["pypi.org", CUSTOMERS]).allowed);
    // The record of names followed the ledger, so the reader's deletion ends its grants.
    let gone = json!({"sandboxId": "id-7", "outcome": "DELETION_OUTCOME_COMPLETED"});
    let ended = again.observe("DeleteSandbox", gone);
    assert!(ended.log_annotations.contains_key("piecemeal.revision"));
    again.stop();
}
