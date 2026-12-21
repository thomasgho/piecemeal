//! A played gateway whose administrators import, replace and delete provider profiles and
//! providers in several workspaces, some of them there before the interceptor. Whatever is
//! let through, refused or not reported, no sandbox reaches a host by a provider that the
//! ledger does not hold for it.

use piecemeal::admission::{Gate, Ruling};
use piecemeal::catalog::Catalog;
use piecemeal::openshell::{self, Adapter, Mode, Record, request};
use piecemeal::{Decision, Kernel};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::time::Duration;

const CATALOG: &str = include_str!("../examples/release/piecemeal.yaml");
const SCOPES: [&str; 3] = ["", "a", "b"];
const HOSTS: [&str; 6] = [
    "customers.internal.test",
    "docs.internal.test",
    "collector.public.test",
    "inference.internal.test",
    "one.test",
    "two.test",
];

type Place = (String, u16);

struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }

    /// Where a profile leads. A listed host is on the port the catalog has it on.
    fn places(&mut self) -> BTreeSet<Place> {
        let count = self.below(3);
        let mut place = || {
            let host = self.pick(&HOSTS);
            let other = ["one.test", "two.test"].contains(&host) && self.below(2) == 0;
            (host.to_string(), if other { 8443 } else { 443 })
        };
        (0..count).map(|_| place()).collect()
    }
}

/// The gateway's own state, by the rules its source has for each operation.
#[derive(Default)]
struct Gateway {
    /// By scope, which is empty for the platform, and id.
    profiles: BTreeMap<(String, String), BTreeSet<Place>>,
    /// By workspace and name: the scope and the id its type means.
    providers: BTreeMap<(String, String), (String, String)>,
    /// By workspace and name: the providers it has.
    sandboxes: BTreeMap<(String, String), BTreeSet<String>>,
    ids: BTreeMap<(String, String), String>,
    made: usize,
}

fn key(scope: &str, name: &str) -> (String, String) {
    (scope.to_string(), name.to_string())
}

impl Gateway {
    /// The profile a provider uses: its scope's, or the platform's.
    fn profile(&self, scope: &str, id: &str) -> Option<&BTreeSet<Place>> {
        let own = self.profiles.get(&key(scope, id));
        own.or_else(|| self.profiles.get(&key("", id)))
    }

    fn reach(&self, workspace: &str, sandbox: &str) -> BTreeSet<Place> {
        let held = &self.sandboxes[&key(workspace, sandbox)];
        let kinds = held
            .iter()
            .map(|name| &self.providers[&key(workspace, name)]);
        let profiles = kinds.filter_map(|(scope, id)| self.profile(scope, id));
        profiles.flatten().cloned().collect()
    }

    /// Does an operation the interceptor let through. Its response, unless it fails.
    fn commit(&mut self, method: &str, operation: &Value) -> Option<Value> {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let workspace = text(&operation["workspaceScope"]["workspace"]);
        match method {
            "ImportProviderProfiles" => {
                let items = operation["profiles"].as_array()?;
                let ids: Vec<_> = (items.iter())
                    .map(|item| text(&item["profile"]["id"]))
                    .collect();
                let there: Vec<_> = (ids.iter())
                    .filter(|id| self.profiles.contains_key(&key(&workspace, id)))
                    .map(|id| json!({"profileId": id, "severity": "error"}))
                    .collect();
                if !there.is_empty() {
                    return Some(json!({"diagnostics": there}));
                }
                let covered = |id: &&String| {
                    !workspace.is_empty() && self.profiles.contains_key(&key("", id))
                };
                let noted: Vec<_> = (ids.iter().filter(covered))
                    .map(|id| json!({"profileId": id, "severity": "warning"}))
                    .collect();
                let imported: Vec<_> = items.iter().map(|item| item["profile"].clone()).collect();
                for (id, profile) in ids.iter().zip(&imported) {
                    self.profiles.insert(key(&workspace, id), places(profile));
                }
                Some(json!({"imported": true, "profiles": imported, "diagnostics": noted}))
            }
            "UpdateProviderProfiles" => {
                let profile = &operation["profile"]["profile"];
                let there = self
                    .profiles
                    .get_mut(&key(&workspace, &text(&profile["id"])))?;
                *there = places(profile);
                Some(json!({"updated": true}))
            }
            "CreateProvider" => {
                let provider = &operation["provider"];
                let name = text(&provider["metadata"]["name"]);
                let kind = key(
                    &text(&provider["profileWorkspace"]),
                    &text(&provider["type"]),
                );
                self.profile(&kind.0, &kind.1)?;
                if self.providers.contains_key(&key(&workspace, &name)) {
                    return None;
                }
                self.providers.insert(key(&workspace, &name), kind);
                let metadata = json!({"workspace": workspace, "name": name});
                Some(json!({"provider": {"metadata": metadata}}))
            }
            "CreateSandbox" => {
                let name = text(&operation["name"]);
                let held: BTreeSet<String> = (operation["spec"]["providers"].as_array()?.iter())
                    .map(text)
                    .collect();
                let there = |name: &String| self.providers.contains_key(&key(&workspace, name));
                if self.sandboxes.contains_key(&key(&workspace, &name)) || !held.iter().all(there) {
                    return None;
                }
                self.sandboxes.insert(key(&workspace, &name), held);
                self.made += 1;
                let id = format!("id-{}", self.made);
                self.ids.insert(key(&workspace, &name), id.clone());
                let metadata = json!({"workspace": workspace, "name": name, "id": id});
                Some(json!({"sandbox": {"metadata": metadata}}))
            }
            "AttachSandboxProvider" => {
                let provider = text(&operation["provider"]);
                self.providers.get(&key(&workspace, &provider))?;
                let sandbox = key(&workspace, &text(&operation["sandbox"]));
                self.sandboxes.get_mut(&sandbox)?.insert(provider);
                Some(json!({"attached": true}))
            }
            _ => None,
        }
    }

    /// Deletions the interceptor is not asked about. One of what is in use is refused.
    fn delete(&mut self, random: &mut Random, workspace: &str) {
        let name = random.pick(&["x", "y"]);
        let used = |(at, _): (&(String, String), &BTreeSet<String>)| at.0 == workspace;
        let held = self.sandboxes.iter().filter(|entry| used(*entry));
        let held: BTreeSet<&String> = held.flat_map(|(_, held)| held).collect();
        if !held.iter().any(|held| *held == name) {
            self.providers.remove(&key(workspace, name));
        }
        let kind = key(random.pick(&SCOPES), random.pick(&["git", "api"]));
        if !self.providers.values().any(|named| *named == kind) {
            self.profiles.remove(&kind);
        }
    }
}

fn places(profile: &Value) -> BTreeSet<Place> {
    let endpoints = profile["endpoints"].as_array().into_iter().flatten();
    let place = |endpoint: &Value| {
        let port = endpoint["port"].as_f64().unwrap() as u16;
        (endpoint["host"].as_str().unwrap().to_string(), port)
    };
    endpoints.map(place).collect()
}

fn profile(random: &mut Random) -> Value {
    let endpoint = |(host, port): Place| json!({"host": host, "port": f64::from(port)});
    let endpoints: Vec<Value> = random.places().into_iter().map(endpoint).collect();
    json!({"id": random.pick(&["git", "api"]), "endpoints": endpoints})
}

/// The edges the catalog of the example has for a place, stated apart from the code.
fn expected(node: &str, (host, _): &Place) -> Vec<[String; 2]> {
    let edge = |from: &str, to: &str| [from.to_string(), to.to_string()];
    match host.as_str() {
        "customers.internal.test" => vec![edge("customer-data", node)],
        "docs.internal.test" => vec![edge("docs", node), edge(node, "docs")],
        "collector.public.test" => vec![edge(node, "release-collector")],
        "inference.internal.test" => vec![],
        _ => vec![edge(node, "public")],
    }
}

fn operation(random: &mut Random, workspace: &str) -> (&'static str, Value) {
    let name = random.pick(&["x", "y"]);
    let sandbox = random.pick(&["s", "t"]);
    let scope = match random.below(3) {
        0 => json!({}),
        _ => json!({"workspace": workspace}),
    };
    let (method, mut operation) = match random.below(10) {
        0..3 => {
            let count = 1 + random.below(2);
            let mut items: Vec<Value> = (0..count)
                .map(|_| json!({"profile": profile(random)}))
                .collect();
            items.dedup_by(|a, b| a["profile"]["id"] == b["profile"]["id"]);
            let operation = json!({"profiles": items, "workspaceScope": scope});
            ("ImportProviderProfiles", operation)
        }
        3 => {
            let item = json!({"profile": profile(random)});
            (
                "UpdateProviderProfiles",
                json!({"profile": item, "workspaceScope": scope}),
            )
        }
        4..6 => {
            let provider = json!({"metadata": {"name": name}, "type": random.pick(&["git", "api"]),
                "profileWorkspace": random.pick(&["", workspace])});
            ("CreateProvider", json!({"provider": provider}))
        }
        6..8 => {
            let spec = json!({"policy": {"version": 1.0}, "providers": [name]});
            ("CreateSandbox", json!({"name": sandbox, "spec": spec}))
        }
        _ => (
            "AttachSandboxProvider",
            json!({"sandbox": sandbox, "provider": name}),
        ),
    };
    if operation["workspaceScope"].is_null() {
        operation["workspaceScope"] = json!({"workspace": workspace});
    }
    if operation["workspaceScope"] == json!({}) {
        operation.as_object_mut().unwrap().remove("workspaceScope");
    }
    (method, operation)
}

/// What the ledger holds for the sandbox a name stands for: its node, the places of every
/// grant that was let through and the edges in force.
fn held(gate: &Adapter, sandbox: &str) -> (String, BTreeSet<Place>, BTreeSet<[String; 2]>) {
    let read = |history: &piecemeal::ledger::History| {
        let node = openshell::node(history, sandbox).unwrap();
        let entries = history.entries.iter();
        let approved = entries.filter(|entry| matches!(entry.decision, Decision::Approve(_)));
        let records = approved.filter_map(|entry| entry.basis.as_ref().and_then(Record::read));
        let own = records.filter(|record| record.node == node);
        let mut places = BTreeSet::new();
        for reached in own.flat_map(|record| record.endpoints().to_vec()) {
            places.extend(
                reached
                    .ports
                    .iter()
                    .map(|port| (reached.host.clone(), *port)),
            );
        }
        let grants = history.grants(&node);
        (node, places, grants)
    };
    gate.gate().history(read).unwrap().unwrap()
}

/// Plays one gateway. How many sandboxes got a provider and how many were deleted.
fn play(seed: u64, steps: usize) -> [usize; 2] {
    let mut random = Random(seed);
    let name = format!("piecemeal-{}-providers-{seed}", std::process::id());
    let scratch = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).unwrap();
    let open = || {
        let kernel = Kernel::at(fs::canonicalize("dist/libexec/piecemeal/kernel").unwrap());
        let catalog = Catalog::read(CATALOG.as_bytes()).unwrap();
        let ledger = scratch.join("fleet.sqlite");
        let started = ledger.exists();
        let gate = Gate::new(kernel, catalog, ledger);
        let adapter = match started {
            true => Adapter::open(gate),
            false => Adapter::start(gate, Mode::Enforcing),
        };
        adapter.unwrap().settling_in(Duration::ZERO)
    };
    let mut gate = open();
    let mut gateway = Gateway::default();
    // Some of what there is was there before the interceptor.
    for _ in 0..random.below(4) {
        let (scope, profile) = (random.pick(&SCOPES), profile(&mut random));
        let id = profile["id"].as_str().unwrap();
        gateway.profiles.insert(key(scope, id), places(&profile));
        if let Some(workspace) = [scope].into_iter().find(|scope| !scope.is_empty()) {
            (gateway.providers).insert(key(workspace, "x"), key(scope, id));
        }
    }
    let mut waiting: Vec<(&str, Value)> = Vec::new();
    let mut sent: Vec<(&str, Value)> = Vec::new();
    let mut given = 0;
    let mut deleted = 0;
    for step in 0..steps {
        let workspace = random.pick(&["a", "b"]);
        match random.below(10) {
            0 => {
                gateway.delete(&mut random, workspace);
                // What was let through for a sandbox is carried out before it is deleted.
                let sandbox = random.pick(&["s", "t"]);
                let due = |(_, operation): &(&str, Value)| operation["sandbox"] == sandbox;
                let there = key(workspace, sandbox);
                if random.below(3) == 0 && !waiting.iter().any(due) {
                    if let Some(id) = gateway.ids.remove(&there) {
                        gateway.sandboxes.remove(&there);
                        let done = "DELETION_OUTCOME_COMPLETED";
                        let response = json!({"sandboxId": id, "outcome": done});
                        if random.below(3) > 0 {
                            gate.observe("DeleteSandbox", &response).unwrap();
                        }
                        sent.push(("DeleteSandbox", response));
                        deleted += 1;
                    }
                }
            }
            1 => gate = open(),
            // The gateway goes on with what was let through before, in any order.
            2..6 if !waiting.is_empty() => {
                let (method, operation) = waiting.swap_remove(random.below(waiting.len()));
                let Some(response) = gateway.commit(method, &operation) else {
                    continue;
                };
                given += usize::from(["CreateSandbox", "AttachSandboxProvider"].contains(&method));
                match random.below(6) {
                    0 => {}
                    1 => sent.push((method, response)),
                    _ => {
                        gate.observe(method, &response).unwrap();
                        sent.push((method, response));
                    }
                }
            }
            // A report comes late, or again.
            6 if !sent.is_empty() => {
                let (method, response) = &sent[random.below(sent.len())];
                gate.observe(method, response).unwrap();
            }
            _ => {
                let (method, mut operation) = operation(&mut random, workspace);
                let labels = request::labels(&operation).unwrap_or_default();
                for (index, annotations) in labels.into_iter().enumerate() {
                    operation["profiles"][index]["profile"]["annotations"] = annotations;
                }
                let ruling = gate.decide(method, &operation, None).unwrap();
                if matches!(ruling, Ruling::Approved { .. } | Ruling::Unaffected) {
                    waiting.push((method, operation));
                }
            }
        }
        for (workspace, sandbox) in gateway.sandboxes.keys() {
            let reached = gateway.reach(workspace, sandbox);
            let (node, places, grants) = held(&gate, &format!("{workspace}/{sandbox}"));
            let context = format!("seed {seed}, step {step}: {node} reaches {reached:?}");
            assert!(reached.is_subset(&places), "{context}, not {places:?}");
            let edges = reached.iter().flat_map(|place| expected(&node, place));
            for edge in edges {
                assert!(grants.contains(&edge), "{context}, not by {edge:?}");
            }
        }
    }
    drop(gate);
    let _ = fs::remove_dir_all(&scratch);
    [given, deleted]
}

#[test]
fn no_sandbox_reaches_by_a_provider_what_the_ledger_does_not_hold() {
    let sum = |[a, b]: [usize; 2], [c, d]: [usize; 2]| [a + c, b + d];
    let [given, deleted] = std::thread::scope(|scope| {
        let play = |thread: u64| {
            scope.spawn(move || {
                let seeds = (0..20).map(|round| 1 + thread * 1000 + round * 7919);
                seeds.map(|seed| play(seed, 300)).fold([0, 0], sum)
            })
        };
        let playing: Vec<_> = (0..8).map(play).collect();
        let played = playing.into_iter().map(|one| one.join().unwrap());
        played.fold([0, 0], sum)
    });
    // A play in which nothing is ever let through would prove nothing.
    assert!(
        given > 200 && deleted > 50,
        "only {given} got a provider and {deleted} were deleted"
    );
}
