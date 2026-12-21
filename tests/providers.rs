//! A played gateway whose administrators import, replace and delete provider profiles and
//! providers in several workspaces, some of them there before the interceptor. Whatever is
//! let through, refused or not reported, no sandbox reaches a host by a provider that the
//! ledger does not hold for it.

use piecemeal::admission::{Gate, Ruling};
use piecemeal::catalog::Catalog;
use piecemeal::openshell::{Adapter, Mode, Record, request};
use piecemeal::{Decision, Kernel};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

const CATALOG: &str = include_str!("../examples/release/piecemeal.yaml");
const SCOPES: [&str; 3] = ["", "a", "b"];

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

    fn hosts(&mut self) -> BTreeSet<String> {
        let count = self.below(3);
        (0..count)
            .map(|_| format!("h{}.test", self.below(6)))
            .collect()
    }
}

/// The gateway's own state, by the rules its source has for each operation.
#[derive(Default)]
struct Gateway {
    /// By scope, which is empty for the platform, and id.
    profiles: BTreeMap<(String, String), BTreeSet<String>>,
    /// By workspace and name: the scope and the id its type means.
    providers: BTreeMap<(String, String), (String, String)>,
    /// By workspace and name: the providers it has.
    sandboxes: BTreeMap<(String, String), BTreeSet<String>>,
    ids: usize,
}

fn key(scope: &str, name: &str) -> (String, String) {
    (scope.to_string(), name.to_string())
}

impl Gateway {
    /// The profile a provider uses: its scope's, or the platform's.
    fn profile(&self, scope: &str, id: &str) -> Option<&BTreeSet<String>> {
        let own = self.profiles.get(&key(scope, id));
        own.or_else(|| self.profiles.get(&key("", id)))
    }

    fn reach(&self, workspace: &str, sandbox: &str) -> BTreeSet<String> {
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
                    self.profiles.insert(key(&workspace, id), hosts(profile));
                }
                Some(json!({"imported": true, "profiles": imported, "diagnostics": noted}))
            }
            "UpdateProviderProfiles" => {
                let profile = &operation["profile"]["profile"];
                let there = self
                    .profiles
                    .get_mut(&key(&workspace, &text(&profile["id"])))?;
                *there = hosts(profile);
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
                self.ids += 1;
                let id = format!("id-{}", self.ids);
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

fn hosts(profile: &Value) -> BTreeSet<String> {
    let endpoints = profile["endpoints"].as_array().into_iter().flatten();
    endpoints
        .map(|endpoint| endpoint["host"].as_str().unwrap().to_string())
        .collect()
}

fn profile(random: &mut Random) -> Value {
    let endpoint = |host: String| json!({"host": host, "port": 443.0});
    let endpoints: Vec<Value> = random.hosts().into_iter().map(endpoint).collect();
    json!({"id": random.pick(&["git", "api"]), "endpoints": endpoints})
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

/// What the ledger holds for a node: the hosts of every grant that was let through.
fn recorded(gate: &Adapter, sandbox: &str) -> BTreeSet<String> {
    let read = |history: &piecemeal::ledger::History| {
        let entries = history.entries.iter();
        let approved = entries.filter(|entry| matches!(entry.decision, Decision::Approve(_)));
        let records = approved.filter_map(|entry| entry.basis.as_ref().and_then(Record::read));
        let own = records.filter(|record| record.node == sandbox);
        let endpoints: Vec<_> = own.flat_map(|record| record.endpoints().to_vec()).collect();
        endpoints.into_iter().map(|reached| reached.host).collect()
    };
    gate.gate().history(read).unwrap().unwrap_or_default()
}

/// Plays one gateway. How many sandboxes got a provider.
fn play(seed: u64, steps: usize) -> usize {
    let mut random = Random(seed);
    let name = format!("piecemeal-{}-providers-{seed}", std::process::id());
    let scratch = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).unwrap();
    let open = || {
        let kernel = Kernel::at(fs::canonicalize("dist/libexec/piecemeal/kernel").unwrap());
        let catalog = Catalog::read(CATALOG.as_bytes()).unwrap();
        let gate = Gate::new(kernel, catalog, scratch.join("fleet.sqlite"));
        Adapter::open(gate, Mode::Enforcing).unwrap().0
    };
    let mut gate = open();
    let mut gateway = Gateway::default();
    // Some of what there is was there before the interceptor.
    for _ in 0..random.below(4) {
        let (scope, profile) = (random.pick(&SCOPES), profile(&mut random));
        let id = profile["id"].as_str().unwrap();
        gateway.profiles.insert(key(scope, id), hosts(&profile));
        if let Some(workspace) = [scope].into_iter().find(|scope| !scope.is_empty()) {
            (gateway.providers).insert(key(workspace, "x"), key(scope, id));
        }
    }
    let mut waiting: Vec<(&str, Value)> = Vec::new();
    let mut sent: Vec<(&str, Value)> = Vec::new();
    let mut given = 0;
    for step in 0..steps {
        let workspace = random.pick(&["a", "b"]);
        match random.below(10) {
            0 => gateway.delete(&mut random, workspace),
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
            let held = recorded(&gate, &format!("{workspace}/{sandbox}"));
            assert!(
                reached.is_subset(&held),
                "seed {seed}, step {step}: {workspace}/{sandbox} reaches {reached:?}, and the \
                 ledger holds {held:?}"
            );
        }
    }
    drop(gate);
    let _ = fs::remove_dir_all(&scratch);
    given
}

#[test]
fn no_sandbox_reaches_by_a_provider_what_the_ledger_does_not_hold() {
    let given: usize = std::thread::scope(|scope| {
        let play = |thread: u64| {
            scope.spawn(move || {
                let seeds = (0..20).map(|round| 1 + thread * 1000 + round * 7919);
                seeds.map(|seed| play(seed, 300)).sum::<usize>()
            })
        };
        let playing: Vec<_> = (0..8).map(play).collect();
        playing.into_iter().map(|one| one.join().unwrap()).sum()
    });
    // A play in which nothing is ever let through would prove nothing.
    assert!(given > 200, "only {given} sandboxes got a provider");
}
