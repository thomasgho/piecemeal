mod process;
mod protocol;

use crate::Plan;
use protocol::Request;
use serde::Deserialize;
use std::env;
use std::path::{Path, PathBuf};

pub const PROTOCOL: &str = "piecemeal/1";

pub struct Kernel {
    path: PathBuf,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    /// The nodes the change newly exposes.
    Approve(Vec<String>),
    /// A route from a source to a sink that the change would complete.
    Reject(Vec<String>),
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
        let output = process::run(&self.path, "--protocol", &[])?;
        if output != format!("{PROTOCOL}\n").as_bytes() {
            return Err(format!("unexpected kernel response, expected {PROTOCOL}"));
        }
        Ok(&self.path)
    }

    pub fn check(&self, plan: &Plan) -> Result<Vec<Decision>, String> {
        let request = Request::new(plan);
        let output = process::run(&self.path, "check", &request.encode()?)?;
        request.decode(&output)
    }
}
