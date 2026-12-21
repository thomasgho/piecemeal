//! Releasing a reviewed export. A person looked at its bytes and says they may go to one
//! sink. The ledger records who, which bytes and why. Nothing is sent by that: the export
//! is then served where the catalog says releases for the sink are, and a sandbox whose
//! policy reads it is decided like any other.

use super::record::{Event, Record};
use crate::admission::Gate;
use crate::error::{self, Result};
use crate::kernel::Decision;
use crate::ledger::History;

pub struct Release {
    /// The export, by its name.
    pub export: String,
    /// The digest of its manifest, as the person who reviewed it gave it.
    pub digest: String,
    pub sink: String,
    pub by: String,
    pub reason: String,
}

/// Whether the ledger holds the release of these bytes for the node.
fn released_before(history: &History, node: &str, release: &Release) -> bool {
    let same = |record: Record| match record.event {
        Event::Released { export, digest, .. } => {
            record.node == node && export == release.export && digest == release.digest
        }
        _ => false,
    };
    let took_effect =
        (history.entries.iter()).filter(|entry| matches!(entry.decision, Decision::Approve(_)));
    let mut records = took_effect.filter_map(|entry| entry.basis.as_ref().and_then(Record::read));
    records.any(same)
}

/// Records a release. The revision that records it, or none if these bytes were released
/// for the sink before: that needs no second release.
pub fn release(gate: &Gate, release: &Release) -> Result<Option<usize>> {
    let served = gate.catalog().released();
    let Some(served) = served
        .into_iter()
        .find(|served| served.sink == release.sink)
    else {
        return error::invalid(format!(
            "{} is not a sink the catalog says releases are served for",
            release.sink
        ));
    };
    let node = served.node;
    if release.reason.trim().is_empty() || release.reason.contains(char::is_control) {
        return error::invalid("a release needs a reason, in one line of text");
    }
    if gate.history(|history| released_before(history, &node, release))? == Some(true) {
        return Ok(None);
    }
    let record = Record {
        node,
        sandbox: String::new(),
        event: Event::Released {
            export: release.export.clone(),
            digest: release.digest.clone(),
            by: release.by.clone(),
            reason: release.reason.clone(),
        },
    };
    gate.note(&record.node, record.basis()).map(Some)
}
