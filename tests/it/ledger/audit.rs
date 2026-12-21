//! A history that was exported, checked without its ledger.

use super::chain;
use crate::support::command::{on_ledger, refused, status};
use crate::support::{CATALOG, PLAN, Scratch, catalog};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

#[test]
fn an_exported_history_verifies_only_against_its_own_head() {
    let scratch = Scratch::new("audit");
    let ledger = scratch.ledger();
    on_ledger(&["record", "-", "--create"], &ledger, PLAN);
    let head = status(&ledger)["head"].as_str().unwrap().to_string();
    let out = scratch.file("fleet.pma");
    let path = out.to_str().unwrap();

    let export = on_ledger(&["audit", "export", "--out", path], &ledger, "");
    assert_eq!(export.status.code(), Some(0));
    for private in [&ledger, &out] {
        let mode =
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(private).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600, "{}", private.display());
    }
    assert!(String::from_utf8_lossy(&export.stdout).contains(&head));
    let again = on_ledger(&["audit", "export", "--out", path], &ledger, "");
    refused(&again, "exists");

    let replay = |file: &Path, expected: &str| {
        let args = [
            "audit",
            "replay",
            file.to_str().unwrap(),
            "--expected-head",
            expected,
        ];
        on_ledger(&args, &ledger, "")
    };
    let verified = replay(&out, &head);
    assert_eq!(verified.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&verified.stdout).contains("Verified 4 decisions"));
    assert_eq!(replay(&out, &"0".repeat(64)).status.code(), Some(1));

    let bundle: Value = serde_json::from_slice(&fs::read(&out).unwrap()).unwrap();
    assert_eq!(chain(&bundle), head);
    let altered = scratch.file("altered.pma");
    let mismatch = |bundle: &Value, expected: &str, reason: &str| {
        fs::write(&altered, bundle.to_string()).unwrap();
        let output = replay(&altered, expected);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(output.stdout.is_empty());
        assert!(message.contains(reason), "{message}");
    };

    let mut approved = bundle.clone();
    approved["entries"][3]["decision"] = json!({"approve": []});
    mismatch(&approved, &head, "the entries chain to head");
    let forged = chain(&approved);
    approved["head"] = json!(forged);
    mismatch(&approved, &forged, "revision 4 was recorded as");
    mismatch(&approved, &head, "the bundle has head");

    let mut shorter = bundle.clone();
    shorter["entries"].as_array_mut().unwrap().pop();
    mismatch(&shorter, &head, "the entries chain to head");

    let mut later = bundle.clone();
    later["version"] = json!(2);
    mismatch(&later, &head, "unsupported format 2");

    fs::write(&altered, "not a bundle").unwrap();
    refused(&replay(&altered, &head), "expected");
}

/// An exported history says which catalog it was decided with and what each entry was
/// decided from, and neither can be changed.
#[test]
fn a_history_is_chained_to_its_catalog_and_its_policies() {
    let scratch = Scratch::new("chained");
    let ledger = scratch.ledger();
    let writer = [
        "record",
        "--create",
        "--new-sandbox",
        "writer",
        "--policy",
        "examples/release/writer.yaml",
        "--catalog",
        "examples/release/piecemeal.yaml",
    ];
    assert!(on_ledger(&writer, &ledger, "").status.success());
    let exported = scratch.file("policies.pma");
    let out = exported.to_str().unwrap();
    assert!(
        on_ledger(&["audit", "export", "--out", out], &ledger, "")
            .status
            .success()
    );
    let head = status(&ledger)["head"].as_str().unwrap().to_string();
    let replay = |file: &Path| {
        on_ledger(
            &[
                "audit",
                "replay",
                file.to_str().unwrap(),
                "--expected-head",
                &head,
            ],
            &ledger,
            "",
        )
    };
    assert!(replay(&exported).status.success());
    let bundle: Value = serde_json::from_slice(&fs::read(&exported).unwrap()).unwrap();
    assert_eq!(bundle["catalog"], catalog(CATALOG).text());
    let basis = &bundle["entries"][0]["basis"];
    assert_eq!(basis["node"], "writer");
    assert_eq!(basis["endpoints"][0]["host"], "customers.internal.test");
    let mut forged = bundle.clone();
    forged["entries"][0]["basis"]["endpoints"][0]["host"] = json!("example.com");
    let mut dropped = bundle.clone();
    dropped["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("basis");
    for other in [forged, dropped] {
        let altered = scratch.file("altered.pma");
        fs::write(&altered, other.to_string()).unwrap();
        let output = replay(&altered);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(message.contains("the entries chain to head"), "{message}");
    }
    for change in [json!("0".repeat(64)), Value::Null] {
        let mut other = bundle.clone();
        other["catalog"] = change;
        let altered = scratch.file("altered.pma");
        fs::write(&altered, other.to_string()).unwrap();
        let output = replay(&altered);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(message.contains("the entries chain to head"), "{message}");
    }
}
