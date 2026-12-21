//! What was released for one sink, and who reads it.

use crate::support;
use crate::support::gateway::{self, create, created, policy, update, with_catalog};
use crate::support::{CATALOG, COLLECTOR, CUSTOMERS, DOCS, kernel, scratch_ledger, verified};
use piecemeal::catalog::Catalog;
use piecemeal::decider::Ruling;
use piecemeal::ledger::{self};
use piecemeal::openshell::Caller;
use piecemeal::openshell::{self};
use serde_json::json;
use std::thread;

/// What was released for a sink is read by a publisher that has nothing else. It is held
/// to that for as long as it lives, and a release is recorded once.
#[test]
fn a_reader_of_what_was_released_is_held_to_its_sink_for_good() {
    const RELEASES: &str = "releases.internal.test";
    let ledger = scratch_ledger("released");
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://{RELEASES}");
    let catalog = Catalog::read(CATALOG.replace(endpoint, &serving).as_bytes()).unwrap();
    let adapter = with_catalog(&ledger, catalog);
    let create = |name: &str, hosts: &[&str]| {
        adapter
            .decide("CreateSandbox", &create(name, hosts), Caller::Person)
            .unwrap()
    };
    let whole = |name: &str, hosts: &[&str]| {
        let change = update(name, json!({"policy": policy(hosts)}));
        adapter
            .decide("UpdateConfig", &change, Caller::Person)
            .unwrap()
    };
    let beyond = |ruling: Ruling| match ruling {
        Ruling::Unresolved(reason) => {
            assert!(
                reason.contains("may send to release-collector only"),
                "{reason}"
            )
        }
        other => panic!("{other:?}"),
    };

    // The docs hold the secret, and a publisher that reads them is refused the collector.
    assert!(matches!(
        create("writer", &[CUSTOMERS, DOCS]),
        Ruling::Approved { .. }
    ));
    assert!(matches!(
        create("leaky", &[DOCS, COLLECTOR]),
        Ruling::Rejected { .. }
    ));
    // One that reads what was released is not: nobody wrote the secret there.
    assert!(matches!(
        create("publisher", &[RELEASES, COLLECTOR]),
        Ruling::Approved { .. }
    ));
    adapter
        .observe("CreateSandbox", &created("publisher", "id-1"))
        .unwrap();
    // It may never reach the store as well, at its creation or later.
    beyond(create("both", &[RELEASES, COLLECTOR, DOCS]));
    beyond(whole("publisher", &[RELEASES, COLLECTOR, DOCS]));
    beyond(whole("publisher", &[DOCS]));
    // A sandbox that has a store may not be given what was released either.
    assert!(matches!(create("reader", &[DOCS]), Ruling::Approved { .. }));
    adapter
        .observe("CreateSandbox", &created("reader", "id-2"))
        .unwrap();
    beyond(whole("reader", &[RELEASES]));
    // A reader of the secret that reads it too is the kernel's to refuse.
    let secret = create("insider", &[CUSTOMERS, RELEASES, COLLECTOR]);
    let route = ["customer-data", "default/insider", "release-collector"];
    assert!(matches!(secret, Ruling::Rejected { route: found, .. } if found == route));

    let release = |sink: &str| openshell::Release {
        export: "exp_0123456789ab".into(),
        digest: "sha256:00".into(),
        sink: sink.into(),
        by: "operator".into(),
        reason: "reviewed release notes".into(),
    };
    let recorded = openshell::release(&adapter, &release("release-collector")).unwrap();
    assert!(recorded.is_some());
    assert_eq!(
        openshell::release(&adapter, &release("release-collector")).unwrap(),
        None
    );
    let unserved = openshell::release(&adapter, &release("public")).unwrap_err();
    assert!(
        unserved
            .to_string()
            .contains("not a sink the catalog says releases are served for")
    );
    let history = verified(&ledger).0;
    let basis = history.entries[recorded.unwrap() - 1]
        .basis
        .as_ref()
        .unwrap();
    let told = openshell::Basis::read(basis).unwrap().to_string();
    assert_eq!(
        told,
        "the release of exp_0123456789ab (sha256:00) to collector.public.test:443 by operator: \
         reviewed release notes"
    );

    // The release is decided again with the rest, and not under a catalog that serves no
    // releases for its sink.
    let serves = || Catalog::read(CATALOG.replace(endpoint, &serving).as_bytes()).unwrap();
    let again = ledger.with_file_name("again.sqlite");
    let approved =
        |entry: &&ledger::Entry| matches!(entry.decision, piecemeal::Decision::Approve(_));
    let took_effect = history.entries.iter().filter(approved).count();
    assert_eq!(
        openshell::rebase(kernel(), &history, serves(), "operator", &again).unwrap(),
        took_effect
    );
    let plain = support::catalog(CATALOG);
    let never = ledger.with_file_name("never.sqlite");
    let refused = openshell::rebase(kernel(), &history, plain, "operator", &never);
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("cannot be classified"), "{refused}");
}

/// What a policy calls reading may write, so where a sink's releases are served is exposed
/// like a store: by a sandbox that read a secret, and by what was there before a catalog
/// called it so.
#[test]
fn a_secret_does_not_leave_by_way_of_what_is_released() {
    const RELEASES: &str = "releases.internal.test";
    let endpoint = "    endpoint: https://collector.public.test:443";
    let releases = |host: &str| {
        let serving = format!("{endpoint}\n    releases: https://{host}");
        CATALOG.replace(endpoint, &serving)
    };
    let route = |ruling: Ruling| match ruling {
        Ruling::Rejected { route, .. } => route.join(" "),
        other => panic!("{other:?}"),
    };
    let ledger = scratch_ledger("leaves");
    let adapter = with_catalog(
        &ledger,
        Catalog::read(releases(RELEASES).as_bytes()).unwrap(),
    );
    let holder = create("holder", &[CUSTOMERS, RELEASES]);
    let holder = adapter
        .decide("CreateSandbox", &holder, Caller::Person)
        .unwrap();
    assert!(matches!(holder, Ruling::Approved { .. }), "{holder:?}");
    let publisher = create("publisher", &[RELEASES, COLLECTOR]);
    let by = "customer-data default/holder release-collector.releases default/publisher release-collector";
    assert_eq!(
        route(
            adapter
                .decide("CreateSandbox", &publisher, Caller::Person)
                .unwrap()
        ),
        by
    );

    // The docs hold the secret. Calling them releases does not make them clean.
    let ledger = scratch_ledger("renamed");
    let adapter = gateway::adapter(&ledger);
    let writer = create("writer", &[CUSTOMERS, DOCS]);
    adapter
        .decide("CreateSandbox", &writer, Caller::Person)
        .unwrap();
    let history = verified(&ledger).0;
    let docs = "  docs:\n    kind: git\n    endpoint: https://docs.internal.test:443\n";
    let renamed = releases(DOCS).replace(
        docs,
        "  other:\n    kind: git\n    endpoint: https://o.test\n",
    );
    let renamed = || Catalog::read(renamed.as_bytes()).unwrap();
    let out = ledger.with_file_name("renamed.sqlite");
    openshell::rebase(kernel(), &history, renamed(), "operator", &out).unwrap();
    let adapter = with_catalog(&out, renamed());
    let publisher = create("publisher", &[DOCS, COLLECTOR]);
    let by = "customer-data default/writer release-collector.releases default/publisher release-collector";
    assert_eq!(
        route(
            adapter
                .decide("CreateSandbox", &publisher, Caller::Person)
                .unwrap()
        ),
        by
    );
}

/// A adapter goes on from what others wrote. Releases that race are recorded once, and each
/// is made though others write all the while.
#[test]
fn releases_that_arrive_together_are_recorded_once() {
    let ledger = scratch_ledger("racing");
    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: https://rel.test");
    let listed = CATALOG.replace(endpoint, &serving);
    let open = || with_catalog(&ledger, Catalog::read(listed.as_bytes()).unwrap());
    // A release does not start a ledger: one that is missing was lost.
    drop(open());
    let release = |export: usize| openshell::Release {
        export: format!("exp_{export:012}"),
        digest: "sha256:00".into(),
        sink: "release-collector".into(),
        by: "operator".into(),
        reason: "reviewed".into(),
    };
    let recorded = thread::scope(|scope| {
        let releasing = |_| {
            scope.spawn(|| {
                let adapter = open();
                (0..8)
                    .filter(|export| {
                        openshell::release(&adapter, &release(*export))
                            .unwrap()
                            .is_some()
                    })
                    .count()
            })
        };
        let running: Vec<_> = (0..4).map(releasing).collect();
        let made = running.into_iter().map(|thread| thread.join().unwrap());
        made.sum::<usize>()
    });
    assert_eq!(recorded, 8);
    let (history, _) = verified(&ledger);
    assert_eq!(history.entries.len(), 9);
}
