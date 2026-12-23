use crate::support::command::installed;
use crate::support::gateway::{create, policy, update};
use crate::support::served::{Served, structure};
use crate::support::{CATALOG_PATH, COLLECTOR, CUSTOMERS, DOCS, scratch_ledger};
use piecemeal::openshell::proto::interceptor_evaluation::Phase;
use piecemeal::openshell::proto::{
    DescribeRequest, GatewayInterceptorPhase, InterceptorEvaluation, PeerMetadata,
    PostCommitEvaluation, ProtocolVersion, ValidateEvaluation, from_json,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn refuses_to_serve(state: &Path, catalog: &str) -> String {
    refuses_with(state, &["--catalog", catalog])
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
    serde_json::from_slice(
        &Command::new(env!("CARGO_BIN_EXE_piecemeal"))
            .args(["status", "--json", "--state"])
            .arg(state)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
}

#[test]
fn describes_bindings() {
    let served = Served::start("described", &[]);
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
        let binding = manifest
            .bindings
            .iter()
            .find(|binding| binding.id == method)
            .unwrap();
        (binding.phases.clone(), binding.failure_policy.clone())
    };
    assert_eq!(
        phases("CreateSandbox"),
        (phases_of(&[P::Validate]), "fail_closed".into())
    );
    assert_eq!(
        phases("UpdateConfig"),
        (phases_of(&[P::Validate]), "fail_closed".into())
    );
    assert_eq!(
        phases("ImportProviderProfiles"),
        (
            phases_of(&[P::ModifyOperation, P::Validate]),
            "fail_closed".into()
        )
    );
    assert_eq!(manifest.bindings.len(), 10);
    let observing = served.state.join("observer.sock");
    let reported = served.describe_at(&observing, DescribeRequest::default());
    let reported = reported.unwrap();
    assert_eq!(reported.failure_policy, "fail_open");
    for binding in &reported.bindings {
        assert_eq!(binding.phases, phases_of(&[P::PostCommit]));
        assert_eq!(binding.failure_policy, "fail_open");
    }
    assert_eq!(reported.bindings.len(), 4);
    let extension = manifest.extension.unwrap();
    assert_eq!(extension.protocol_version.unwrap().major, 1);
    assert_eq!(
        extension.supported_capabilities,
        ["openshell.gateway-interceptor.contract"]
    );
    served.stop();
}

#[test]
fn rejects_unmet_requirements() {
    let served = Served::start("unmet", &[]);
    let gateway = |major: u32, required: &[&str]| DescribeRequest {
        gateway: Some(PeerMetadata {
            protocol_version: Some(ProtocolVersion { major, minor: 3 }),
            required_capabilities: required
                .iter()
                .map(std::string::ToString::to_string)
                .collect(),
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
fn annotates_imports_and_answers_probes() {
    let served = Served::start("labelled", &[]);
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

#[test]
fn redacts_refusals() {
    let served = Served::start("refusals", &[]);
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
         default/writer → docs → default/publisher → release-collector. Asking again changes \
         nothing. An operator can see where each step came from, with piecemeal explain 3"
    );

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
    let open = served.evaluate(
        "CreateSandbox",
        "user",
        create("leaky", &[CUSTOMERS, "example.com", "pypi.org"]),
    );
    assert_eq!(
        open.reason,
        "PM001: this would let customer-data reach public: customer-data → default/leaky → \
         public. public here is example.com:443, pypi.org:443. Asking again changes nothing. An \
         operator can see where each step came from, with piecemeal explain 4"
    );
    let mut elsewhere = create("publisher", &[DOCS, COLLECTOR]);
    elsewhere["workspaceScope"]["workspace"] = json!("partners");
    let elsewhere = served.evaluate("CreateSandbox", "user", elsewhere);
    assert_eq!(
        elsewhere.reason,
        "PM001: this would let customer-data reach release-collector: customer-data → \
         a sandbox of another workspace → docs → partners/publisher → release-collector. \
         Asking again changes nothing. An operator can see where each step came from, with \
         piecemeal explain 5"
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
fn rejects_unbound_phases() {
    let served = Served::start("unasked", &[]);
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
    other.phase = None;
    let unasked = served.answer(other);
    assert_eq!(unasked.unwrap_err().code(), tonic::Code::InvalidArgument);
    served.stop();
}

#[test]
fn refusal_names_public_hosts_only_when_asked_for() {
    let served = Served::start("earlier", &[]);
    let open = served.evaluate("CreateSandbox", "user", create("builder", &["pypi.org"]));
    assert!(open.allowed);
    let metadata = json!({"id": "id-1", "name": "builder", "workspace": "default"});
    assert!(
        served
            .observe("CreateSandbox", json!({"sandbox": {"metadata": metadata}}))
            .allowed
    );
    let swap = update("builder", json!({"policy": policy(&[CUSTOMERS])}));
    let swapped = served.evaluate("UpdateConfig", "user", swap);
    assert!(
        swapped
            .reason
            .contains("customer-data → default/builder → public. Asking again"),
        "{}",
        swapped.reason
    );
    served.stop();
}

#[test]
fn sandbox_may_change_itself() {
    let served = Served::start("speaking", &[]);
    let writer = served.evaluate(
        "CreateSandbox",
        "user",
        create("writer", &[CUSTOMERS, DOCS]),
    );
    assert!(writer.allowed);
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
    let metadata = json!({"id": "id-1", "name": "writer", "workspace": "default"});
    let created = served.observe("CreateSandbox", json!({"sandbox": {"metadata": metadata}}));
    assert!(created.allowed);
    assert_eq!(created.log_annotations["piecemeal.decision"], "observed");
    let own = served.evaluate("UpdateConfig", "sandbox", sync.clone());
    assert!(own.allowed);
    assert_eq!(own.log_annotations["piecemeal.decision"], "unaffected");
    let other = served.evaluate_as("UpdateConfig", "sandbox", "id-2", sync.clone());
    assert!(!other.allowed);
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
fn state_is_private() {
    let served = Served::start("private", &[]);
    let trace = served.state.join("trace.jsonl");
    assert!(!trace.exists());
    let state = served.stop();
    assert!(!state.join("interceptor.sock").exists());
    let ledger = fs::metadata(state.join("ledger.sqlite")).unwrap();
    assert_eq!(ledger.permissions().mode() & 0o777, 0o600);
    fs::set_permissions(&state, fs::Permissions::from_mode(0o750)).unwrap();
    let message = refuses_to_serve(&state, CATALOG_PATH);
    assert!(message.contains("open to other users"), "{message}");
}

#[test]
fn detects_replaced_ledger() {
    let served = Served::start("kept", &[]);
    let made = |served: &Served, name: &str| {
        served.evaluate("CreateSandbox", "user", create(name, &[DOCS]))
    };
    assert!(made(&served, "a").allowed);
    let catalog = CATALOG_PATH;
    let state = served.stop();
    let ledger = state.join("ledger.sqlite");
    let older = fs::read(&ledger).unwrap();

    let flags = ["--catalog", catalog, "--expected-head"];
    let expecting = |head: &str| [&flags[..], &[head]].concat().join(" ");
    let first = head(&state);
    let served = Served::resume(state, &expecting(&first).split(' ').collect::<Vec<_>>());
    assert!(made(&served, "b").allowed);
    let state = served.stop();
    let second = head(&state);
    fs::write(&ledger, older).unwrap();
    let message = refuses_with(&state, &expecting(&second).split(' ').collect::<Vec<_>>());
    assert!(message.contains("not the expected one"), "{message}");

    fs::write(&ledger, "").unwrap();
    let lost = refuses_to_serve(&state, catalog);
    assert!(lost.contains("there is no history here"), "{lost}");
    let served = Served::resume(state, &["--create", "--catalog", catalog]);
    assert!(made(&served, "a").allowed);
    served.stop();
}

#[test]
fn advisory_mode_only_logs() {
    let trace = scratch_ledger("trace").with_file_name("trace.jsonl");
    let served = Served::start(
        "advisory",
        &["--advisory", "--trace", trace.to_str().unwrap()],
    );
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
    fs::set_permissions(&trace, fs::Permissions::from_mode(0o644)).unwrap();
    let flags = [
        "--catalog",
        CATALOG_PATH,
        "--trace",
        trace.to_str().unwrap(),
    ];
    assert!(refuses_with(&state, &flags).contains("open to other users"));
    fs::set_permissions(&trace, fs::Permissions::from_mode(0o600)).unwrap();
    let catalog = CATALOG_PATH;
    let lost = refuses_to_serve(&state.join("elsewhere"), catalog);
    assert!(lost.contains("there is no history here"), "{lost}");
    assert!(!state.join("elsewhere").exists());
    let ledger = state.join("ledger.sqlite");
    fs::rename(&ledger, state.join("kept")).unwrap();
    assert!(state.join("lock").exists());
    let lost = refuses_to_serve(&state, catalog);
    assert!(lost.contains("there is no history here"), "{lost}");
    fs::rename(state.join("kept"), &ledger).unwrap();
    assert_eq!(
        Command::new(env!("CARGO_BIN_EXE_piecemeal"))
            .args(["serve", "--create", "--catalog", catalog, "--state"])
            .arg(&state)
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
    let again = Served::resume(state, &["--catalog", catalog]);
    let manifest = again.describe(DescribeRequest::default()).unwrap();
    assert_eq!(manifest.failure_policy, "fail_open");
    again.stop();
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

#[test]
fn rebases_served_ledger() {
    let catalog = CATALOG_PATH;
    let served = Served::start("rebased", &[]);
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
        Command::new(env!("CARGO_BIN_EXE_piecemeal"))
            .args(["rebase", "--catalog", trusting.to_str().unwrap(), "--state"])
            .arg(state)
            .output()
            .unwrap()
    };
    let config = CATALOG_PATH;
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
    fs::write(state.join("ledger.sqlite.rebased"), "").unwrap();
    let ledger = state.join("ledger.sqlite");
    let backup = format!("ledger.sqlite.{}", &head(&state)[..12]);
    fs::write(state.join(&backup), "something else").unwrap();
    let blocked = rebase(&state);
    assert_eq!(blocked.status.code(), Some(2));
    let blocked = String::from_utf8_lossy(&blocked.stderr).into_owned();
    assert!(blocked.contains(&backup), "{blocked}");
    let before = fs::read(&ledger).unwrap();
    fs::remove_file(state.join(&backup)).unwrap();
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

    let message = refuses_to_serve(&state, catalog);
    assert!(
        message.contains("started with another catalog"),
        "{message}"
    );

    let again = Served::resume(state, &["--catalog", trusting.to_str().unwrap()]);
    assert!(agent(&again, &["pypi.org", CUSTOMERS]).allowed);
    let gone = json!({"sandboxId": "id-7", "outcome": "DELETION_OUTCOME_COMPLETED"});
    let ended = again.observe("DeleteSandbox", gone);
    assert!(ended.log_annotations.contains_key("piecemeal.revision"));
    again.stop();
}

#[test]
fn writes_gateway_config() {
    let enforcing = include_str!("../fixtures/openshell/gateway.toml");
    for (flags, failure_policy) in [(&[][..], "fail_closed"), (&["--advisory"], "fail_open")] {
        let served = Served::start("configured", flags);
        let state = fs::canonicalize(&served.state).unwrap();
        let config = state.join("gateway.toml");
        let expected = enforcing
            .replace("/var/lib/piecemeal", state.to_str().unwrap())
            .replace("fail_closed", failure_policy);
        assert_eq!(fs::read_to_string(&config).unwrap(), expected);
        let mode = fs::metadata(&config).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // What the gateway checks under binding_policy = "exact".
        for (socket, bindings) in registered(&expected) {
            let manifest = served.describe_at(Path::new(&socket), DescribeRequest::default());
            let declared: Bindings = manifest
                .unwrap()
                .bindings
                .iter()
                .map(|binding| {
                    let rpc = binding.selector.as_ref().unwrap().rpc.clone();
                    let phases = binding.phases.iter().map(|phase| {
                        let phase = GatewayInterceptorPhase::try_from(*phase).unwrap();
                        let name = phase
                            .as_str_name()
                            .trim_start_matches("GATEWAY_INTERCEPTOR_PHASE_");
                        name.to_ascii_lowercase()
                    });
                    (rpc, phases.collect())
                })
                .collect();
            assert_eq!(declared, bindings, "{socket}");
        }
        served.stop();
    }
}

/// Each registration's socket and bindings, from the lines `registration` writes.
type Bindings = BTreeSet<(String, Vec<String>)>;

fn registered(config: &str) -> Vec<(String, Bindings)> {
    let quoted = |line: &str| {
        line.split('"')
            .skip(1)
            .step_by(2)
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let mut registered: Vec<(String, Bindings)> = Vec::new();
    let mut rpc = String::new();
    for line in config.lines() {
        if let Some(endpoint) = line.strip_prefix("grpc_endpoint = \"unix://") {
            registered.push((endpoint.trim_end_matches('"').to_string(), BTreeSet::new()));
        } else if line.starts_with("rpc = ") {
            rpc = quoted(line).remove(0);
        } else if line.starts_with("phases = ") {
            let (_, bindings) = registered.last_mut().unwrap();
            bindings.insert((rpc.clone(), quoted(line)));
        }
    }
    registered
}
