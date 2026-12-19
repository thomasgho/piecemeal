use piecemeal::{Decision, PROTOCOL};
use serde_json::json;
use std::path::Path;

const UNSAFE_FLOW: &str = "PM001";

pub(super) fn text(path: &Path, decisions: &[Decision<'_>]) {
    println!(
        "Offline preview · {} · initial grants: none",
        path.display()
    );
    for (index, decision) in decisions.iter().enumerate() {
        let step = index + 1;
        match decision {
            Decision::Approve { newly_exposed } if newly_exposed.is_empty() => {
                println!("{step}  APPROVE");
            }
            Decision::Approve { newly_exposed } => {
                println!(
                    "{step}  APPROVE  Newly exposed: {}",
                    newly_exposed.join(", ")
                );
            }
            Decision::Reject { witness } => {
                println!("{step}  REJECT   {UNSAFE_FLOW}  {}", witness.join(" → "));
            }
        }
    }
}

pub(super) fn json(decisions: &[Decision<'_>]) {
    let steps: Vec<_> = decisions
        .iter()
        .map(|decision| match decision {
            Decision::Approve { newly_exposed } => {
                json!({"decision": "approve", "newly_exposed": newly_exposed})
            }
            Decision::Reject { witness } => {
                json!({"decision": "reject", "code": UNSAFE_FLOW, "witness": witness})
            }
        })
        .collect();
    let report = json!({"version": 1, "mode": "offline", "protocol": PROTOCOL, "steps": steps});
    println!("{report}");
}
