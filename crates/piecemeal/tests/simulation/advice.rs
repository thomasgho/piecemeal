use crate::support::gateway::{create, created, deleted, update, with_catalog};
use crate::support::random::Random;
use crate::support::{Scratch, catalog, kernel, verified};
use piecemeal::decider::Ruling;
use piecemeal::openshell::{self, Adapter, Caller, Remedies};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

const CATALOG: &str = "version: 1
fleet: advice
secrets: {pay: {endpoint: 'https://pay.test'}, hr: {endpoint: 'https://hr.test'}}
stores: {a: {endpoint: 'https://a.test'}, b: {endpoint: 'https://b.test'}}
sinks: {mail: {endpoint: 'https://mail.out.test'}, blog: {endpoint: 'https://blog.out.test'}}
default: public
";
const HOSTS: [&str; 8] = [
    "pay.test",
    "hr.test",
    "a.test",
    "b.test",
    "mail.out.test",
    "blog.out.test",
    "*.out.test",
    "open.example",
];
const NAMES: [&str; 4] = ["w", "x", "y", "z"];

struct Request {
    name: &'static str,
    creating: bool,
    hosts: Vec<&'static str>,
}

impl Request {
    fn ask(&self, adapter: &Adapter, hosts: &[&str]) -> Ruling {
        let policy = create(self.name, hosts)["spec"]["policy"].clone();
        let (method, operation) = if self.creating {
            ("CreateSandbox", create(self.name, hosts))
        } else {
            ("UpdateConfig", update(self.name, json!({"policy": policy})))
        };
        adapter.decide(method, &operation, Caller::Person).unwrap()
    }

    fn is_allowed(&self, adapter: &Adapter, hosts: &[&str]) -> bool {
        let ruling = self.ask(adapter, hosts);
        matches!(ruling, Ruling::Approved { .. } | Ruling::Unaffected)
    }
}

fn delete(adapter: &Adapter, id: &str) {
    let gone: Value = deleted(id, "DELETION_OUTCOME_COMPLETED");
    adapter.observe("DeleteSandbox", &gone).unwrap();
}

fn advice(ledger: &Path, revision: usize) -> Option<Remedies> {
    let history = verified(ledger).history;
    openshell::remedies(&kernel(), ledger, &history, revision).unwrap()
}

/// Follows every piece of advice on a copy of the ledger, and tries every single step that was
/// not advised.
fn check(ledger: &Path, request: &Request, live: &[(&'static str, String)], found: &Remedies) {
    let after = |action: &dyn Fn(&Adapter) -> bool| {
        let copy = ledger.with_extension("copy");
        fs::copy(ledger, &copy).unwrap();
        action(&with_catalog(&copy, catalog(CATALOG)))
    };
    let hosts = &request.hosts;
    assert!(!found.nothing_needed);
    let is_named = |host: &str, left_out: &[String]| left_out.contains(&format!("{host}:443"));
    for left_out in &found.without {
        let left = hosts.iter().filter(|host| !is_named(host, left_out));
        let left: Vec<&str> = left.copied().collect();
        assert!(left.len() + left_out.len() == hosts.len());
        assert!(after(&|adapter| request.is_allowed(adapter, &left)));
    }
    for host in hosts {
        let left: Vec<&str> = hosts
            .iter()
            .filter(|other| *other != host)
            .copied()
            .collect();
        let works = after(&|adapter| request.is_allowed(adapter, &left));
        let is_advised = found
            .without
            .iter()
            .any(|left_out| is_named(host, left_out));
        assert!(!works || is_advised, "{host} of {hosts:?}: {found:?}");
    }
    for (name, id) in live.iter().filter(|(name, _)| *name != request.name) {
        let works = after(&|adapter| {
            delete(adapter, id);
            request.is_allowed(adapter, hosts)
        });
        let is_advised = found.once_deleted.contains(&format!("default/{name}"));
        assert_eq!(works, is_advised, "{name}: {found:?}");
    }
}

fn play(seed: u64) -> [usize; 3] {
    let mut random = Random::new(seed);
    let scratch = Scratch::new("advice");
    let ledger = scratch.ledger();
    let adapter = with_catalog(&ledger, catalog(CATALOG));
    let mut live: Vec<(&'static str, String)> = Vec::new();
    let mut refused: Vec<usize> = Vec::new();
    let mut seen = [0; 3];
    for step in 0..12 {
        let name = NAMES[random.below(NAMES.len())];
        let known = live.iter().position(|(other, _)| *other == name);
        if random.below(5) == 0
            && let Some(index) = known
        {
            delete(&adapter, &live.remove(index).1);
            continue;
        }
        let count = 1 + random.below(2);
        let mut hosts: Vec<&str> = (0..count)
            .map(|_| HOSTS[2 + random.below(HOSTS.len() - 2)])
            .collect();
        // A secret comes late, to a fleet that can already send.
        if step > 3 && random.below(3) == 0 {
            hosts.push(HOSTS[random.below(2)]);
        }
        hosts.sort();
        hosts.dedup();
        let creating = known.is_none();
        let request = Request {
            name,
            creating,
            hosts,
        };
        match request.ask(&adapter, &request.hosts) {
            Ruling::Rejected { revision, .. } => {
                let found = advice(&ledger, revision).unwrap();
                check(&ledger, &request, &live, &found);
                seen[0] += found.without.len();
                seen[1] += found.once_deleted.len();
                refused.push(revision);
            }
            Ruling::Approved { .. } if creating => {
                let id = format!("id-{step}");
                adapter
                    .observe("CreateSandbox", &created(name, &id))
                    .unwrap();
                live.push((name, id));
            }
            _ => {}
        }
    }
    seen[2] = refused.len();
    seen
}

#[test]
fn advice_is_true_and_complete() {
    let mut seen = [0; 3];
    for seed in 0..40 {
        for (total, count) in seen.iter_mut().zip(play(seed)) {
            *total += count;
        }
    }
    let [without, once_deleted, refusals] = seen;
    assert!(
        without > 50 && once_deleted > 5 && refusals > 50,
        "{seen:?}"
    );
}
