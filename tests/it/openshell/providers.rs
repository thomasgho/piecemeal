//! What a provider adds to the sandboxes that have it.

use crate::support::gateway::{
    self, adapter, create, created, deleted, profile, revision, with_catalog,
};
use crate::support::{
    CATALOG, COLLECTOR, CUSTOMERS, DOCS, kernel, scratch_ledger, strings, verified,
};
use piecemeal::catalog::Catalog;
use piecemeal::decider::Ruling;
use piecemeal::openshell::Caller;
use piecemeal::openshell::{self};
use serde_json::{Value, json};

/// A sandbox gets what its provider's profile reaches with its own policy, and is decided
/// for both together.
#[test]
fn a_provider_counts_for_the_sandbox_that_has_it() {
    let ledger = scratch_ledger("providers");
    let adapter = adapter(&ledger);
    let scope = json!({"workspace": "default"});
    let ask = |method: &str, mut operation: Value| {
        operation["workspaceScope"] = scope.clone();
        adapter.decide(method, &operation, Caller::Person).unwrap()
    };
    let import = |id: &str, hosts: &[&str]| {
        let mut profile = profile(id, hosts);
        profile["annotations"] = json!({"piecemeal/profile": format!("default/{id}")});
        ask(
            "ImportProviderProfiles",
            json!({"profiles": [{"profile": profile}]}),
        )
    };
    let imported = |id: &str| {
        let labelled =
            json!({"id": id, "annotations": {"piecemeal/profile": format!("default/{id}")}});
        let response = json!({"imported": true, "profiles": [labelled]});
        adapter
            .observe("ImportProviderProfiles", &response)
            .unwrap();
    };
    let provide = |name: &str, kind: &str| {
        let provider =
            json!({"metadata": {"name": name}, "type": kind, "profileWorkspace": "default"});
        ask("CreateProvider", json!({"provider": provider}))
    };
    let provided = |name: &str| {
        let response = json!({"provider": {"metadata": {"name": name, "workspace": "default"}}});
        adapter.observe("CreateProvider", &response).unwrap();
    };
    let create = |name: &str, hosts: &[&str], provider: &str| {
        let mut operation = create(name, hosts);
        operation["spec"]["providers"] = json!([provider]);
        ask("CreateSandbox", operation)
    };
    let attach = |sandbox: &str, provider: &str| {
        let operation = json!({"sandbox": sandbox, "provider": provider});
        ask("AttachSandboxProvider", operation)
    };
    let unresolved = |ruling: Ruling, expected: &str| match ruling {
        Ruling::Unresolved(reason) => assert!(reason.contains(expected), "{reason}"),
        other => panic!("{expected}: {other:?}"),
    };
    let approved =
        |ruling: Ruling| assert!(matches!(ruling, Ruling::Approved { .. }), "{ruling:?}");

    // A provider that was there before the interceptor could be of any type.
    unresolved(create("early", &[], "mine"), "creating the provider");
    assert_eq!(revision(&adapter), 1);

    approved(import("records", &[CUSTOMERS]));
    unresolved(provide("mine", "records"), "importing the provider profile");
    imported("records");
    approved(provide("mine", "records"));
    unresolved(create("early", &[], "mine"), "creating the provider");
    provided("mine");
    // Its reports told all there is to tell.
    let before = revision(&adapter);
    provided("mine");
    imported("records");
    assert_eq!(provide("mine", "records"), Ruling::Unaffected);
    assert_eq!(import("records", &[CUSTOMERS]), Ruling::Unaffected);
    assert_eq!(revision(&adapter), before);

    let route = strings(&["customer-data", "default/agent", "release-collector"]);
    match create("agent", &[COLLECTOR], "mine") {
        Ruling::Rejected { route: found, .. } => assert_eq!(found, route),
        other => panic!("{other:?}"),
    }
    // What was refused has no provider, so the profile can still be given more.
    approved(import("records", &[CUSTOMERS, DOCS]));
    match create("agent", &[], "mine") {
        Ruling::Approved { newly_exposed, .. } => {
            assert_eq!(newly_exposed, strings(&["default/agent", "docs"]));
        }
        other => panic!("{other:?}"),
    }
    let wider = import("records", &[CUSTOMERS, DOCS, COLLECTOR]);
    unresolved(wider, "has or had a provider of the type default/records");
    assert_eq!(import("records", &[DOCS]), Ruling::Unaffected);

    // A provider is attached to a sandbox the gateway reported, and is a change like another.
    approved(import("out", &[COLLECTOR]));
    imported("out");
    approved(provide("out", "out"));
    provided("out");
    unresolved(attach("agent", "out"), "has not reported creating");
    adapter
        .observe("CreateSandbox", &created("agent", "id-1"))
        .unwrap();
    match attach("agent", "out") {
        Ruling::Rejected { route: found, .. } => assert_eq!(found, route),
        other => panic!("{other:?}"),
    }
    assert_eq!(attach("agent", "mine"), Ruling::Unaffected);

    // What a profile names that nobody can classify is said to come from it.
    approved(import("odd", &["10.0.5.20"]));
    imported("odd");
    approved(provide("odd", "odd"));
    provided("odd");
    unresolved(
        create("plain", &[], "odd"),
        "its provider default/odd may add what its profile was once allowed: 10.0.5.20",
    );

    // A profile that names no endpoint adds none, and is held to that while it is in use.
    approved(import("bare", &[]));
    imported("bare");
    approved(provide("bare", "bare"));
    provided("bare");
    approved(attach("agent", "bare"));
    unresolved(import("bare", &[COLLECTOR]), "of the type default/bare");

    // The ledger holds all of it: an interceptor that starts again answers the same, also
    // under another catalog, and a deleted sandbox no longer has a provider.
    let looser = CATALOG.replace(
        "  - https://inference",
        "  - https://other.test:443\n  - https://inference",
    );
    let read = || Catalog::read(looser.as_bytes()).unwrap();
    let out = scratch_ledger("providers-rebased");
    drop(adapter);
    let (history, _) = verified(&ledger);
    openshell::rebase(kernel(), &history, read(), "operator", &out).unwrap();
    for adapter in [gateway::adapter(&ledger), with_catalog(&out, read())] {
        let import = |hosts: &[&str]| {
            let mut bare = profile("bare", hosts);
            bare["annotations"] = json!({"piecemeal/profile": "default/bare"});
            let profiles = json!([{"profile": bare}]);
            let operation = json!({"profiles": profiles, "workspaceScope": scope});
            adapter
                .decide("ImportProviderProfiles", &operation, Caller::Person)
                .unwrap()
        };
        unresolved(import(&[COLLECTOR]), "default/bare");
        adapter
            .observe(
                "DeleteSandbox",
                &deleted("id-1", "DELETION_OUTCOME_COMPLETED"),
            )
            .unwrap();
        approved(import(&[COLLECTOR]));
    }
}
