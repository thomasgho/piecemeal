mod process;
mod protocol;
mod session;

use crate::Plan;
use crate::error::{self, Error, Result};
use crate::plan::Edge;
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

// A release is built by `make build`, which records the kernel it installs.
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

// A long history is decided from its first change, so the deadline grows with it.
const STEP_ALLOWANCE: Duration = Duration::from_millis(20);

#[derive(Clone)]
pub struct Kernel {
    path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    /// The nodes the change newly exposes.
    Approve(Vec<String>),
    /// A route from a source to a sink that the change would complete.
    Reject(Vec<String>),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub decisions: Vec<Decision>,
    /// The grants in force after the last change.
    pub grants: Vec<Edge>,
    /// The nodes that could hold a secret after the last change.
    pub exposed: Vec<String>,
}

/// What the kernel answers when some steps already carry a recorded decision.
#[derive(Debug, PartialEq, Eq)]
pub enum ReplayAnswer {
    /// Every recorded decision is the one the kernel makes. Holds its decisions for the
    /// remaining steps and the state after the last.
    Decided(Outcome),
    /// The first recorded decision the kernel does not make, and the one it makes instead.
    Diverged { revision: usize, decision: Decision },
}

impl Kernel {
    /// The kernel at a path. A build that recorded its kernel's digest still runs no other.
    pub fn at_path(path: PathBuf) -> Self {
        Self { path }
    }

    /// The kernel installed beside this command.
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

    /// A build that recorded its kernel's digest starts no other file. The file is read
    /// just before each start, which catches a stale or swapped kernel. It does not help
    /// against someone who can swap the file in that moment or replace this command too.
    fn verify(&self) -> Result<()> {
        let Some(pinned) = PINNED else { return Ok(()) };
        let path = self.path.display();
        let unreadable =
            |error: std::io::Error| Error::kernel(format!("cannot read {path}: {error}"));
        let mut file = File::open(&self.path)
            .map_err(unreadable)?
            .take(MAX_KERNEL + 1);
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        let mut size = 0;
        loop {
            let read = file.read(&mut buffer).map_err(unreadable)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            size += read as u64;
        }
        match size <= MAX_KERNEL && crate::hex(&digest.finalize()) == pinned {
            true => Ok(()),
            false => error::kernel(format!(
                "{path} is not the kernel this command was built with"
            )),
        }
    }

    fn run(&self, command: &str, input: &[u8], timeout: Duration) -> Result<Vec<u8>> {
        self.verify()?;
        process::run(&self.path, command, input, timeout)
    }

    /// Starts a kernel that decides the changes of one fleet as they are sent.
    pub fn start_session(&self, sources: &[String], sinks: &[String]) -> Result<Session> {
        self.verify()?;
        Session::start(&self.path, sources, sinks)
    }

    pub fn has_pinned_digest() -> bool {
        PINNED.is_some()
    }

    /// Checks that the program at the kernel's path speaks the protocol and refuses a known
    /// leak.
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

    /// Decides the plan. The kernel compares its decisions for the first steps with the
    /// ones recorded for them, name by name.
    pub fn replay(&self, plan: &Plan, recorded: &[Decision]) -> Result<ReplayAnswer> {
        let request = Request::new(plan, recorded)?;
        let steps = u32::try_from(plan.steps.len()).unwrap_or(u32::MAX);
        let timeout = process::TIMEOUT + STEP_ALLOWANCE.saturating_mul(steps);
        let output = self.run("check", request.encode(), timeout)?;
        request.decode(&output)
    }
}
