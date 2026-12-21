//! Records that a person released a reviewed export for one sink.
//!
//! Recording it sends nothing. The export's files are then served where the catalog says
//! releases for the sink are, and a sandbox that is to read them there is decided like any
//! other.

use super::adapter::Adapter;
use super::events::{Basis, Event};
use crate::error::{self, Error, Result};
use crate::kernel::Decision;
use crate::ledger::{Entry, History};

pub struct Release {
    /// The id of the export.
    pub export: String,
    /// The digest of its manifest, as given by whoever reviewed it.
    pub digest: String,
    pub sink: String,
    pub by: String,
    pub reason: String,
}

/// Records a release. The revision it has, or none if the same export was released for the
/// sink before.
pub fn release(adapter: &Adapter, release: &Release) -> Result<Option<usize>> {
    let catalog = adapter.catalog();
    let points = catalog.release_points();
    let Some(point) = points.into_iter().find(|point| point.sink == release.sink) else {
        return error::invalid(format!(
            "{} is not a sink the catalog says releases are served for",
            release.sink
        ));
    };
    if release.reason.trim().is_empty() || release.reason.contains(char::is_control) {
        return error::invalid("a release needs a reason, in one line of text");
    }
    let address = |node: &str| {
        let address = catalog.address_of(node);
        address.ok_or_else(|| Error::invalid(format!("{node} is not in the catalog")))
    };
    let basis = Basis {
        event: Event::ExportReleased {
            export: release.export.clone(),
            digest: release.digest.clone(),
            sink_address: address(&release.sink)?,
            served_from: address(&point.node)?,
            by: release.by.clone(),
            reason: release.reason.clone(),
        },
        node: point.node,
        sandbox_name: String::new(),
    };
    adapter.transaction(|_, transaction| {
        if was_released(transaction.history(), &basis.node, release) {
            return Ok(None);
        }
        let revision = transaction.record_event(&basis.node, &basis.to_value())?;
        Ok(Some(revision))
    })
}

fn was_released(history: &History, release_point: &str, release: &Release) -> bool {
    let approved = |entry: &&Entry| matches!(entry.decision, Decision::Approve(_));
    let mut bases = (history.entries.iter())
        .filter(approved)
        .filter_map(|entry| entry.basis.as_ref())
        // Looked at before the whole basis is read, which keeps this quick for a long history.
        .filter(|basis| {
            basis
                .get("event")
                .is_some_and(|event| event == "export_released")
        })
        .filter_map(Basis::read);
    bases.any(|basis| {
        basis.node == release_point
            && matches!(&basis.event, Event::ExportReleased { export, digest, .. }
                if *export == release.export && *digest == release.digest)
    })
}
