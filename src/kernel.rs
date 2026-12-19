mod process;
mod protocol;

use crate::Plan;
use crate::plan::Edge;
use protocol::Request;
use serde::{Deserialize, Serialize};
use std::env;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const PROTOCOL: &str = "piecemeal/1";

// A long history is decided from its first change, so the deadline grows with it.
const STEP_ALLOWANCE: Duration = Duration::from_millis(20);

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

#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub decisions: Vec<Decision>,
    /// The grants in force after the last change.
    pub grants: Vec<Edge>,
    /// The nodes that could hold a secret after the last change.
    pub exposed: Vec<String>,
}

impl Kernel {
    pub fn bundled() -> Result<Self, String> {
        let executable = env::current_exe()
            .and_then(|path| path.canonicalize())
            .map_err(|error| error.to_string())?;
        let root = executable
            .parent()
            .and_then(Path::parent)
            .ok_or("cannot locate installation directory")?;
        Ok(Self {
            path: root.join("libexec/piecemeal/kernel"),
        })
    }

    pub fn probe(&self) -> Result<&Path, String> {
        let output = process::run(&self.path, "--protocol", &[], process::TIMEOUT)?;
        if output != format!("{PROTOCOL}\n").as_bytes() {
            return Err(format!("unexpected kernel response, expected {PROTOCOL}"));
        }
        Ok(&self.path)
    }

    pub fn check(&self, plan: &Plan) -> Result<Outcome, String> {
        let request = Request::new(plan);
        let steps = u32::try_from(plan.steps.len()).unwrap_or(u32::MAX);
        let timeout = process::TIMEOUT + STEP_ALLOWANCE.saturating_mul(steps);
        let output = process::run(&self.path, "check", &request.encode()?, timeout)?;
        request.decode(&output)
    }
}
