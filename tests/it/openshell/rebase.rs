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

    approved(create("agent", &["pypi.org"]));
    let secret = create("agent", &["pypi.org", CUSTOMERS]);
    assert!(matches!(secret, Ruling::Rejected { .. }));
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
    let publisher = rebased.decide(
        "CreateSandbox",
        &gateway::create("publisher", &[DOCS, COLLECTOR]),
        Caller::Person,
    );
    assert!(matches!(publisher, Ok(Ruling::Rejected { .. })));
    assert!(matches!(
        create("agent", &["pypi.org", CUSTOMERS]),
        Ruling::Rejected { .. }
    ));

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
    assert_eq!(change(whole("reader", &[])), Ruling::Unaffected);

    let history = |path: &Path| verified(path).0;
    let stricter = ledger.with_file_name("strict.sqlite");
    assert_eq!(
        openshell::rebase(kernel(), &history(&ledger), strict(), "operator", &stricter).unwrap(),
        6
    );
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
    assert!(matches!(
        create(&adapter, "agent", &[CUSTOMERS]),
        Ruling::Approved { .. }
    ));
}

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

    let gone = deleted("id-1", "DELETION_OUTCOME_COMPLETED");
    assert!(adapter.observe("DeleteSandbox", &gone).unwrap().is_some());
    rebase("moved", catalog(COLLECTOR, "rel2.test", "")).unwrap_err();
}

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

    let archive = "archive:\n    kind: git\n    endpoint: https://mirror.test";
    let split = CATALOG.replace(docs, &format!("{docs}\n  {archive}"));
    let error = rebase(&recorded, "split", &split).unwrap_err();
    assert!(
        error.contains("docs may hold a secret at mirror.test:443"),
        "{error}"
    );
    let trusted = CATALOG.replace("trusted:", "trusted:\n  - https://mirror.test");
    for listed in [CATALOG, &trusted] {
        rebase(&recorded, "dropped", listed).unwrap_err();
    }

    let secret = CATALOG
        .replace(&format!("  {docs}\n"), "  wiki:\n    kind: git\n    endpoint: https://wiki.test\n")
        .replace("secret:\n", "secret:\n  docs:\n    endpoint: https://docs.internal.test\n    also: [https://mirror.test]\n");
    let between = rebase(&recorded, "between", &secret).unwrap();
    let moved = mirrored.replace(CUSTOMERS, "new.internal.test");
    let error = rebase(&history(&between), "back", &moved).unwrap_err();
    assert!(error.contains("may hold a secret at"), "{error}");
    let kept = mirrored.replace(
        "endpoint: https://customers.internal.test:443",
        "endpoint: https://new.internal.test\n    also: [https://customers.internal.test]",
    );
    rebase(&history(&between), "kept", &kept).unwrap();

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
