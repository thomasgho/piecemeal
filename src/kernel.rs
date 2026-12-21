mod process;
mod protocol;
mod session;

use crate::Plan;
use crate::error::{self, Error, Result};
use crate::node::Edge;
use protocol::Request;
use serde::{Deserialize, Serialize};
pub use session::Session;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const PROTOCOL: &str = "piecemeal/1";

const PINNED: Option<&str> = option_env!("PIECEMEAL_KERNEL_SHA256");
const MAX_KERNEL: u64 = 64 * 1024 * 1024;

const _: () = assert!(
    match PINNED {
        Some(digest) => digest.len() == 64,
        None => cfg!(debug_assertions),
    },
    "a release build needs PIECEMEAL_KERNEL_SHA256, which make build sets"
);

const KNOWN_LEAK: &str = "version: 1
sources: [secret]
sinks: [public, mirror]
nodes: [worker]
steps:
  - add: [[secret, worker]]
  - add: [[worker, public], [public, mirror]]
";

const STEP_ALLOWANCE: Duration = Duration::from_millis(20);

#[derive(Clone)]
pub struct Kernel {
    path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Approve(Vec<String>),
    Reject(Vec<String>),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub decisions: Vec<Decision>,
    pub grants: Vec<Edge>,
    pub exposed: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReplayAnswer {
    Decided(Outcome),
    Diverged { revision: usize, decision: Decision },
}

impl Kernel {
    pub fn at_path(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn bundled() -> Result<Self> {
        let executable = env::current_exe()
            .and_then(|path| path.canonicalize())
            .map_err(Error::kernel)?;
        let root = executable
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| Error::kernel("cannot locate installation directory"))?;
        Ok(Self {
            path: root.join("libexec/piecemeal/kernel"),
        })
    }

    fn verify(&self) -> Result<()> {
        let Some(pinned) = PINNED else { return Ok(()) };
        let path = self.path.display();
        let unreadable =
            |error: std::io::Error| Error::kernel(format!("cannot read {path}: {error}"));
        let file = File::open(&self.path).map_err(unreadable)?;
        let mut program = Vec::new();
        let mut limited = file.take(MAX_KERNEL + 1);
        let size = limited.read_to_end(&mut program).map_err(unreadable)?;
        if size as u64 <= MAX_KERNEL && crate::hex(&Sha256::digest(&program)) == pinned {
            Ok(())
        } else {
            error::kernel(format!(
                "{path} is not the kernel this command was built with"
            ))
        }
    }

    fn run(&self, command: &str, input: &[u8], timeout: Duration) -> Result<Vec<u8>> {
        self.verify()?;
        process::run(&self.path, command, input, timeout)
    }

    pub fn start_session(&self, sources: &[String], sinks: &[String]) -> Result<Session> {
        self.verify()?;
        Session::start(&self.path, sources, sinks)
    }

    pub fn has_pinned_digest() -> bool {
        PINNED.is_some()
    }

    pub fn self_test(&self) -> Result<&Path> {
        let output = self.run("--protocol", &[], process::TIMEOUT)?;
        if output != format!("{PROTOCOL}\n").as_bytes() {
            return error::kernel(format!("unexpected kernel response, expected {PROTOCOL}"));
        }
        let plan = Plan::read(KNOWN_LEAK.as_bytes())?;
        let node = |name: &str| name.to_string();
        let expected = [
            Decision::Approve(vec![node("worker")]),
            Decision::Reject(vec![node("secret"), node("worker"), node("public")]),
        ];
        if self.check(&plan)?.decisions != expected {
            return error::kernel("the kernel did not reject a known leak");
        }
        Ok(&self.path)
    }

    pub fn check(&self, plan: &Plan) -> Result<Outcome> {
        match self.replay(plan, &[])? {
            ReplayAnswer::Decided(outcome) => Ok(outcome),
            ReplayAnswer::Diverged { .. } => error::kernel("invalid kernel response"),
        }
    }

    pub fn replay(&self, plan: &Plan, recorded: &[Decision]) -> Result<ReplayAnswer> {
        let request = Request::new(plan, recorded)?;
        let steps = u32::try_from(plan.steps.len()).unwrap_or(u32::MAX);
        let timeout = process::TIMEOUT + STEP_ALLOWANCE.saturating_mul(steps);
        let output = self.run("check", request.encode(), timeout)?;
        request.decode(&output)
    }
}
