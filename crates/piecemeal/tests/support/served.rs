use super::command::installed;
use super::scratch_ledger;
use piecemeal::openshell::proto::gateway_interceptor_client::GatewayInterceptorClient;
use piecemeal::openshell::proto::interceptor_evaluation::Phase;
use piecemeal::openshell::proto::{
    DescribeRequest, InterceptorEvaluation, InterceptorManifest, InterceptorResult,
    ModifyOperationEvaluation, PostCommitEvaluation, ValidateEvaluation, from_json,
};
use prost_types::value::Kind;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tonic::Status;
use tonic::transport::Channel;

pub struct Served {
    child: Child,
    pub state: PathBuf,
    runtime: Runtime,
}

impl Served {
    pub fn start(name: &str, flags: &[&str]) -> Self {
        let state = scratch_ledger(name).with_file_name("state");
        let mut args = vec!["--create", "--catalog", super::CATALOG_PATH];
        args.extend(flags);
        Self::resume(state, &args)
    }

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

    async fn client(&self) -> GatewayInterceptorClient<Channel> {
        Self::client_at(&self.socket()).await
    }

    async fn client_at(socket: &Path) -> GatewayInterceptorClient<Channel> {
        let address = format!("unix://{}", socket.display());
        GatewayInterceptorClient::connect(address).await.unwrap()
    }

    pub fn describe(&self, request: DescribeRequest) -> Result<InterceptorManifest, Status> {
        self.describe_at(&self.socket(), request)
    }

    /// Asks the socket a gateway would, by its path in the registration.
    pub fn describe_at(
        &self,
        socket: &Path,
        request: DescribeRequest,
    ) -> Result<InterceptorManifest, Status> {
        self.runtime.block_on(async {
            let answer = Self::client_at(socket).await.describe(request).await;
            answer.map(tonic::Response::into_inner)
        })
    }

    pub fn answer(&self, evaluation: InterceptorEvaluation) -> Result<InterceptorResult, Status> {
        self.runtime.block_on(async {
            let answer = self.client().await.evaluate(evaluation).await;
            answer.map(tonic::Response::into_inner)
        })
    }

    pub fn evaluate(&self, method: &str, kind: &str, operation: Value) -> InterceptorResult {
        self.evaluate_as(method, kind, "id-1", operation)
    }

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
                ..Default::default()
            })),
        };
        self.answer(evaluation).unwrap()
    }

    pub fn modify(&self, method: &str, operation: Value) -> InterceptorResult {
        let evaluation = InterceptorEvaluation {
            service: "openshell.v1.OpenShell".into(),
            method: method.into(),
            phase: Some(Phase::ModifyOperation(ModifyOperationEvaluation {
                proposed_operation: Some(structure(&operation)),
            })),
            ..Default::default()
        };
        self.answer(evaluation).unwrap()
    }

    pub fn observe(&self, method: &str, response: Value) -> InterceptorResult {
        let evaluation = InterceptorEvaluation {
            service: "openshell.v1.OpenShell".into(),
            method: method.into(),
            phase: Some(Phase::PostCommit(PostCommitEvaluation {
                committed_response: Some(structure(&response)),
            })),
            ..Default::default()
        };
        self.answer(evaluation).unwrap()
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
    match from_json(value).kind {
        Some(Kind::StructValue(fields)) => fields,
        other => panic!("{other:?}"),
    }
}
