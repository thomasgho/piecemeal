//! An export from the repository to what is served.

use crate::support::command::{installed, on_ledger, refused, status};
use crate::support::{Scratch, kernel};
use piecemeal::catalog::Catalog;
use piecemeal::openshell::{Adapter, Mode};
use std::fs;
use std::process::{Command, Output};

/// An operator prepares an export, looks at it, and releases it for one sink by the digest
/// of what was looked at.
#[test]
fn a_reviewed_export_is_released_for_one_sink() {
    let scratch = Scratch::new("release");
    let state = scratch.file("state");
    let catalog = scratch.file("piecemeal.yaml");
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://releases.internal.test");
    let listed =
        include_str!("../../../examples/release/piecemeal.yaml").replace(endpoint, &serving);
    fs::write(&catalog, listed).unwrap();

    // A repository with release notes and something that must not leave.
    let work = scratch.file("work");
    fs::create_dir_all(&work).unwrap();
    let git = |args: &[&str]| {
        let ran = Command::new("git")
            .current_dir(&work)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            ran.status.success(),
            "{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        String::from_utf8(ran.stdout).unwrap().trim().to_string()
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    fs::write(work.join("notes.md"), "release notes\n").unwrap();
    fs::write(work.join("record.txt"), "canary\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "--quiet", "-m", "notes"]);
    let commit = git(&["rev-parse", "HEAD"]);

    let run = |args: &[&str]| {
        let mut command = Command::new(installed());
        command.args(args).arg("--state").arg(&state);
        command.output().unwrap()
    };
    let said = |output: &Output| {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout.clone()).unwrap()
    };
    let config = catalog.to_str().unwrap();
    let from = work.to_str().unwrap();
    let prepare = |store: &str, path: &str| {
        run(&[
            "export",
            "prepare",
            store,
            "--from",
            from,
            "--at",
            &commit,
            "--path",
            path,
            "--catalog",
            config,
        ])
    };
    refused(&prepare("wiki", "notes.md"), "wiki is not a store");
    refused(&prepare("docs", "missing.md"), "not a regular file");
    let prepared = said(&prepare("docs", "notes.md"));
    let field = |text: &str, name: &str| {
        let line = text.lines().find(|line| line.starts_with(name)).unwrap();
        line[name.len()..].trim().to_string()
    };
    let (id, digest) = (field(&prepared, "Export"), field(&prepared, "Digest"));
    assert!(prepared.contains("notes.md  14 bytes"), "{prepared}");
    assert_eq!(
        field(&said(&run(&["export", "inspect", &id])), "Digest"),
        digest
    );
    refused(
        &run(&["export", "inspect", "exp_000000000000"]),
        "there is no export",
    );

    let release = |digest: &str, sink: &str| {
        run(&[
            "export",
            "release",
            &id,
            "--digest",
            digest,
            "--to",
            sink,
            "--reason",
            "public notes",
            "--catalog",
            config,
        ])
    };
    // A release does not start a ledger: one that is missing was lost.
    let ledger = state.join("ledger.sqlite");
    refused(
        &release(&digest, "release-collector"),
        "there is no ledger here",
    );
    assert!(!ledger.exists());
    let listed = Catalog::read(fs::File::open(&catalog).unwrap()).unwrap();
    Adapter::start(kernel(), listed, ledger.clone(), Mode::Enforcing).unwrap();
    refused(
        &release("sha256:00", "release-collector"),
        "is not the digest of",
    );
    refused(
        &release(&digest, "public"),
        "not a sink the catalog says releases are served for",
    );
    let unsaid = ["", "  ", "two\nlines"].map(|reason| {
        let to = ["--to", "release-collector", "--catalog", config];
        let args = [
            "export", "release", &id, "--digest", &digest, "--reason", reason,
        ];
        run(&[&args[..], &to].concat())
    });
    for unsaid in &unsaid {
        refused(unsaid, "a release needs a reason");
    }
    // The directory of a sink is not another's, and nothing is recorded for one that is.
    let released = state.join("released");
    fs::create_dir_all(released.join("other")).unwrap();
    let link = released.join("release-collector");
    std::os::unix::fs::symlink(released.join("other"), &link).unwrap();
    refused(
        &release(&digest, "release-collector"),
        "this is not a directory",
    );
    assert_eq!(status(&ledger)["revision"], 1);
    fs::remove_file(&link).unwrap();
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&state).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o700);
    let released = said(&release(&digest, "release-collector"));
    assert!(
        released.contains(&format!("Released {id} for release-collector · revision 2")),
        "{released}"
    );
    assert!(said(&release(&digest, "release-collector")).contains("it was released before"));

    // The files are where releases for the sink are served from, and only those.
    let served = state.join("released/release-collector").join(&id);
    assert_eq!(
        fs::read_to_string(served.join("notes.md")).unwrap(),
        "release notes\n"
    );
    assert!(!served.join("record.txt").exists());
    assert_eq!(status(&ledger)["revision"], 2);
    let explained = said(&on_ledger(&["explain", "2"], &ledger, ""));
    assert!(
        explained.contains(&format!("the release of {id} ({digest})")),
        "{explained}"
    );
    assert!(explained.contains("public notes"), "{explained}");
}
