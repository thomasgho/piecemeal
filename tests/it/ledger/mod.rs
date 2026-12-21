//! Ledgers on disk: what is recorded, that it cannot be changed, and who shares one.

mod audit;
mod integrity;
mod recording;
mod sharing;

use serde_json::Value;
use sha2::{Digest, Sha256};

fn link(previous: &str, parts: [&str; 2]) -> String {
    let mut digest = Sha256::new();
    for part in [previous, parts[0], parts[1]] {
        digest.update(part.as_bytes());
        digest.update(b"\n");
    }
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The head an exported history has, worked out apart from the code.
fn chain(bundle: &Value) -> String {
    let compact = |value: &Value| value.to_string();
    let mut head = link(
        bundle["protocol"].as_str().unwrap(),
        [&compact(&bundle["sources"]), &compact(&bundle["sinks"])],
    );
    for entry in bundle["entries"].as_array().unwrap() {
        head = link(
            &head,
            [&compact(&entry["change"]), &compact(&entry["decision"])],
        );
    }
    head
}
