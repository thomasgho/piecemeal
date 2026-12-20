use crate::catalog::Catalog;
use crate::kernel::{Decision, Kernel};
use crate::ledger::{self, Ledger};
use crate::openshell::request::{self, Proposal};
use crate::openshell::{self, Failure};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

/// What was decided about one operation of a gateway.
#[derive(Debug, PartialEq, Eq)]
pub enum Ruling {
    /// The operation widens nothing, so nothing was recorded.
    Unaffected,
    Approved {
        revision: usize,
        newly_exposed: Vec<String>,
    },
    /// A route from a source to a sink that the operation would complete.
    Rejected { revision: usize, route: Vec<String> },
    /// The operation reaches something that cannot be classified. Nothing is assumed and
    /// nothing was recorded.
    Unresolved(String),
}

/// Decides a gateway's operations against one ledger.
pub struct Gate {
    kernel: Kernel,
    catalog: Catalog,
    ledger: Ledger,
    writer: Mutex<()>,
}

impl Gate {
    /// The ledger is started by the first operation that grants something.
    pub fn new(kernel: Kernel, catalog: Catalog, ledger: PathBuf) -> Self {
        Self {
            kernel,
            catalog,
            ledger: Ledger {
                path: ledger,
                head: None,
            },
            writer: Mutex::new(()),
        }
    }

    /// Decides one operation before the gateway commits it, and records the decision. A
    /// gateway asks about several at once. Each is decided after the one before it was
    /// recorded, which the lock sees to.
    ///
    /// The grant is recorded although the gateway may still refuse the operation. The
    /// ledger then holds a grant that is not in force, which can only reject more.
    pub fn decide(&self, method: &str, operation: &Value) -> Result<Ruling, String> {
        let unresolved = |failure| {
            let (Failure::Unresolved(reason) | Failure::Invalid(reason)) = failure;
            Ok(Ruling::Unresolved(reason))
        };
        let (sandbox, presence, policy) = match request::read(method, operation) {
            Ok(Proposal::Unaffected) => return Ok(Ruling::Unaffected),
            Ok(Proposal::Grant {
                sandbox,
                presence,
                policy,
            }) => (sandbox, presence, policy),
            Err(failure) => return unresolved(failure),
        };
        let (origin, plan) = match openshell::plan(&self.catalog, &sandbox, presence, &policy) {
            Ok(planned) => planned,
            Err(failure) => return unresolved(failure),
        };

        // A panic while the lock was held left the ledger as its last transaction did.
        let _writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let started = self.ledger.path.exists();
        if started {
            let (history, _) = ledger::verified(&self.kernel, &self.ledger)?;
            if let Err(reason) = history.accepts(Some(&origin)) {
                return Ok(Ruling::Unresolved(reason));
            }
        }
        let Some(plan) = plan else {
            return Ok(Ruling::Unaffected);
        };
        let admission = ledger::record(&self.kernel, &self.ledger, &plan, !started)?;
        let revision = admission.baseline + 1;
        match admission.decisions.into_iter().next() {
            Some(Decision::Approve(newly_exposed)) => Ok(Ruling::Approved {
                revision,
                newly_exposed,
            }),
            Some(Decision::Reject(route)) => Ok(Ruling::Rejected { revision, route }),
            None => Err("the kernel decided nothing".into()),
        }
    }
}
