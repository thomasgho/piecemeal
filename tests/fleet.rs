//! Generated fleets, decided by the gate and by a model that knows nothing of the kernel.
//!
//! The model keeps the edges that were approved and takes a node to be exposed when it can
//! be reached from a secret along them. It rejects a change that would let a sink be
//! reached. Every ruling of the gate must be the model's, and the ledger that results must
//! replay to the model's state.

use piecemeal::Kernel;
use piecemeal::admission::{Gate, Ruling};
use piecemeal::catalog::Catalog;
use piecemeal::ledger::{self, Ledger};
use piecemeal::openshell::{Adapter, Mode};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

type Edge = (String, String);

/// A small generator, so that a failure can be reproduced from its seed.
struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        let step = self.0.wrapping_mul(6364136223846793005);
        self.0 = step.wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % bound
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Secret,
    Store,
    Sink,
    Trusted,
}

/// What a fleet's catalog lists: a name, what it is and the zone its host is in.
struct Fleet {
    listed: Vec<(String, Kind, &'static str)>,
}

impl Fleet {
    fn generate(random: &mut Random) -> Self {
        let mut listed = Vec::new();
        for (kind, label, zone, most) in [
            (Kind::Secret, "secret", "internal.test", 2),
            (Kind::Store, "store", "internal.test", 3),
            (Kind::Sink, "sink", "partner.test", 2),
            (Kind::Trusted, "trusted", "internal.test", 2),
        ] {
            let least = usize::from(kind == Kind::Secret);
            for index in 0..least + random.below(most + 1 - least) {
                listed.push((format!("{label}{index}"), kind, zone));
            }
        }
        Self { listed }
    }

    fn catalog(&self) -> Catalog {
        let entries = |kind: Kind, entry: fn(&str, &str) -> String| -> String {
            let of_kind = self.listed.iter().filter(|(_, found, _)| *found == kind);
            let written: Vec<_> = of_kind.map(|(name, _, zone)| entry(name, zone)).collect();
            written.join(", ")
        };
        let place =
            |name: &str, zone: &str| format!("{name}: {{endpoint: 'https://{name}.{zone}'}}");
        let store = |name: &str, zone: &str| {
            format!("{name}: {{kind: git, endpoint: 'https://{name}.{zone}'}}")
        };
        let text = format!(
            "version: 1\nfleet: generated\nsecret: {{{}}}\nstores: {{{}}}\nsinks: {{{}}}\n\
             trusted: [{}]\ndefault: public\n",
            entries(Kind::Secret, place),
            entries(Kind::Store, store),
            entries(Kind::Sink, place),
            entries(Kind::Trusted, |name, zone| format!(
                "'https://{name}.{zone}'"
            )),
        );
        Catalog::read(text.as_bytes()).unwrap()
    }

    /// A host a policy might name, and the port it names it on.
    fn endpoint(&self, random: &mut Random) -> (String, u16) {
        let (name, _, zone) = &self.listed[random.below(self.listed.len())];
        match random.below(20) {
            0 => ("*.internal.test".into(), 443),
            1 => ("*.partner.test".into(), 443),
            2 => ("*.example".into(), 443),
            3 => (format!("{name}.{zone}"), 8443),
            4 => ("10.1.2.3".into(), 443),
            5..=7 => (format!("open{}.example", random.below(2)), 443),
            _ => (format!("{name}.{zone}"), 443),
        }
    }

    /// The edges an endpoint gives a sandbox, worked out without the adapter. None where
    /// the catalog cannot say what it reaches.
    fn edges(&self, sandbox: &str, (host, port): &(String, u16)) -> Option<BTreeSet<Edge>> {
        let node = sandbox.to_string();
        let mut edges = BTreeSet::new();
        let public = (node.clone(), "public".to_string());
        if host.as_bytes()[0].is_ascii_digit() {
            return None;
        }
        let Some(zone) = host.strip_prefix("*.") else {
            let Some((name, kind, _)) =
                (self.listed.iter()).find(|(name, _, zone)| *host == format!("{name}.{zone}"))
            else {
                return Some(BTreeSet::from([public]));
            };
            if *port != 443 {
                return None;
            }
            match kind {
                Kind::Secret => _ = edges.insert((name.clone(), node)),
                Kind::Sink => _ = edges.insert((node, name.clone())),
                Kind::Store => {
                    edges.insert((name.clone(), node.clone()));
                    edges.insert((node, name.clone()));
                }
                Kind::Trusted => {}
            }
            return Some(edges);
        };
        // A wildcard reaches every listed host of its zone, and names nobody listed.
        for (name, _, _) in self.listed.iter().filter(|(_, _, found)| *found == zone) {
            edges.extend(self.edges(sandbox, &(format!("{name}.{zone}"), *port))?);
        }
        edges.insert(public);
        Some(edges)
    }
}

/// The fleet as the model sees it.
#[derive(Default)]
struct Model {
    approved: BTreeSet<Edge>,
    /// How many changes were recorded, approved or rejected.
    recorded: usize,
    /// The changes rejected since the last approval, by the revision that rejected them.
    standing: BTreeMap<BTreeSet<Edge>, usize>,
}

enum Expected {
    Unaffected,
    Unresolved,
    Approved(usize, BTreeSet<String>),
    Rejected(usize),
}

impl Model {
    fn exposed(&self, fleet: &Fleet, edges: &BTreeSet<Edge>) -> BTreeSet<String> {
        let secrets = fleet
            .listed
            .iter()
            .filter(|(_, kind, _)| *kind == Kind::Secret);
        let mut exposed: BTreeSet<String> = secrets.map(|(name, _, _)| name.clone()).collect();
        loop {
            let reached: Vec<_> = (edges.iter())
                .filter(|(from, to)| exposed.contains(from) && !exposed.contains(to))
                .map(|(_, to)| to.clone())
                .collect();
            if reached.is_empty() {
                return exposed;
            }
            exposed.extend(reached);
        }
    }

    fn is_sink(fleet: &Fleet, node: &str) -> bool {
        let named = |(name, kind, _): &(String, Kind, &str)| name == node && *kind == Kind::Sink;
        node == "public" || fleet.listed.iter().any(named)
    }

    fn holds(&self, sandbox: &str) -> bool {
        let names = |(from, to): &Edge| from == sandbox || to == sandbox;
        self.approved.iter().any(names)
    }

    fn decide(&mut self, fleet: &Fleet, granted: BTreeSet<Edge>) -> Expected {
        if granted.is_subset(&self.approved) {
            return Expected::Unaffected;
        }
        if let Some(revision) = self.standing.get(&granted) {
            return Expected::Rejected(*revision);
        }
        self.recorded += 1;
        let before = self.exposed(fleet, &self.approved);
        let wider: BTreeSet<Edge> = self.approved.union(&granted).cloned().collect();
        let after = self.exposed(fleet, &wider);
        if after.iter().any(|node| Self::is_sink(fleet, node)) {
            self.standing.insert(granted, self.recorded);
            return Expected::Rejected(self.recorded);
        }
        self.approved = wider;
        self.standing.clear();
        Expected::Approved(self.recorded, after.difference(&before).cloned().collect())
    }
}

/// One operation of a gateway, and what the model makes of it.
fn operation(
    random: &mut Random,
    fleet: &Fleet,
    model: &mut Model,
) -> (&'static str, Value, Expected, BTreeSet<Edge>) {
    let name = format!("box{}", random.below(6));
    let sandbox = format!("default/{name}");
    let endpoints: Vec<_> = (0..random.below(4))
        .map(|_| fleet.endpoint(random))
        .collect();
    let written: Vec<Value> = (endpoints.iter())
        .map(|(host, port)| json!({"host": host, "port": f64::from(*port)}))
        .collect();
    let policy = json!({"version": 1.0, "networkPolicies": {"r": {"endpoints": written}}});
    let scope = json!({"workspace": "default"});
    let reached: Option<BTreeSet<Edge>> = (endpoints.iter())
        .map(|endpoint| fleet.edges(&sandbox, endpoint))
        .try_fold(BTreeSet::new(), |mut all, edges| {
            all.extend(edges?);
            Some(all)
        });
    let decided = |model: &mut Model| match reached.clone() {
        Some(edges) => model.decide(fleet, edges),
        None => Expected::Unresolved,
    };
    let asked = reached.clone().unwrap_or_default();
    let (method, operation, expected) = match random.below(10) {
        0..=4 => {
            let create = json!({"name": name, "workspaceScope": scope, "spec": {"policy": policy}});
            ("CreateSandbox", create, decided(model))
        }
        5..=6 => {
            let update = json!({"sandbox": name, "workspaceScope": scope, "policy": policy});
            ("UpdateConfig", update, decided(model))
        }
        7..=8 => {
            let rule = json!({"ruleName": "r", "rule": {"endpoints": written}});
            let update = json!({"sandbox": name, "workspaceScope": scope,
                "mergeOperations": [{"addRule": rule}]});
            // A change to a policy the ledger does not hold says nothing of what the
            // sandbox has. One that adds nothing is not looked at that closely.
            let expected = match (written.is_empty(), model.holds(&sandbox)) {
                (true, _) => Expected::Unaffected,
                (false, false) => Expected::Unresolved,
                (false, true) => decided(model),
            };
            ("UpdateConfig", update, expected)
        }
        _ => {
            let create = json!({"name": name, "workspaceScope": scope,
                "spec": {"policy": policy, "providers": ["github"]}});
            ("CreateSandbox", create, Expected::Unresolved)
        }
    };
    (method, operation, expected, asked)
}

/// A route is a real one: from a secret to a sink, along edges that are approved or asked
/// for, through no other sink and no node twice.
fn check_route(fleet: &Fleet, model: &Model, asked: &BTreeSet<Edge>, route: &[String]) {
    let secret = |node: &String| {
        let named = |(name, kind, _): &(String, Kind, &str)| name == node && *kind == Kind::Secret;
        fleet.listed.iter().any(named)
    };
    assert!(secret(&route[0]), "{route:?}");
    assert!(Model::is_sink(fleet, route.last().unwrap()), "{route:?}");
    let between = &route[1..route.len() - 1];
    assert!(
        between.iter().all(|node| !Model::is_sink(fleet, node)),
        "{route:?}"
    );
    let distinct: BTreeSet<_> = route.iter().collect();
    assert_eq!(distinct.len(), route.len(), "{route:?}");
    for pair in route.windows(2) {
        let edge = (pair[0].clone(), pair[1].clone());
        assert!(
            model.approved.contains(&edge) || asked.contains(&edge),
            "{route:?}"
        );
    }
}

#[test]
fn the_gate_rules_as_a_model_of_the_fleet_does() {
    let kernel = fs::canonicalize("dist/libexec/piecemeal/kernel").unwrap();
    let scratch = std::env::temp_dir().join(format!("piecemeal-{}-fleet", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).unwrap();
    let mut counts = BTreeMap::new();
    for seed in 0..60 {
        let mut random = Random(seed);
        let fleet = Fleet::generate(&mut random);
        let path = scratch.join(format!("{seed}.sqlite"));
        let gate = Gate::new(Kernel::at(kernel.clone()), fleet.catalog(), path.clone());
        let gate = Adapter::new(gate, Mode::Enforcing, &path.with_extension("sandboxes")).unwrap();
        let mut model = Model::default();
        for step in 0..80 {
            let before: BTreeSet<Edge> = model.approved.clone();
            let (method, sent, expected, asked) = operation(&mut random, &fleet, &mut model);
            let ruling = gate.decide(method, &sent).unwrap();
            let context = format!("seed {seed} step {step}: {method} {sent}\n{ruling:?}");
            let kind = match (&expected, &ruling) {
                (Expected::Unaffected, Ruling::Unaffected) => "unaffected",
                (Expected::Unresolved, Ruling::Unresolved(_)) => "unresolved",
                (
                    Expected::Approved(revision, exposed),
                    Ruling::Approved {
                        revision: found,
                        newly_exposed,
                    },
                ) => {
                    assert_eq!(found, revision, "{context}");
                    let found: BTreeSet<String> = newly_exposed.iter().cloned().collect();
                    assert_eq!(&found, exposed, "{context}");
                    "approved"
                }
                (
                    Expected::Rejected(revision),
                    Ruling::Rejected {
                        revision: found,
                        route,
                    },
                ) => {
                    assert_eq!(found, revision, "{context}");
                    check_route(&fleet, &model, &asked, route);
                    assert_eq!(model.approved, before, "{context}");
                    "rejected"
                }
                _ => panic!("the model expected otherwise\n{context}"),
            };
            *counts.entry(kind).or_insert(0) += 1;
        }

        // What was recorded replays, one change after another, to the model's fleet.
        let recorded = Ledger { path, head: None };
        if model.recorded == 0 {
            continue;
        }
        let (history, outcome) = ledger::verified(&Kernel::at(kernel.clone()), &recorded).unwrap();
        assert_eq!(history.entries.len(), model.recorded, "seed {seed}");
        let granted: BTreeSet<Edge> = (outcome.grants.iter())
            .map(|[from, to]| (from.clone(), to.clone()))
            .collect();
        assert_eq!(granted, model.approved, "seed {seed}");
        let exposed: BTreeSet<String> = outcome.exposed.into_iter().collect();
        assert_eq!(
            exposed,
            model.exposed(&fleet, &model.approved),
            "seed {seed}"
        );
        assert!(
            !exposed.iter().any(|node| Model::is_sink(&fleet, node)),
            "seed {seed}"
        );
    }
    eprintln!("{counts:?}");
    for kind in ["unaffected", "unresolved", "approved", "rejected"] {
        assert!(
            counts.get(kind).is_some_and(|count| *count > 100),
            "{kind}: {counts:?}"
        );
    }
    let _ = fs::remove_dir_all(&scratch);
}
