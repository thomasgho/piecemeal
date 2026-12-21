//! The installed interceptor, asked over its socket as a gateway would.

use super::command::installed;
use super::scratch_ledger;
use hyper_util::rt::TokioIo;
use piecemeal::openshell::wire::{
    InterceptorEvaluation, InterceptorResult, ModifyOperationEvaluation, Phase,
    PostCommitEvaluation, SERVICE, ValidateEvaluation,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::net::UnixStream;
use tokio::runtime::Runtime;
use tonic::codegen::http::uri::PathAndQuery;
use tonic::transport::{Endpoint, Uri};

pub struct Served {
    child: Child,
    pub state: PathBuf,
    runtime: Runtime,
}

impl Served {
    pub fn start(name: &str, flags: &[&str]) -> Self {
        let state = scratch_ledger(name).with_file_name("state");
        let mut args = vec!["--create", "--catalog", "examples/release/piecemeal.yaml"];
        args.extend(flags);
        Self::resume(state, &args)
    }

    /// Serves a state directory as it is.
    pub fn resume(state: PathBuf, flags: &[&str]) -> Self {
        let child = Command::new(installed())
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

    pub fn socket(&self) -> PathBuf {
        self.state.join("interceptor.sock")
    }

    pub fn call<Request, Response>(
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

    pub fn evaluate(&self, method: &str, kind: &str, operation: Value) -> InterceptorResult {
        self.evaluate_as(method, kind, "id-1", operation)
    }

    /// Asks as a gateway does for a caller of some kind. It says which sandbox asks.
    pub fn evaluate_as(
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
    pub fn modify(&self, method: &str, operation: Value) -> InterceptorResult {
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
    pub fn observe(&self, method: &str, response: Value) -> InterceptorResult {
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

    pub fn stop(mut self) -> PathBuf {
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

pub fn structure(value: &Value) -> prost_types::Struct {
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
