use super::adapter::{Adapter, record};
use super::events::{Basis, Event};
use crate::error::{self, Error, Result};
use crate::kernel::Decision;
use crate::ledger::History;

pub struct Release {
    pub export: String,
    pub digest: String,
    pub sink: String,
    pub by: String,
    pub reason: String,
}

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
        catalog
            .address_of(node)
            .ok_or_else(|| Error::invalid(format!("{node} is not in the catalog")))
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
        let revision = record(transaction, &basis)?;
        Ok(Some(revision))
    })
}

fn was_released(history: &History, release_point: &str, release: &Release) -> bool {
    let mut bases = history
        .entries
        .iter()
        .filter(|entry| matches!(entry.decision, Decision::Approve(_)))
        .filter_map(|entry| entry.basis.as_ref())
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
