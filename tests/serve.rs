//! The installed command as an interceptor, asked over its socket as a gateway would.

use hyper_util::rt::TokioIo;
use piecemeal::openshell::wire::{
    DescribeRequest, InterceptorEvaluation, InterceptorManifest, InterceptorResult, MODIFY,
    ModifyOperationEvaluation, POST_COMMIT, PeerMetadata, Phase, PostCommitEvaluation,
    ProtocolVersion, SERVICE, VALIDATE, ValidateEvaluation, value,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::net::UnixStream;
use tokio::runtime::Runtime;
use tonic::codegen::http::uri::PathAndQuery;
use tonic::transport::{Endpoint, Uri};

const DOCS: &str = "docs.internal.test";
const CUSTOMERS: &str = "customers.internal.test";
const COLLECTOR: &str = "collector.public.test";

struct Served {
    child: Child,
    state: PathBuf,
    runtime: Runtime,
}

impl Served {
    fn start(name: &str, flags: &[&str]) -> Self {
        let state = std::env::temp_dir().join(format!("piecemeal-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&state);
        let mut args = vec!["--create", "--config", "examples/release/piecemeal.yaml"];
        args.extend(flags);
        Self::resume(state, &args)
    }

    /// Serves a state directory as it is.
    fn resume(state: PathBuf, flags: &[&str]) -> Self {
        let child = Command::new(fs::canonicalize("dist/bin/piecemeal").unwrap())
            .args(["serve", "--state"])
            .arg(&state)
            .args(flags)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let served = Self {
            child,
            state,
            runtime: Runtime::new().unwrap(),
        };
        let started = Instant::now();
        while !served.socket().exists() {
            assert!(started.elapsed() < Duration::from_secs(10), "no socket");
            std::thread::sleep(Duration::from_millis(20));
        }
        served
    }

    fn socket(&self) -> PathBuf {
        self.state.join("interceptor.sock")
    }

    fn call<Request, Response>(
        &self,
        method: &str,
        request: Request,
    ) -> Result<Response, tonic::Status>
    where
        Request: prost::Message + 'static,
        Response: prost::Message + Default + 'static,
    {
        let socket = self.socket();
        let path: PathAndQuery = format!("/{SERVICE}/{method}").parse().unwrap();
        self.runtime.block_on(async move {
            let connect = tower::service_fn(move |_: Uri| {
                let socket = socket.clone();
                async move { UnixStream::connect(socket).await.map(TokioIo::new) }
            });
            let endpoint = Endpoint::from_static("http://interceptor.invalid");
            let channel = endpoint.connect_with_connector(connect).await.unwrap();
            let mut client = tonic::client::Grpc::new(channel);
            client.ready().await.unwrap();
            let codec = tonic_prost::ProstCodec::default();
            let response = client
                .unary(tonic::Request::new(request), path, codec)
                .await;
            response.map(tonic::Response::into_inner)
        })
    }

    fn evaluate(&self, method: &str, kind: &str, operation: Value) -> InterceptorResult {
        self.evaluate_as(method, kind, "id-1", operation)
    }

    /// Asks as a gateway does for a caller of some kind. It says which sandbox asks.
    fn evaluate_as(
        &self,
        method: &str,
        kind: &str,
        id: &str,
        operation: Value,
    ) -> InterceptorResult {
        let evaluation = InterceptorEvaluation {
            interceptor_name: "piecemeal".into(),
            binding_id: method.into(),
            service: "openshell.v1.OpenShell".into(),
            method: method.into(),
            principal: BTreeMap::from([
                ("kind".to_string(), kind.to_string()),
                ("sandbox_id".to_string(), id.to_string()),
            ]),
            phase: Some(Phase::Validate(ValidateEvaluation {
                proposed_operation: Some(structure(&operation)),
            })),
        };
        self.call("Evaluate", evaluation).unwrap()
    }

    /// Lets the interceptor change an operation before it is asked to decide on it.
    fn modify(&self, method: &str, operation: Value) -> InterceptorResult {
        let evaluation = InterceptorEvaluation {
            service: "openshell.v1.OpenShell".into(),
            method: method.into(),
            phase: Some(Phase::ModifyOperation(ModifyOperationEvaluation {
                proposed_operation: Some(structure(&operation)),
            })),
            ..Default::default()
        };
        self.call("Evaluate", evaluation).unwrap()
    }

    /// What the gateway reports once it has committed an operation.
    fn observe(&self, method: &str, response: Value) -> InterceptorResult {
        let evaluation = InterceptorEvaluation {
            service: "openshell.v1.OpenShell".into(),
            method: method.into(),
            phase: Some(Phase::PostCommit(PostCommitEvaluation {
                committed_response: Some(structure(&response)),
            })),
            ..Default::default()
        };
        self.call("Evaluate", evaluation).unwrap()
    }

    fn stop(mut self) -> PathBuf {
        let pid = self.child.id().to_string();
        assert!(
            Command::new("kill")
                .args(["-TERM", &pid])
                .status()
                .unwrap()
                .success()
        );
        assert!(self.child.wait().unwrap().success());
        self.state.clone()
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn structure(value: &Value) -> prost_types::Struct {
    fn field(value: &Value) -> prost_types::Value {
        use prost_types::value::Kind;
        let kind = match value {
            Value::Null => Kind::NullValue(0),
            Value::Bool(flag) => Kind::BoolValue(*flag),
            Value::Number(number) => Kind::NumberValue(number.as_f64().unwrap()),
            Value::String(text) => Kind::StringValue(text.clone()),
            Value::Array(items) => Kind::ListValue(prost_types::ListValue {
                values: items.iter().map(field).collect(),
            }),
            Value::Object(_) => Kind::StructValue(structure(value)),
        };
        prost_types::Value { kind: Some(kind) }
    }
    let fields = value.as_object().unwrap().iter();
    prost_types::Struct {
        fields: fields
            .map(|(name, value)| (name.clone(), field(value)))
            .collect(),
    }
}

fn create(name: &str, hosts: &[&str]) -> Value {
    let endpoints: Vec<_> = hosts
        .iter()
        .map(|host| json!({"host": host, "port": 443.0}))
        .collect();
    json!({
        "name": name,
        "workspaceScope": {"workspace": "default"},
        "spec": {"policy": {"version": 1.0, "networkPolicies": {"r": {"endpoints": endpoints}}}},
    })
}

/// What `serve --enforce` says when it refuses to start. One that starts instead is
/// stopped, so that a fault fails the test and does not hang it.
fn refuses_to_serve(state: &Path, catalog: &str) -> String {
    let mut child = Command::new("dist/bin/piecemeal")
        .args(["serve", "--enforce", "--config", catalog, "--state"])
        .arg(state)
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

fn revision(state: &Path) -> Value {
    status(state)["revision"].clone()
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
fn an_enforcing_interceptor_denies_what_it_rejects_or_cannot_classify() {
    let served = Served::start("enforcing", &["--enforce"]);

    let manifest: InterceptorManifest =
        served.call("Describe", DescribeRequest::default()).unwrap();
    assert_eq!(manifest.name, "piecemeal");
    assert_eq!(manifest.failure_policy, "fail_closed");
    let bound: Vec<_> = manifest
        .bindings
        .iter()
        .map(|binding| binding.selector.as_ref().unwrap().rpc.as_str())
        .collect();
    assert!(bound.contains(&"openshell.v1.OpenShell/CreateSandbox"));
    assert!(bound.contains(&"openshell.v1.OpenShell/UpdateConfig"));
    let phases = |method: &str| {
        let named =
            |binding: &&piecemeal::openshell::wire::InterceptorBinding| binding.id == method;
        let binding = manifest.bindings.iter().find(named).unwrap();
        (binding.phases.clone(), binding.failure_policy.clone())
    };
    assert_eq!(
        phases("CreateSandbox"),
        (vec![VALIDATE, POST_COMMIT], "fail_closed".into())
    );
    assert_eq!(
        phases("UpdateConfig"),
        (vec![VALIDATE], "fail_closed".into())
    );
    assert_eq!(
        phases("ImportProviderProfiles"),
        (vec![MODIFY, VALIDATE, POST_COMMIT], "fail_closed".into())
    );
    assert_eq!(
        phases("DeleteSandbox"),
        (vec![POST_COMMIT], "fail_open".into())
    );
    assert_eq!(manifest.bindings.len(), 11);

    // An import is made to say which profile it is of, which its report does not.
    let import = json!({"workspaceScope": {"workspace": "team"},
        "profiles": [{"profile": {"id": "git", "annotations": {"own": "1"}}}]});
    let refused = served.evaluate("ImportProviderProfiles", "user", import.clone());
    assert!(
        !refused.allowed && refused.reason.contains("is not labelled"),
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
    assert_eq!(patch.value, Some(value(&labelled)));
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
    let extension = manifest.extension.unwrap();
    assert_eq!(extension.protocol_version.unwrap().major, 1);
    assert_eq!(
        extension.supported_capabilities,
        ["openshell.gateway-interceptor.contract"]
    );

    let writer = served.evaluate(
        "CreateSandbox",
        "user",
        create("writer", &[CUSTOMERS, DOCS]),
    );
    assert!(writer.allowed && writer.reason.is_empty() && writer.status_code.is_empty());
    assert_eq!(writer.log_annotations["piecemeal.decision"], "approve");
    assert_eq!(writer.log_annotations["piecemeal.revision"], "2");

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

    let mut other = InterceptorEvaluation {
        service: "openshell.v1.SandboxUpdates".into(),
        method: "UpdateSandbox".into(),
        principal: BTreeMap::from([("kind".to_string(), "user".to_string())]),
        phase: Some(Phase::Validate(ValidateEvaluation::default())),
        ..Default::default()
    };
    let foreign: InterceptorResult = served.call("Evaluate", other.clone()).unwrap();
    assert!(
        !foreign.allowed && foreign.reason.contains("not a service"),
        "{}",
        foreign.reason
    );
    // A phase that is not bound is not answered, so that the gateway does not go on.
    other.phase = None;
    let unasked: Result<InterceptorResult, _> = served.call("Evaluate", other);
    assert_eq!(unasked.unwrap_err().code(), tonic::Code::InvalidArgument);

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
    assert_eq!(own.log_annotations["piecemeal.revision"], "7");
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
    let foreign: InterceptorResult = served.call("Evaluate", foreign).unwrap();
    assert_eq!(foreign.log_annotations["piecemeal.decision"], "not-asked");
    let deleted = served.observe("DeleteSandbox", completed);
    assert_eq!(deleted.log_annotations["piecemeal.revision"], "8");

    // A gateway that needs what this interceptor does not offer is told so.
    let gateway = |major: u32, required: &[&str]| DescribeRequest {
        gateway: Some(PeerMetadata {
            protocol_version: Some(ProtocolVersion { major, minor: 3 }),
            required_capabilities: required.iter().map(|needed| needed.to_string()).collect(),
            ..Default::default()
        }),
    };
    let contract = "openshell.gateway-interceptor.contract";
    let described: Result<InterceptorManifest, _> =
        served.call("Describe", gateway(1, &[contract]));
    assert_eq!(described.unwrap().name, "piecemeal");
    for unmet in [gateway(1, &[contract, "openshell.other"]), gateway(2, &[])] {
        let refused: Result<InterceptorManifest, _> = served.call("Describe", unmet);
        assert_eq!(refused.unwrap_err().code(), tonic::Code::FailedPrecondition);
    }

    let missing: Result<InterceptorResult, _> = served.call("Explain", DescribeRequest::default());
    assert_eq!(missing.unwrap_err().code(), tonic::Code::Unimplemented);

    let trace = served.state.join("trace.jsonl");
    assert!(!trace.exists());
    let state = served.stop();
    assert!(!state.join("interceptor.sock").exists());
    // The start is an entry, the create that was refused twice is one, as are each leak,
    // the gateway's report of the writer and its deletion.
    assert_eq!(revision(&state), 8);
    // What is kept names every sandbox, so it is its owner's alone.
    let mode = fs::metadata(state.join("ledger.sqlite"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    // A state directory others can write to could be given an older ledger.
    fs::set_permissions(&state, fs::Permissions::from_mode(0o750)).unwrap();
    let message = refuses_to_serve(&state, "examples/release/piecemeal.yaml");
    assert!(message.contains("open to other users"), "{message}");
}

#[test]
fn an_advisory_interceptor_allows_everything_and_says_what_it_would_refuse() {
    let trace = std::env::temp_dir().join(format!("piecemeal-{}-trace.jsonl", std::process::id()));
    let _ = fs::remove_file(&trace);
    let served = Served::start("advisory", &["--trace", trace.to_str().unwrap()]);
    let manifest: InterceptorManifest =
        served.call("Describe", DescribeRequest::default()).unwrap();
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
        .args(["serve", "--create", "--config", catalog, "--state"])
        .arg(&state)
        .output()
        .unwrap();
    assert_eq!(again.status.code(), Some(2));
    // What was recorded while nothing was enforced knows less than the fleet does.
    let message = refuses_to_serve(&state, "examples/release/piecemeal.yaml");
    assert!(message.contains("started without enforcing"), "{message}");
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
    let _ = fs::remove_file(&trace);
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
        &["--enforce", "--config", trusting.to_str().unwrap()],
    );
    assert!(agent(&again, &["pypi.org", CUSTOMERS]).allowed);
    // The record of names followed the ledger, so the reader's deletion ends its grants.
    let gone = json!({"sandboxId": "id-7", "outcome": "DELETION_OUTCOME_COMPLETED"});
    let ended = again.observe("DeleteSandbox", gone);
    assert!(ended.log_annotations.contains_key("piecemeal.revision"));
    again.stop();
}
