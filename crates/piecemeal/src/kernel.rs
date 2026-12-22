mod session;

pub use session::Session;

use crate::error::{self, Error, Result};
use crate::graph::Change;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::env;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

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

    pub fn start(&self, sources: &[String], sinks: &[String]) -> Result<Session> {
        self.verify()?;
        Session::start(&self.path, sources, sinks)
    }

    pub fn has_pinned_digest() -> bool {
        PINNED.is_some()
    }

    pub fn self_test(&self) -> Result<&Path> {
        let names =
            |names: &[&str]| -> Vec<String> { names.iter().map(ToString::to_string).collect() };
        let edge = |from: &str, to: &str| [from.to_string(), to.to_string()];
        let mut session = self.start(&names(&["secret"]), &names(&["public", "mirror"]))?;
        let exposing = session.decide(&Change::Add(vec![edge("secret", "worker")]))?;
        let leaking = vec![edge("worker", "public"), edge("public", "mirror")];
        let leaking = session.decide(&Change::Add(leaking))?;
        if exposing == Decision::Approve(names(&["worker"]))
            && leaking == Decision::Reject(names(&["secret", "worker", "public"]))
        {
            Ok(&self.path)
        } else {
            error::kernel("the kernel did not reject a known leak")
        }
    }
}
