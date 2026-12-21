//! Putting another catalog to a recorded history.

use crate::support::gateway::{
    self, adapter, create, created, deleted, policy, update, with_catalog,
};
use crate::support::{
    CATALOG, COLLECTOR, CUSTOMERS, DOCS, catalog, kernel, scratch_ledger, verified,
};
use piecemeal::catalog::Catalog;
use piecemeal::decider::Ruling;
use piecemeal::ledger::{self};
use piecemeal::openshell::Caller;
use piecemeal::openshell::{self, Adapter};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// A catalog says what every recorded edge meant, so it is put to the whole history: what
/// was approved must be approved again from the endpoints it was decided from.
#[test]
fn a_history_is_decided_again_under_another_catalog() {
    let ledger = scratch_ledger("rebase");
    let adapter = adapter(&ledger);
    let create = |name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    let approved =
        |ruling: Ruling| assert!(matches!(ruling, Ruling::Approved { .. }), "{ruling:?}");

    // An agent that uses a package index cannot be given the secret.
    approved(create("agent", &["pypi.org"]));
    let secret = create("agent", &["pypi.org", CUSTOMERS]);
    assert!(matches!(secret, Ruling::Rejected { .. }));
    // A writer leaves the secret in the store and is deleted.
    approved(create("writer", &[CUSTOMERS, DOCS]));
    adapter
        .observe("CreateSandbox", &created("writer", "id-1"))
        .unwrap();
    adapter
        .observe(
            "DeleteSandbox",
            &deleted("id-1", "DELETION_OUTCOME_COMPLETED"),
        )
        .unwrap();
    approved(create("sender", &["x.example", COLLECTOR]));
    let history = verified(&ledger).0;
    assert_eq!(history.entries.len(), 7);

    // The operator trusts the package index. The agent then reaches nothing public, under
    // every revision, and may be given the secret.
    let trusting = CATALOG.replace("trusted:", "trusted:\n  - https://pypi.org");
    let trusting = || Catalog::read(trusting.as_bytes()).unwrap();
    let out = ledger.with_file_name("trusting.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history, trusting(), "operator", &out).unwrap(),
        6
    );
    let rebased = with_catalog(&out, trusting());
    let both = gateway::create("agent", &["pypi.org", CUSTOMERS]);
    approved(
        rebased
            .decide("CreateSandbox", &both, Caller::Person)
            .unwrap(),
    );
    // What the deleted writer left in the store is still there.
    let publisher = rebased.decide(
        "CreateSandbox",
        &gateway::create("publisher", &[DOCS, COLLECTOR]),
        Caller::Person,
    );
    assert!(matches!(publisher, Ok(Ruling::Rejected { .. })));
    // The old ledger is as it was, and still refuses what it refused.
    assert!(matches!(
        create("agent", &["pypi.org", CUSTOMERS]),
        Ruling::Rejected { .. }
    ));

    // A catalog that lists a secret where a sandbox already goes would have refused that
    // sandbox. It is turned down, with the revision and the route, and leaves no ledger.
    let listing = CATALOG.replace(
        "secret:",
        "secret:\n  more:\n    endpoint: https://x.example",
    );
    let listing = Catalog::read(listing.as_bytes()).unwrap();
    let refused = ledger.with_file_name("listing.sqlite");
    let error = openshell::rebase(kernel(), &history, listing, "operator", &refused).unwrap_err();
    let expected =
        "under this catalog revision 7 would have been refused: more → default/sender → ";
    assert!(error.to_string().contains(expected), "{error}");
    assert_eq!(error.kind(), piecemeal::ErrorKind::Invalid);
    assert!(!refused.exists());

    let taken = openshell::rebase(kernel(), &history, trusting(), "operator", &out).unwrap_err();
    assert!(
        taken.to_string().contains("there is a ledger here already"),
        "{taken}"
    );
}

/// A grant that is let through is recorded for what it was decided from, also where it
/// adds no edge: under another catalog the same endpoints may lead somewhere.
#[test]
fn a_stricter_catalog_is_put_to_grants_that_added_nothing() {
    let ledger = scratch_ledger("noted");
    let trusting = CATALOG.replace("trusted:", "trusted:\n  - https://pypi.org");
    let trusting = || Catalog::read(trusting.as_bytes()).unwrap();
    let strict = || catalog(CATALOG);
    let adapter = with_catalog(&ledger, trusting());
    let create = |adapter: &Adapter, name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    let noted = |revision| Ruling::Approved {
        revision,
        newly_exposed: vec![],
    };

    // The index is trusted, so the agent is given no edge. Its policy is recorded all the
    // same, and not again when the sandbox sends it back.
    let whole = |name: &str, hosts: &[&str]| update(name, json!({"policy": policy(hosts)}));
    let change = |operation: Value| {
        adapter
            .decide("UpdateConfig", &operation, Caller::Person)
            .unwrap()
    };
    assert_eq!(create(&adapter, "agent", &["pypi.org"]), noted(2));
    adapter
        .observe("CreateSandbox", &created("agent", "id-1"))
        .unwrap();
    assert_eq!(change(whole("agent", &["pypi.org"])), Ruling::Unaffected);
    // So is a policy that names another host and gives edges that are in force already.
    let reader = create(&adapter, "reader", &[DOCS]);
    assert!(matches!(reader, Ruling::Approved { revision: 4, .. }));
    adapter
        .observe("CreateSandbox", &created("reader", "id-2"))
        .unwrap();
    assert_eq!(change(whole("reader", &[DOCS, "pypi.org"])), noted(6));
    assert_eq!(
        change(whole("reader", &[DOCS, "pypi.org"])),
        Ruling::Unaffected
    );
    // A policy that leads nowhere under any catalog is not.
    assert_eq!(change(whole("reader", &[])), Ruling::Unaffected);

    let history = |path: &Path| verified(path).0;
    // Without that trust the agent reaches a host nobody listed, and cannot be given the
    // secret. The same holds after going to the trusting catalog and back.
    let stricter = ledger.with_file_name("strict.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history(&ledger), strict(), "operator", &stricter).unwrap(),
        6
    );
    // Each ledger also says which one it was made from.
    let back = ledger.with_file_name("back.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history(&stricter), trusting(), "operator", &back).unwrap(),
        7
    );
    let again = ledger.with_file_name("again.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history(&back), strict(), "operator", &again).unwrap(),
        8
    );
    for rebased in [&stricter, &again] {
        let adapter = with_catalog(rebased, strict());
        let secret = create(&adapter, "agent", &[CUSTOMERS]);
        let route = ["customer-data", "default/agent", "public"];
        assert!(matches!(secret, Ruling::Rejected { route: found, .. } if found == route));
    }
    // Under the trusting catalog it still can.
    assert!(matches!(
        create(&adapter, "agent", &[CUSTOMERS]),
        Ruling::Approved { .. }
    ));
}

/// A catalog that starts to serve releases at a host is put to everything a sandbox was
/// ever given, not to each of its policies alone.
#[test]
fn a_catalog_that_starts_to_serve_releases_is_held_to_its_rule() {
    const RELEASES: &str = "releases.internal.test";
    let ledger = scratch_ledger("serving");
    let adapter = adapter(&ledger);
    adapter
        .decide("CreateSandbox", &create("a", &[DOCS]), Caller::Person)
        .unwrap();
    adapter
        .observe("CreateSandbox", &created("a", "id-1"))
        .unwrap();
    let wider = update("a", json!({"policy": policy(&[RELEASES])}));
    let wider = adapter
        .decide("UpdateConfig", &wider, Caller::Person)
        .unwrap();
    assert!(
        matches!(wider, Ruling::Approved { revision: 4, .. }),
        "{wider:?}"
    );
    let history = verified(&ledger).0;
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://{RELEASES}");
    let catalog = Catalog::read(CATALOG.replace(endpoint, &serving).as_bytes()).unwrap();
    let out = ledger.with_file_name("out.sqlite");
    let error = openshell::rebase(kernel(), &history, catalog, "operator", &out).unwrap_err();
    let expected = "revision 4 cannot be classified: a sandbox that reads what was released";
    assert!(error.to_string().contains(expected), "{error}");
}

/// A release is of bytes for a place, and whoever read them keeps them. Another catalog
/// neither sends them elsewhere under the sink's name nor lets a reader go.
#[test]
fn another_catalog_does_not_loosen_what_was_released() {
    let catalog = |sink: &str, releases: &str, more: &str| {
        let endpoint = "    endpoint: https://collector.public.test:443";
        let serving =
            format!("    endpoint: https://{sink}\n    releases: https://{releases}{more}");
        Catalog::read(CATALOG.replace(endpoint, &serving).as_bytes()).unwrap()
    };
    let ledger = scratch_ledger("moved");
    let adapter = with_catalog(&ledger, catalog(COLLECTOR, "rel.test", ""));
    let decide = |method: &str, operation: Value| {
        adapter.decide(method, &operation, Caller::Person).unwrap()
    };
    let reader = decide("CreateSandbox", create("p", &["rel.test"]));
    assert!(matches!(reader, Ruling::Approved { .. }));
    let created = created("p", "id-1");
    adapter.observe("CreateSandbox", &created).unwrap();
    let rebase = |name: &str, catalog: Catalog| {
        let history = verified(&ledger).0;
        let out = ledger.with_file_name(name);
        let _ = fs::remove_file(&out);
        let rebased = openshell::rebase(kernel(), &history, catalog, "operator", &out);
        assert_eq!(rebased.is_ok(), out.exists());
        rebased.map_err(|error| error.to_string())
    };
    // Nothing was released yet, so nobody holds any of it.
    rebase("before", catalog(COLLECTOR, "rel2.test", "")).unwrap();

    let release = openshell::Release {
        export: "exp_0123456789ab".into(),
        digest: "sha256:00".into(),
        sink: "release-collector".into(),
        by: "operator".into(),
        reason: "reviewed".into(),
    };
    openshell::release(&adapter, &release).unwrap();
    for (name, moved) in [
        ("unlisted", catalog(COLLECTOR, "rel2.test", "")),
        (
            "another",
            catalog(
                COLLECTOR,
                "rel2.test",
                "\n  other:\n    endpoint: https://other.test\n    releases: https://rel.test",
            ),
        ),
    ] {
        let error = rebase(name, moved).unwrap_err();
        assert!(
            error.contains("served from rel.test:443, and the catalog now has them at"),
            "{name}: {error}"
        );
    }
    let old = format!("\n  old:\n    endpoint: https://{COLLECTOR}");
    let error = rebase("elsewhere", catalog("attacker.test", "rel.test", &old)).unwrap_err();
    assert!(
        error.contains("now has them at attacker.test:443 and rel.test:443"),
        "{error}"
    );
    rebase("same", catalog(COLLECTOR, "rel.test", "")).unwrap();

    // The bytes may still be served where they were, so a reader that is gone changes nothing.
    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    assert!(adapter.observe("DeleteSandbox", &gone).unwrap().is_some());
    rebase("moved", catalog(COLLECTOR, "rel2.test", "")).unwrap_err();
}

/// A catalog says what a place is now, and a rebase puts it to a time when places were
/// others. A secret that moved must not leave what was learned at its old place behind.
#[test]
fn a_secret_that_moved_is_still_known_where_it_was_learned() {
    let ledger = scratch_ledger("moved-secret");
    let serving = adapter(&ledger);
    let make = |adapter: &Adapter, name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    make(&serving, "writer", &[CUSTOMERS, DOCS]);
    serving
        .observe("CreateSandbox", &created("writer", "id-1"))
        .unwrap();
    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    serving.observe("DeleteSandbox", &gone).unwrap().unwrap();
    let recorded = |path: &Path| verified(path);
    let (history, _) = recorded(&ledger);
    let rebase = |name: &str, listed: &str| {
        let out = ledger.with_file_name(name);
        let catalog = Catalog::read(listed.as_bytes()).unwrap();
        openshell::rebase(kernel(), &history, catalog, "operator", &out).map(|_| out)
    };
    let old = "endpoint: https://customers.internal.test:443";
    let new = "endpoint: https://new.internal.test";
    let lost = rebase("lost", &CATALOG.replace(old, new)).unwrap_err();
    let lost = lost.to_string();
    assert!(
        lost.contains("customer-data may hold a secret at customers.internal.test:443"),
        "{lost}"
    );
    assert!(!ledger.with_file_name("lost").exists());

    let both = CATALOG.replace(old, &format!("{new}\n    also: [https://{CUSTOMERS}]"));
    let out = rebase("both", &both).unwrap();
    let (after, outcome) = recorded(&out);
    assert!(outcome.exposed.contains(&"docs".to_string()));
    // The new ledger says which one it was made from, and who made it.
    let last = after.entries.last().unwrap().basis.as_ref().unwrap();
    assert_eq!(
        (&last["event"], &last["previous_head"], &last["by"]),
        (
            &json!("ledger_rebased"),
            &json!(history.head),
            &json!("operator")
        )
    );
    let both = with_catalog(&out, Catalog::read(both.as_bytes()).unwrap());
    for hosts in [&["new.internal.test", COLLECTOR][..], &[DOCS, COLLECTOR]] {
        let ruling = make(&both, "publisher", hosts);
        assert!(matches!(ruling, Ruling::Rejected { .. }), "{ruling:?}");
    }
}

/// What a place may hold stays with the place, through any number of catalogs and whatever
/// they call it.
#[test]
fn no_catalog_makes_a_place_clean_that_may_hold_a_secret() {
    let docs = "docs:\n    kind: git\n    endpoint: https://docs.internal.test:443";
    let mirrored = CATALOG.replace(docs, &format!("{docs}\n    also: [https://mirror.test]"));
    let ledger = scratch_ledger("places-kept");
    let serving = with_catalog(&ledger, Catalog::read(mirrored.as_bytes()).unwrap());
    let ruling = serving
        .decide(
            "CreateSandbox",
            &create("writer", &[CUSTOMERS, DOCS]),
            Caller::Person,
        )
        .unwrap();
    assert!(matches!(ruling, Ruling::Approved { .. }));
    serving
        .observe("CreateSandbox", &created("writer", "id-1"))
        .unwrap();
    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    serving.observe("DeleteSandbox", &gone).unwrap().unwrap();
    let history = |path: &Path| verified(path).0;
    let rebase = |history: &ledger::History, name: &str, listed: &str| {
        let out = ledger.with_file_name(name);
        let catalog = Catalog::read(listed.as_bytes()).unwrap();
        let rebased = openshell::rebase(kernel(), history, catalog, "operator", &out);
        assert_eq!(rebased.is_ok(), out.exists());
        rebased.map(|_| out).map_err(|error| error.to_string())
    };
    let recorded = history(&ledger);

    // One store becomes two, and nothing was ever written to the second by its name.
    let archive = "archive:\n    kind: git\n    endpoint: https://mirror.test";
    let split = CATALOG.replace(docs, &format!("{docs}\n  {archive}"));
    let error = rebase(&recorded, "split", &split).unwrap_err();
    assert!(
        error.contains("docs may hold a secret at mirror.test:443"),
        "{error}"
    );
    // Nor does the place become one that nobody looks at.
    let trusted = CATALOG.replace("trusted:", "trusted:\n  - https://mirror.test");
    for listed in [CATALOG, &trusted] {
        rebase(&recorded, "dropped", listed).unwrap_err();
    }

    // A store that is a secret for a while is still not clean as a store.
    let secret = CATALOG
        .replace(&format!("  {docs}\n"), "  wiki:\n    kind: git\n    endpoint: https://wiki.test\n")
        .replace("secret:\n", "secret:\n  docs:\n    endpoint: https://docs.internal.test\n    also: [https://mirror.test]\n");
    let between = rebase(&recorded, "between", &secret).unwrap();
    let moved = mirrored.replace(CUSTOMERS, "new.internal.test");
    let error = rebase(&history(&between), "back", &moved).unwrap_err();
    assert!(error.contains("may hold a secret at"), "{error}");
    // With the old place of the secret kept it goes back, and docs is as it was.
    let kept = mirrored.replace(
        "endpoint: https://customers.internal.test:443",
        "endpoint: https://new.internal.test\n    also: [https://customers.internal.test]",
    );
    rebase(&history(&between), "kept", &kept).unwrap();

    // Nor does it come clean by being a secret of its own for a while, which no policy reached
    // under any name.
    let split = CATALOG
        .replace(
            docs,
            "docs:\n    kind: git\n    endpoint: https://docs.internal.test",
        )
        .replace(
            "secret:\n",
            "secret:\n  archive:\n    endpoint: https://mirror.test\n",
        );
    let apart = rebase(&recorded, "apart", &split).unwrap();
    let archive = split
        .replace("  archive:\n    endpoint: https://mirror.test\n", "")
        .replace(
            "stores:\n",
            "stores:\n  archive:\n    kind: git\n    endpoint: https://mirror.test\n",
        );
    let error = rebase(&history(&apart), "clean", &archive).unwrap_err();
    assert!(
        error.contains("may hold a secret at mirror.test:443"),
        "{error}"
    );

    // A history that was exported is the same history.
    let agent = with_catalog(&ledger, Catalog::read(mirrored.as_bytes()).unwrap());
    let ruling = agent
        .decide(
            "CreateSandbox",
            &create("agent", &[CUSTOMERS]),
            Caller::Person,
        )
        .unwrap();
    assert!(matches!(ruling, Ruling::Approved { .. }));
    let live = history(&ledger);
    let read = ledger::History::read(serde_json::to_vec(&live).unwrap().as_slice()).unwrap();
    assert_eq!(
        read.edges_in_force("default/agent"),
        live.edges_in_force("default/agent")
    );
    assert!(!read.edges_in_force("default/agent").is_empty());
}
