//! Releasing a reviewed export. A person looked at its bytes and says they may go to one
//! sink. The ledger records who, which bytes and why. Nothing is sent by that: the export
//! is then served where the catalog says releases for the sink are, and a sandbox whose
//! policy reads it is decided like any other.

use super::record::{Event, Record};
use crate::admission::Gate;
use crate::error::{self, Error, Result};
use crate::kernel::Decision;
use crate::ledger::{Entry, History};

pub struct Release {
    /// The export, by its name.
    pub export: String,
    /// The digest of its manifest, as the person who reviewed it gave it.
    pub digest: String,
    pub sink: String,
    pub by: String,
    pub reason: String,
}

/// The releases a history holds, as they were recorded.
fn releases(history: &History) -> impl Iterator<Item = Record> {
    let approved = |entry: &&Entry| matches!(entry.decision, Decision::Approve(_));
    let bases = (history.entries.iter())
        .filter(approved)
        .filter_map(|entry| entry.basis.as_ref());
    // Only these are read whole, which keeps this quick for a long history.
    let released = bases.filter(|basis| basis["event"] == "released");
    released.filter_map(Record::read)
}

/// Whether the ledger holds the release of these bytes for the node.
fn released_before(history: &History, node: &str, release: &Release) -> bool {
    releases(history).any(|record| match &record.event {
        Event::Released { export, digest, .. } => {
            record.node == node && *export == release.export && *digest == release.digest
        }
        _ => false,
    })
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
    let place = |node: &str| {
        let place = gate.catalog().place(node);
        place.ok_or_else(|| Error::invalid(format!("{node} is not in the catalog")))
    };
    let (to, from) = (place(&release.sink)?, place(&node)?);
    if release.reason.trim().is_empty() || release.reason.contains(char::is_control) {
        return error::invalid("a release needs a reason, in one line of text");
    }
    let record = Record {
        node,
        sandbox: String::new(),
        event: Event::Released {
            export: release.export.clone(),
            digest: release.digest.clone(),
            by: release.by.clone(),
            reason: release.reason.clone(),
            to,
            served: from,
        },
    };
    // A ledger of another catalog says nothing of this one's sinks.
    gate.open()?;
    gate.turn(|turn| {
        let told = turn
            .history()
            .is_some_and(|history| released_before(history, &record.node, release));
        match told {
            true => Ok(None),
            false => turn.note(&record.node, &record.basis()).map(Some),
        }
    })
}
