//! The examples' ledgers, made as an interceptor makes them, and the commands the guides and
//! the README show, run as shown. PIECEMEAL_WRITE_EXAMPLES=1 writes the ledgers again.

use crate::support::command::installed;
use crate::support::gateway::{created, deleted, with_catalog};
use crate::support::{Scratch, catalog, top, verified};
use piecemeal::decider::Ruling;
use piecemeal::openshell::Caller;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const EXAMPLES: &str = top!("examples");

enum Step {
    Create(&'static str),
    Delete(&'static str),
}

use Step::{Create, Delete};

const LEDGERS: [(&str, &str, &[Step]); 6] = [
    ("shared-store", "empty", &[]),
    ("shared-store", "writer-running", &[Create("writer")]),
    (
        "shared-store",
        "writer-deleted",
        &[Create("writer"), Delete("writer")],
    ),
    (
        "build-and-release",
        "sequential",
        &[
            Create("builder"),
            Delete("builder"),
            Create("debug-agent"),
            Delete("debug-agent"),
        ],
    ),
    (
        "build-and-release",
        "overlapping",
        &[
            Create("builder"),
            Create("debug-agent"),
            Delete("builder"),
            Delete("debug-agent"),
        ],
    ),
    (
        "build-and-release",
        "bridged",
        &[Create("builder"), Create("packager")],
    ),
];

fn example(name: &str) -> PathBuf {
    Path::new(EXAMPLES).join(name)
}

/// The policy file as the gateway sends it in a request.
fn policy(example: &Path, name: &str) -> Value {
    let text = fs::read_to_string(example.join(format!("{name}-policy.yaml"))).unwrap();
    let mut policy: Value = serde_saphyr::from_str(&text).unwrap();
    let rules = policy.as_object_mut().unwrap().remove("network_policies");
    json!({"version": 1, "networkPolicies": rules.unwrap()})
}

fn play(example: &Path, ledger: &Path, steps: &[Step]) {
    let text = fs::read_to_string(example.join("catalog.yaml")).unwrap();
    let adapter = with_catalog(ledger, catalog(&text));
    for step in steps {
        match step {
            Create(name) => {
                let operation = json!({
                    "name": name,
                    "workspaceScope": {"workspace": "default"},
                    "spec": {"policy": policy(example, name)},
                });
                let ruling = adapter.decide("CreateSandbox", &operation, Caller::Person);
                assert!(matches!(ruling.unwrap(), Ruling::Approved { .. }), "{name}");
                let report = created(name, &format!("{name}-1"));
                adapter.observe("CreateSandbox", &report).unwrap();
            }
            Delete(name) => {
                let report = deleted(&format!("{name}-1"), "DELETION_OUTCOME_COMPLETED");
                assert!(adapter.observe("DeleteSandbox", &report).unwrap().is_some());
            }
        }
    }
}

#[test]
fn ledgers_are_made_as_recorded() {
    let scratch = Scratch::new("examples");
    for (name, kept, steps) in LEDGERS {
        let example = example(name);
        let shipped = example.join("ledgers").join(kept).join("ledger.sqlite");
        if std::env::var_os("PIECEMEAL_WRITE_EXAMPLES").is_some() {
            let _ = fs::remove_file(&shipped);
            fs::create_dir_all(shipped.parent().unwrap()).unwrap();
            play(&example, &shipped, steps);
        }
        let made = scratch.ledger_in(&format!("{name}-{kept}"));
        play(&example, &made, steps);
        // The first entry names the ledger, which is never the same twice.
        let after_start = |ledger: &Path| verified(ledger).history.entries.split_off(1);
        let again = "PIECEMEAL_WRITE_EXAMPLES=1 writes it again";
        let made_again = after_start(&shipped) == after_start(&made);
        assert!(made_again, "{name}/{kept}: {again}");
    }
}

/// Each command in a `sh` block, with what follows it in a `text` block.
fn shown(guide: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let mut lines = guide.lines();
    while let Some(line) = lines.next() {
        if let Some(kind) = line.strip_prefix("```").filter(|kind| !kind.is_empty()) {
            let body: Vec<&str> = lines.by_ref().take_while(|line| *line != "```").collect();
            blocks.push((kind.to_string(), body.join("\n") + "\n"));
        }
    }
    let pairs = blocks.windows(2).filter_map(|pair| match pair {
        [(command, run), (output, printed)] if command == "sh" && output == "text" => {
            Some((run.trim().to_string(), printed.clone()))
        }
        _ => None,
    });
    pairs.collect()
}

#[test]
fn guides_show_what_piecemeal_prints() {
    let top = Path::new(EXAMPLES).parent().unwrap().to_path_buf();
    let guides = [
        top.clone(),
        example("shared-store"),
        example("build-and-release"),
    ];
    let mut run = 0;
    for folder in guides {
        let guide = fs::read_to_string(folder.join("README.md")).unwrap();
        for (command, expected) in shown(&guide) {
            let args = command.strip_prefix("piecemeal ").unwrap();
            let output = Command::new(installed())
                .current_dir(&folder)
                .args(args.split_whitespace())
                .output()
                .unwrap();
            let printed = String::from_utf8(output.stdout).unwrap();
            assert_eq!(printed, expected, "{}: {command}", folder.display());
            run += 1;
        }
    }
    assert!(run >= 7, "{run}");
}
