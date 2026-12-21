//! Ending the grants of sandboxes the gateway no longer has.

use crate::support::gateway::{adapter, create, created, revision};
use crate::support::{CATALOG, DOCS, catalog, kernel, scratch_ledger};
use piecemeal::decider::Ruling;
use piecemeal::ledger::{self};
use piecemeal::openshell::{self, Adapter};
use piecemeal::openshell::{Caller, PruneReport};
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

/// An `openshell` that answers from files: what it says to a probe, and a page of sandboxes
/// for each token.
fn openshell_with(scratch: &Path, probe: &str, pages: &[(&str, &[&str])]) -> PathBuf {
    openshell_that_turns(scratch, [probe, probe], pages)
}

/// One that says something else to the second probe than to the first.
fn openshell_that_turns(
    scratch: &Path,
    [first, then]: [&str; 2],
    pages: &[(&str, &[&str])],
) -> PathBuf {
    let asked = scratch.join("asked");
    let _ = fs::remove_file(&asked);
    let asked = asked.display();
    // It is held to one gateway in every call.
    let mut script = "#!/bin/sh\n[ \"$1 $2\" = '--gateway ours' ] || exit 3\nshift 2\n".to_string();
    script += "case \"$*\" in\n";
    script += &format!(
        "  'provider profile import'*) if [ -e '{asked}' ]; then echo \"{then}\"; else \
         echo \"{first}\"; touch '{asked}'; fi >&2; exit 1 ;;\n"
    );
    // The first page is asked for without a token, so what matches it comes last.
    for (index, (token, ids)) in pages
        .iter()
        .enumerate()
        .skip(1)
        .chain(pages.iter().enumerate().take(1))
    {
        let next = pages.get(index + 1).map_or("", |(next, _)| next);
        let sandbox = |item: &&str| {
            let (id, name) = item.split_once(' ').unwrap_or((item, "x"));
            json!({"id": id, "name": name, "workspace": "default"})
        };
        let listed: Vec<Value> = ids.iter().map(sandbox).collect();
        let page = json!({"sandboxes": listed, "next_page_token": next});
        let asked = match token.is_empty() {
            true => "'sandbox list --all-workspaces'*".to_string(),
            false => format!("*'--page-token {token}'"),
        };
        script += &format!("  {asked}) echo '{page}' ;;\n");
    }
    script += "  *) echo unexpected >&2; exit 2 ;;\nesac\n";
    let command = scratch.join("openshell");
    // Written by another process, so that no thread of this one holds it open for writing.
    let mut writing = std::process::Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(&command)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = writing.stdin.take().unwrap();
    std::io::Write::write_all(&mut input, script.as_bytes()).unwrap();
    drop(input);
    assert!(writing.wait().unwrap().success());
    command
}

#[test]
fn grants_end_for_sandboxes_the_right_gateway_no_longer_has() {
    let ledger = scratch_ledger("prune");
    let state = ledger.parent().unwrap();
    let serving = adapter(&ledger);
    let make = |name: &str, id: &str| {
        let made = serving.decide("CreateSandbox", &create(name, &[DOCS]), Caller::Person);
        assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
        if !id.is_empty() {
            serving
                .observe("CreateSandbox", &created(name, id))
                .unwrap();
        }
    };
    let catalog = catalog(CATALOG);
    let pruning = Adapter::open(kernel(), catalog, ledger.clone()).unwrap();
    let waited = Cell::new(false);
    let prune = |command: &Path| {
        let openshell = openshell::OpenshellCommand {
            path: command,
            gateway: "ours",
        };
        openshell::prune(&pruning, &openshell, |_| waited.set(true))
    };
    // Nothing is asked where the ledger holds no sandbox.
    let missing = state.join("missing");
    assert_eq!(
        prune(&missing).unwrap(),
        PruneReport {
            known: 0,
            deleted: vec![],
            freed_names: vec![],
        }
    );

    make("stays", "id-1");
    make("leaves", "id-2");
    make("twice", "id-3");
    make("twice", "");
    let standing = pruning.snapshot().unwrap();
    assert_eq!(standing.sandboxes.len(), 3);
    assert_eq!(standing.revision, revision(&serving));
    assert_eq!(
        serving.head_at(standing.revision).unwrap(),
        Some(standing.head.clone())
    );
    assert_eq!(serving.head_at(standing.revision + 1).unwrap(), None);

    let refuses = |command: &Path, expected: &str| {
        let error = prune(command).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(revision(&serving), standing.revision);
    };
    refuses(&missing, "No such file");
    // Another gateway has none of these sandboxes, whether or not it asks an interceptor.
    let empty: &[(&str, &[&str])] = &[("", &[])];
    let elsewhere = openshell_with(state, "id is not a valid profile id", empty);
    refuses(&elsewhere, "does not ask the interceptor of this ledger");
    let said =
        |revision: usize, head: &str| format!("PM003: revision {revision} has the head {head}");
    let zeros = "0".repeat(64);
    for other in [
        said(standing.revision, &zeros),
        said(standing.revision + 1, &standing.head),
        format!("another matter: {}", standing.head),
        // The ledger's own head, in a message that is not the interceptor's answer.
        said(standing.revision, &standing.head).replace("PM003: ", "previous "),
    ] {
        refuses(
            &openshell_with(state, &other, empty),
            "does not ask the interceptor",
        );
    }

    // The answer as the command prints it, broken over lines behind a border.
    let (start, end) = standing.head.split_at(40);
    let answer = format!(
        "  | PM003: revision {} has\n  | the head {start}\n  | {end}",
        standing.revision
    );
    refuses(&openshell_with(state, &answer, &[]), "were not listed");
    refuses(
        &openshell_with(state, &answer, &[("", &["id-1", ""])]),
        "not one this version reads",
    );
    refuses(
        &openshell_with(state, &answer, &[("", &["id-1", "id-2_"])]),
        "not one this version reads",
    );

    let pages: &[(&str, &[&str])] = &[("", &["id-9 twice"]), ("next", &["id-1 stays"])];
    let circle: &[(&str, &[&str])] = &[("", &["id-1"]), ("next", &["id-2"]), ("next", &[])];
    refuses(&openshell_with(state, &answer, circle), "repeats a page");
    // The name is given to another gateway while the sandboxes are listed.
    let turned = openshell_that_turns(state, [&answer, "id is not valid"], pages);
    refuses(&turned, "does not ask the interceptor");
    let report = prune(&openshell_with(state, &answer, pages)).unwrap();
    assert_eq!(report.known, 3);
    let told: Vec<_> = report
        .deleted
        .iter()
        .map(|sandbox| (sandbox.name.as_str(), sandbox.grants_ended_at.is_some()))
        .collect();
    // A second creation under a name may still be to come, so it keeps its grants.
    assert_eq!(told, [("default/leaves", true), ("default/twice", false)]);
    let grants = |node: &str| {
        let read = |history: &ledger::History| history.edges_in_force(node).len();
        serving.read_history(read).unwrap()
    };
    assert_eq!((grants("default/stays"), grants("default/leaves")), (2, 0));
    assert_eq!(grants("default/twice"), 2);

    // The gateway has a sandbox named twice, which was not reported yet.
    assert!(!waited.get() && report.freed_names.is_empty());

    // Once it has none, both creations are over, and the grants of both end.
    let pages: &[(&str, &[&str])] = &[("", &["id-1 stays"])];
    let standing = pruning.snapshot().unwrap();
    let answer = said(standing.revision, &standing.head);
    let report = prune(&openshell_with(state, &answer, pages)).unwrap();
    assert!(waited.get() && report.deleted.is_empty());
    assert_eq!(
        report.freed_names,
        [("default/twice".to_string(), standing.revision + 1)]
    );
    assert_eq!(grants("default/twice"), 0);

    // The interceptor goes on from there: the name is of a new sandbox.
    make("leaves", "id-4");
    assert_eq!(grants("default/leaves:2"), 2);
}

/// Another `prune` may free the name first. What it finds then is not the next sandbox's.
#[test]
fn a_name_that_was_freed_and_used_again_is_not_freed_twice() {
    let adapter = adapter(&scratch_ledger("freed"));
    let make = || {
        let made = adapter.decide("CreateSandbox", &create("a", &[DOCS]), Caller::Person);
        assert!(matches!(made.unwrap(), Ruling::Approved { .. }));
    };
    make();
    let then = adapter.snapshot().unwrap().uncertain_names["default/a"].clone();
    assert!(adapter.free_name("default/a", &then).unwrap().is_some());
    make();
    let report = created("a", "id-1");
    adapter.observe("CreateSandbox", &report).unwrap();
    assert_eq!(adapter.free_name("default/a", &then).unwrap(), None);
    let live = adapter.snapshot().unwrap().sandboxes;
    assert_eq!(live["id-1"], "default/a");
}

/// By its head an interceptor is told from every other, also from one that was asked the same.
#[test]
fn two_ledgers_never_have_a_head_in_common() {
    let ledgers = ["one", "two"].map(|name| adapter(&scratch_ledger(name)));
    let heads = ledgers.map(|adapter| {
        adapter
            .decide("CreateSandbox", &create("a", &[DOCS]), Caller::Person)
            .unwrap();
        [1, 2].map(|revision| adapter.head_at(revision).unwrap().unwrap())
    });
    assert_ne!(heads[0][0], heads[1][0]);
    assert_ne!(heads[0][1], heads[1][1]);
}
