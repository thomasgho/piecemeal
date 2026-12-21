use crate::support::command::{installed, on_ledger, refused, status};
use crate::support::{Scratch, kernel};
use piecemeal::catalog::Catalog;
use piecemeal::openshell::{Adapter, Mode};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

#[test]
fn releases_a_file() {
    let scratch = Scratch::new("release");
    let state = scratch.file("state");
    let catalog = scratch.file("piecemeal.yaml");
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://releases.internal.test");
    let listed = include_str!("../../examples/piecemeal.yaml").replace(endpoint, &serving);
    fs::write(&catalog, listed).unwrap();
    let notes = scratch.file("notes.md");
    fs::write(&notes, "release notes\n").unwrap();
    let digest: String = Sha256::digest("release notes\n")
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    let release = |file: &str, sink: &str, reason: &str, more: &[&str]| {
        let mut command = Command::new(installed());
        command.args(["release", file, "--to", sink, "--reason", reason]);
        command.arg("--state").arg(&state);
        command.arg("--catalog").arg(&catalog).args(more);
        command.output().unwrap()
    };
    let notes = notes.to_str().unwrap();
    let to_collector = || release(notes, "release-collector", "public notes", &[]);
    let said = |output: &Output| {
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{message}");
        String::from_utf8(output.stdout.clone()).unwrap()
    };
    let ledger = state.join("ledger.sqlite");
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    refused(&to_collector(), "there is no ledger here");
    assert!(!ledger.exists());
    let listed = Catalog::read(fs::File::open(&catalog).unwrap()).unwrap();
    Adapter::start(kernel(), listed, ledger.clone(), Mode::Enforcing).unwrap();

    refused(
        &release("missing.md", "release-collector", "notes", &[]),
        "No such file",
    );
    refused(
        &release(notes, "public", "notes", &[]),
        "not a sink the catalog says releases are served for",
    );
    for reason in ["", "  ", "two\nlines"] {
        refused(
            &release(notes, "release-collector", reason, &[]),
            "a release needs a reason",
        );
    }
    let other = "0".repeat(64);
    refused(
        &release(notes, "release-collector", "notes", &["--digest", &other]),
        "this is another file",
    );
    let link = state.join("released/release-collector");
    fs::create_dir_all(state.join("released/other")).unwrap();
    std::os::unix::fs::symlink("other", &link).unwrap();
    refused(&to_collector(), "this is a link");
    fs::remove_file(&link).unwrap();
    assert_eq!(status(&ledger)["revision"], 1);

    let reviewed = ["--digest", &digest];
    let released = release(notes, "release-collector", "public notes", &reviewed);
    assert!(said(&released).contains("for release-collector · revision 2"));
    assert!(said(&to_collector()).contains("it was released before"));
    assert_eq!(status(&ledger)["revision"], 2);

    let served = state.join("released/release-collector");
    let served = served.join(&digest).join("notes.md");
    assert_eq!(fs::read_to_string(&served).unwrap(), "release notes\n");
    let mode = fs::metadata(&served).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o444);
    let explained = said(&on_ledger(&["explain", "2"], &ledger, ""));
    let release = format!("the release of notes.md (SHA-256 {digest})");
    assert!(explained.contains(&release), "{explained}");
    assert!(explained.contains("public notes"), "{explained}");
}
