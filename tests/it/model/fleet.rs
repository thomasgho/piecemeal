//! Generated fleets, decided by the adapter and by a model that knows nothing of the kernel.
//!
//! The model keeps the edges that were approved and takes a node to be exposed when it can
//! be reached from a secret along them. It rejects a change that would let a sink be
//! reached. Every ruling of the adapter must be the model's, and the ledger that results must
//! replay to the model's state.
//!
//! A gateway is played beside it. It creates the sandboxes it was allowed to, whenever it
//! likes, deletes them, and reports both late, twice or not at all. Whatever a sandbox it
//! holds was given must still be in force, however the reports arrived. The interceptor
//! starts again now and then, with nothing but its ledger.
//!
//! At the end the history is decided again under a catalog that differs in one thing. The
//! model decides the same operations under that catalog from nothing, and must agree on
//! whether the catalog is taken and on the fleet that results.

use crate::support::random::Random;
use crate::support::{Scratch, kernel, verified};
use piecemeal::catalog::Catalog;
use piecemeal::decider::Ruling;
use piecemeal::ledger::{self};
use piecemeal::openshell::Caller;
use piecemeal::openshell::{self, Adapter, Mode, NameUse};
use piecemeal::{Change, Decision};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

type Edge = (String, String);
/// A node and the endpoints of a policy it was given, as written.
type Policy = (String, Vec<(String, u16)>);

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Secret,
    Store,
    Sink,
    Trusted,
}

/// What a fleet's catalog lists: a name, what it is and the zone its host is in.
#[derive(Clone)]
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

    /// The fleet under a catalog that differs in one thing: a host nobody listed is
    /// trusted, or holds a secret, or a store is trusted to keep nothing, or a secret moved.
    fn changed(&self, choice: u64) -> Self {
        let mut other = self.clone();
        if choice % 4 == 3 {
            let mut listed = other.listed.iter_mut();
            let secret = listed.find(|(_, kind, _)| *kind == Kind::Secret);
            secret.expect("a fleet has a secret").2 = "moved.test";
            return other;
        }
        let store = (other.listed.iter_mut()).find(|(_, kind, _)| *kind == Kind::Store);
        match (choice % 4, store) {
            (1, _) => other.listed.push(("open1".into(), Kind::Secret, "example")),
            (2, Some(store)) => store.1 = Kind::Trusted,
            _ => other
                .listed
                .push(("open0".into(), Kind::Trusted, "example")),
        }
        other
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

/// What the model knows of a sandbox's name.
#[derive(Default)]
struct Name {
    /// How many sandboxes under it were deleted when it stood for no other.
    ended: usize,
    /// How many creations were let through since the name was last given out.
    creations: usize,
    /// The ids the gateway reported under it since then.
    reported: BTreeSet<String>,
}

/// The fleet as the model sees it.
#[derive(Default)]
struct Model {
    approved: BTreeSet<Edge>,
    /// What could have learned a secret. An edge that is ended takes nothing back.
    exposed: BTreeSet<String>,
    /// Every edge that was ever approved.
    ever: BTreeSet<Edge>,
    /// How many changes were recorded, approved or rejected.
    recorded: usize,
    /// The changes rejected since the last approval, by the revision that rejected them.
    standing: BTreeMap<BTreeSet<Edge>, usize>,
    names: BTreeMap<String, Name>,
    /// The sandboxes that were taken to be deleted.
    gone: BTreeSet<String>,
    /// What was approved, in order.
    took_effect: Vec<Effect>,
    /// The policies that took effect, by the node they were given to.
    noted: BTreeSet<(String, (String, u16))>,
}

/// An entry that took effect: what a node was given, as the endpoints of its policy, the
/// end of a node's grants, or what the gateway reported.
enum Effect {
    /// The revision, the node and its endpoints.
    Granted(usize, String, Vec<(String, u16)>),
    Ended(String),
    /// A report that ended nothing.
    Noted,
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
        let mut exposed = self.exposed.clone();
        exposed.extend(secrets.map(|(name, _, _)| name.clone()));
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

    /// The node a name stands for: a new one after each sandbox whose grants were ended.
    fn node(&self, name: &str) -> String {
        match self.names.get(name).map_or(0, |name| name.ended) {
            0 => format!("default/{name}"),
            ended => format!("default/{name}:{}", ended + 1),
        }
    }

    /// Whether a change is to the sandbox the gateway reported creating under the name:
    /// asked for by anyone but another sandbox.
    fn speaks_for(&self, name: &str, asking: Option<&str>) -> bool {
        let reported = self.names.get(name).map(|name| &name.reported);
        reported.is_some_and(|reported| match asking {
            Some(id) => reported.contains(id),
            None => !reported.is_empty(),
        })
    }

    /// Decides what the endpoints of a policy give a node. A policy that is let through is
    /// recorded when it names an endpoint the node was not given before, also where that
    /// gives nothing new, and `always` where it is a creation that counts.
    fn decide(
        &mut self,
        fleet: &Fleet,
        granted: BTreeSet<Edge>,
        policy: &Policy,
        always: bool,
    ) -> Expected {
        let (node, endpoints) = policy;
        let named = || {
            endpoints
                .iter()
                .map(|endpoint| (node.clone(), endpoint.clone()))
        };
        let noted = named().all(|given| self.noted.contains(&given));
        if granted.is_subset(&self.approved) && noted && !always {
            return Expected::Unaffected;
        }
        if granted.is_subset(&self.approved) {
            self.noted.extend(named());
            return Expected::Approved(self.note(), BTreeSet::new());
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
        self.ever.extend(granted);
        self.approved = wider;
        self.standing.clear();
        self.noted.extend(named());
        let newly = after.difference(&before).cloned().collect();
        self.exposed = after;
        Expected::Approved(self.recorded, newly)
    }

    /// Records something that grants nothing: a report, or a creation that counts.
    fn note(&mut self) -> usize {
        self.recorded += 1;
        self.standing.clear();
        self.recorded
    }

    /// Takes in a report. The revision that ended a sandbox's grants, if one did: only a
    /// name with one creation let through can stand for no sandbox but the one reported.
    /// A report that tells something is recorded, whether or not it ends anything.
    fn observe(&mut self, report: &Report) -> Option<usize> {
        let id = match report {
            Report::Created(name, id) => {
                // A report counts under a name a creation was let through for, and not
                // for a sandbox that is known to be gone or was reported already.
                let awaited = self.names.get(name).filter(|name| name.creations > 0);
                let news = awaited.filter(|name| !name.reported.contains(id));
                if news.is_some() && !self.gone.contains(id) {
                    let reported = &mut self.names.get_mut(name).unwrap().reported;
                    reported.insert(id.clone());
                    self.note();
                    self.took_effect.push(Effect::Noted);
                }
                return None;
            }
            Report::Deleted(_, false) => return None,
            Report::Deleted(id, true) => id,
        };
        let reported = |name: &&Name| name.reported.contains(id);
        let name = (self.names.iter())
            .find(|(_, name)| reported(name))?
            .0
            .clone();
        self.gone.insert(id.clone());
        if self.names[&name].creations != 1 {
            // The name may stand for another sandbox, so it keeps its node.
            self.names.get_mut(&name).unwrap().reported.remove(id);
            self.note();
            self.took_effect.push(Effect::Noted);
            return None;
        }
        let (revision, had_grants) = self.end(&name);
        had_grants.then_some(revision)
    }

    /// Ends the node a name stands for. The revision this has, and whether it had grants.
    fn end(&mut self, name: &str) -> (usize, bool) {
        let node = self.node(name);
        let held = |(from, to): &Edge| *from == node || *to == node;
        let had_grants = self.approved.iter().any(held);
        self.approved.retain(|edge| !held(edge));
        let revision = self.note();
        self.took_effect.push(Effect::Ended(node));
        let name = self.names.get_mut(name).unwrap();
        self.gone.extend(std::mem::take(&mut name.reported));
        *name = Name {
            ended: name.ended + 1,
            ..Name::default()
        };
        (revision, had_grants)
    }

    /// The names that no deletion of one sandbox can end, with their allowed creations.
    fn uncertain(&self) -> BTreeMap<String, NameUse> {
        let uncertain = self.names.iter().filter(|(_, name)| {
            name.creations > 1 || (name.creations == 1 && name.reported.is_empty())
        });
        uncertain
            .map(|(name, state)| {
                let name_use = NameUse {
                    node: self.node(name),
                    allowed_creations: state.creations,
                };
                (format!("default/{name}"), name_use)
            })
            .collect()
    }
}

/// What a gateway tells an interceptor once it has committed an operation.
#[derive(Clone)]
enum Report {
    Created(String, String),
    /// The id, and whether the sandbox is gone or only on its way out.
    Deleted(String, bool),
}

impl Report {
    fn sent(&self) -> (&'static str, Value) {
        match self {
            Self::Created(name, id) => {
                let metadata = json!({"id": id, "name": name, "workspace": "default"});
                ("CreateSandbox", json!({"sandbox": {"metadata": metadata}}))
            }
            Self::Deleted(id, gone) => {
                let outcome = match gone {
                    true => "DELETION_OUTCOME_COMPLETED",
                    false => "DELETION_OUTCOME_ACCEPTED",
                };
                (
                    "DeleteSandbox",
                    json!({"sandboxId": id, "outcome": outcome}),
                )
            }
        }
    }
}

/// A sandbox the gateway holds: the node its grants went to and what it may reach. One
/// that was there before the interceptor has neither, and is not played as sending a
/// policy of its own: that is outside what is claimed.
struct Sandbox {
    id: String,
    granted: Option<(String, BTreeSet<Edge>)>,
}

/// The gateway, which knows nothing of the ledger.
#[derive(Default)]
struct Gateway {
    live: BTreeMap<String, Sandbox>,
    /// Creations it was allowed and has not gone on with: a name, a node and its edges.
    pending: Vec<(String, String, BTreeSet<Edge>)>,
    /// Reports it has not delivered.
    late: Vec<Report>,
    created: usize,
}

impl Gateway {
    /// Goes on with a creation it was allowed, unless it has a sandbox under the name.
    fn create(&mut self, random: &mut Random) -> Option<Report> {
        if self.pending.is_empty() {
            return None;
        }
        let (name, node, edges) = self.pending.remove(random.below(self.pending.len()));
        if self.live.contains_key(&name) {
            return None;
        }
        self.created += 1;
        let id = format!("id-{}", self.created);
        let granted = Some((node, edges));
        self.live.insert(
            name.clone(),
            Sandbox {
                id: id.clone(),
                granted,
            },
        );
        Some(Report::Created(name, id))
    }

    fn delete(&mut self, random: &mut Random) -> Option<Report> {
        let name = self
            .live
            .keys()
            .nth(random.below(self.live.len().max(1)))?
            .clone();
        let id = self.live[&name].id.clone();
        let gone = random.below(4) > 0;
        if gone {
            self.live.remove(&name);
        }
        Some(Report::Deleted(id, gone))
    }

    /// A report is delivered at once, held back or lost.
    fn send(&mut self, random: &mut Random, report: Report) -> Option<Report> {
        match random.below(8) {
            0 => None,
            1..=2 => {
                self.late.push(report);
                None
            }
            _ => Some(report),
        }
    }

    /// A report that was held back arrives, and now and then arrives again later.
    fn arrive(&mut self, random: &mut Random) -> Option<Report> {
        if self.late.is_empty() {
            return None;
        }
        let chosen = random.below(self.late.len());
        match random.below(4) {
            0 => Some(self.late[chosen].clone()),
            _ => Some(self.late.remove(chosen)),
        }
    }

    /// A policy the gateway was allowed to give a sandbox takes effect, if it has one
    /// under the name. A whole policy replaces what the sandbox may reach.
    fn update(
        &mut self,
        name: &str,
        node: &str,
        whole: bool,
        edges: &BTreeSet<Edge>,
        context: &str,
    ) {
        let Some(sandbox) = self.live.get_mut(name) else {
            return;
        };
        let Some((granted_to, granted)) = &mut sandbox.granted else {
            assert!(
                edges.is_empty(),
                "a sandbox nobody decided was widened\n{context}"
            );
            return;
        };
        assert!(
            edges.is_empty() || granted_to == node,
            "one sandbox, two nodes\n{context}"
        );
        if whole {
            granted.clear();
        }
        granted.extend(edges.iter().cloned());
    }

    /// Everything a sandbox holds, or may yet be created with, is still in force.
    fn check(&self, model: &Model, context: &str) {
        let held = self
            .live
            .values()
            .filter_map(|sandbox| sandbox.granted.as_ref());
        let pending = self.pending.iter().map(|(_, node, edges)| (node, edges));
        for (node, edges) in held.map(|(node, edges)| (node, edges)).chain(pending) {
            let lost: Vec<_> = edges.difference(&model.approved).collect();
            assert!(lost.is_empty(), "{node} lost {lost:?}\n{context}");
        }
    }
}

/// What an operation asks for: the sandbox's name, whether it creates it, whether it
/// states its whole policy, and the edges that policy gives the node the name stands for.
struct Asked {
    name: String,
    node: String,
    /// The id of the sandbox that asks, where the sandbox itself does.
    asking: Option<String>,
    endpoints: Vec<(String, u16)>,
    creates: bool,
    whole: bool,
    edges: BTreeSet<Edge>,
}

/// One operation of a gateway, and what the model makes of it.
fn operation(
    random: &mut Random,
    fleet: &Fleet,
    model: &mut Model,
    gateway: &Gateway,
) -> (&'static str, Value, Expected, Asked) {
    let name = format!("box{}", random.below(6));
    let sandbox = model.node(&name);
    let endpoints: Vec<_> = (0..random.below(4))
        .map(|_| fleet.endpoint(random))
        .collect();
    // The same places are written in any order, twice, or in capitals.
    let mut written: Vec<Value> = (endpoints.iter())
        .map(|(host, port)| match random.below(4) {
            0 => json!({"host": host.to_uppercase(), "port": f64::from(*port)}),
            _ => json!({"host": host, "port": f64::from(*port)}),
        })
        .collect();
    if random.below(2) == 0 {
        written.reverse();
        written.extend(written.first().cloned());
    }
    let policy = json!({"version": 1.0, "networkPolicies": {"r": {"endpoints": written}}});
    let scope = json!({"workspace": "default"});
    let reached: Option<BTreeSet<Edge>> = (endpoints.iter())
        .map(|endpoint| fleet.edges(&sandbox, endpoint))
        .try_fold(BTreeSet::new(), |mut all, edges| {
            all.extend(edges?);
            Some(all)
        });
    let given = (sandbox.clone(), endpoints.clone());
    let decided = |model: &mut Model, always: bool| match reached.clone() {
        Some(edges) => model.decide(fleet, edges, &given, always),
        None => Expected::Unresolved,
    };
    // A sandbox syncs its own policy, and anyone may change it.
    let asking = gateway.live.get(&name).filter(|_| random.below(2) == 0);
    let asking = asking.filter(|sandbox| sandbox.granted.is_some());
    let asking = asking.map(|sandbox| sandbox.id.clone());
    // Now and then another sandbox asks in its place.
    let other = gateway.live.values().nth(random.below(6));
    let asking = match (random.below(8), other) {
        (0, Some(other)) => Some(other.id.clone()),
        _ => asking,
    };
    // A change is added to what the sandbox was given before, which is known only of the
    // sandbox the gateway reported creating. One that names no endpoint needs no such
    // thing.
    let changed = |model: &mut Model| match &reached {
        Some(_) if !endpoints.is_empty() && !model.speaks_for(&name, asking.as_deref()) => {
            Expected::Unresolved
        }
        _ => decided(model, false),
    };
    let by_sandbox = asking.is_some() && random.below(4) == 0;
    let (method, operation, expected, creates, whole) = match random.below(10) {
        0..=2 => {
            let create = json!({"name": name, "workspaceScope": scope, "spec": {"policy": policy}});
            // A sandbox may not create another.
            let expected = match by_sandbox {
                true => Expected::Unresolved,
                false => decided(model, true),
            };
            ("CreateSandbox", create, expected, true, true)
        }
        3..=5 => {
            let update = json!({"sandbox": name, "workspaceScope": scope, "policy": policy});
            ("UpdateConfig", update, changed(model), false, true)
        }
        6..=8 => {
            let rule = json!({"ruleName": "r", "rule": {"endpoints": written}});
            let update = json!({"sandbox": name, "workspaceScope": scope,
                "mergeOperations": [{"addRule": rule}]});
            let expected = match written.is_empty() {
                true => Expected::Unaffected,
                false => changed(model),
            };
            ("UpdateConfig", update, expected, false, false)
        }
        _ => {
            let create = json!({"name": name, "workspaceScope": scope,
                "spec": {"policy": policy, "providers": ["github"]}});
            ("CreateSandbox", create, Expected::Unresolved, true, true)
        }
    };
    let asked = Asked {
        name,
        node: sandbox,
        asking: asking.filter(|_| !creates || by_sandbox),
        endpoints,
        creates,
        whole,
        edges: reached.unwrap_or_default(),
    };
    (method, operation, expected, asked)
}

/// A route is a real one: from a secret to a sink, along edges that were approved at some
/// time or are asked for, through no other sink and no node twice.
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
            model.ever.contains(&edge) || asked.contains(&edge),
            "{route:?}"
        );
    }
}

/// Decides what took effect again under another catalog, from nothing. The fleet that
/// results, or the revision the catalog would not have approved and why.
fn decided_again(fleet: &Fleet, took_effect: &[Effect]) -> Result<Model, (usize, &'static str)> {
    let mut model = Model::default();
    for effect in took_effect {
        match effect {
            Effect::Granted(revision, node, endpoints) => {
                let reached = (endpoints.iter())
                    .map(|endpoint| fleet.edges(node, endpoint))
                    .try_fold(BTreeSet::new(), |mut all, edges| {
                        all.extend(edges?);
                        Some(all)
                    });
                let edges = reached.ok_or((*revision, "cannot be classified"))?;
                let policy = (node.clone(), endpoints.clone());
                if let Expected::Rejected(_) = model.decide(fleet, edges, &policy, true) {
                    return Err((*revision, "would have been refused"));
                }
            }
            Effect::Ended(node) => {
                model
                    .approved
                    .retain(|(from, to)| from != node && to != node);
                model.note();
            }
            Effect::Noted => _ = model.note(),
        }
    }
    Ok(model)
}

/// Every rejected revision can say where its route came from. Each edge is given with the
/// grant it stood by when the secret could first cross it, after crossing the one before.
fn check_origins(history: &ledger::History, seed: u64) {
    // For each edge, the revisions after which it was in force and the grant it stood by.
    let mut standing: BTreeMap<[String; 2], BTreeMap<usize, usize>> = BTreeMap::new();
    let mut now: BTreeMap<[String; 2], usize> = BTreeMap::new();
    for (index, entry) in history.entries.iter().enumerate() {
        let revision = index + 1;
        if let (Decision::Reject(route), Change::Add(asked)) = (&entry.decision, &entry.change) {
            let mut from = 1;
            let mut expected = Vec::new();
            for hop in route
                .windows(2)
                .map(|pair| [pair[0].clone(), pair[1].clone()])
            {
                let times = standing
                    .get(&hop)
                    .and_then(|times| times.range(from..).next());
                let granted = match times {
                    Some((when, granted)) => {
                        from = *when;
                        *granted
                    }
                    // After an edge that is asked for here come those that stand now.
                    None => {
                        let stands = now.get(&hop).copied();
                        let here = asked.contains(&hop);
                        assert!(
                            stands.is_some() || here,
                            "seed {seed}: {hop:?} at {revision}"
                        );
                        from = revision;
                        stands.unwrap_or(revision)
                    }
                };
                expected.push((hop, granted));
            }
            assert_eq!(
                history.route_with_revisions(revision),
                Some(expected),
                "seed {seed}: {revision}"
            );
        } else {
            match &entry.change {
                Change::Add(edges) => edges.iter().for_each(|edge| {
                    now.entry(edge.clone()).or_insert(revision);
                }),
                Change::Remove(edges) => edges.iter().for_each(|edge| _ = now.remove(edge)),
            }
        }
        for (edge, granted) in &now {
            standing
                .entry(edge.clone())
                .or_default()
                .insert(revision, *granted);
        }
    }
}

/// The grants in force and the exposed nodes of a ledger.
fn fleet_of(path: &std::path::Path) -> (usize, BTreeSet<Edge>, BTreeSet<String>) {
    let (history, outcome) = verified(path);
    let grants = outcome.grants.iter();
    let granted = grants
        .map(|[from, to]| (from.clone(), to.clone()))
        .collect();
    (
        history.entries.len(),
        granted,
        outcome.exposed.into_iter().collect(),
    )
}

/// A ruling is the one the model expected. What kind it was.
fn check_ruling(
    fleet: &Fleet,
    model: &Model,
    before: &BTreeSet<Edge>,
    asked: &BTreeSet<Edge>,
    expected: &Expected,
    ruling: &Ruling,
    context: &str,
) -> &'static str {
    match (expected, ruling) {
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
            check_route(fleet, model, asked, route);
            assert_eq!(&model.approved, before, "{context}");
            "rejected"
        }
        _ => panic!("the model expected otherwise\n{context}"),
    }
}

/// Plays one fleet and its gateway. How often each kind of thing happened.
fn play(seed: u64) -> BTreeMap<&'static str, usize> {
    let scratch = Scratch::new("fleet");
    let mut counts = BTreeMap::new();
    let mut random = Random::new(seed);
    let fleet = Fleet::generate(&mut random);
    let path = scratch.ledger();
    let open = || {
        let (kernel, catalog) = (kernel(), fleet.catalog());
        let adapter = match path.exists() {
            true => Adapter::open(kernel, catalog, path.clone()),
            false => Adapter::start(kernel, catalog, path.clone(), Mode::Enforcing),
        };
        adapter.unwrap().with_time_to_carry_out(Duration::ZERO)
    };
    let mut adapter = open();
    let mut model = Model::default();
    // The ledger says how it was started before anything is decided.
    model.note();
    model.took_effect.push(Effect::Noted);
    let mut gateway = Gateway::default();
    if seed.is_multiple_of(2) {
        let (id, granted) = ("before".to_string(), None);
        gateway.live.insert("box5".into(), Sandbox { id, granted });
    }
    for step in 0..200 {
        // Now and then the interceptor starts again. All it knows is in the ledger.
        if random.below(25) == 0 {
            adapter = open();
            *counts.entry("restarted").or_insert(0) += 1;
        }
        // Now and then the gateway is asked which sandboxes it has, once it has carried out what
        // it was allowed and delivered every report. A name nobody has is then free.
        if random.below(12) == 0 {
            let uncertain = adapter.snapshot().unwrap().uncertain_names;
            assert_eq!(uncertain, model.uncertain(), "seed {seed} step {step}");
            for (name, then) in uncertain {
                let short = name.strip_prefix("default/").unwrap();
                let coming = gateway.pending.iter().any(|(name, ..)| name == short);
                let late =
                    |report: &Report| matches!(report, Report::Created(name, _) if name == short);
                if gateway.live.contains_key(short) || coming || gateway.late.iter().any(late) {
                    continue;
                }
                let mut other = then.clone();
                other.allowed_creations += 1;
                assert_eq!(adapter.free_name(&name, &other).unwrap(), None);
                let (revision, _) = model.end(short);
                let freed = adapter.free_name(&name, &then).unwrap();
                assert_eq!(freed, Some(revision), "seed {seed} step {step}: {name}");
                *counts.entry("freed").or_insert(0) += 1;
            }
            gateway.check(&model, "after freeing names");
        }
        let report = match random.below(16) {
            0..=7 => {
                let before: BTreeSet<Edge> = model.approved.clone();
                let (method, sent, expected, asked) =
                    operation(&mut random, &fleet, &mut model, &gateway);
                let caller = match asked.asking.as_deref() {
                    Some(id) => Caller::Sandbox(id),
                    None => Caller::Person,
                };
                let ruling = adapter.decide(method, &sent, caller).unwrap();
                let context =
                    format!("seed {seed} step {step}: {method} {sent} {caller:?}\n{ruling:?}");
                let edges = &asked.edges;
                let kind =
                    check_ruling(&fleet, &model, &before, edges, &expected, &ruling, &context);
                *counts.entry(kind).or_insert(0) += 1;
                let Asked { name, node, .. } = &asked;
                if let Expected::Approved(revision, _) = &expected {
                    let endpoints = asked.endpoints.clone();
                    let granted = Effect::Granted(*revision, node.clone(), endpoints);
                    model.took_effect.push(granted);
                    // A creation that was recorded is one the name may stand for.
                    if asked.creates {
                        model.names.entry(name.clone()).or_default().creations += 1;
                    }
                }
                // The gateway goes on with what it was not told to deny.
                let allowed = matches!(expected, Expected::Unaffected | Expected::Approved(..));
                match (allowed, asked.creates) {
                    (false, _) => {}
                    (true, true) => {
                        (gateway.pending).push((name.clone(), node.clone(), edges.clone()));
                    }
                    (true, false) => gateway.update(name, node, asked.whole, edges, &context),
                }
                None
            }
            8..=10 => {
                (gateway.create(&mut random)).and_then(|made| gateway.send(&mut random, made))
            }
            11..=13 => {
                (gateway.delete(&mut random)).and_then(|gone| gateway.send(&mut random, gone))
            }
            _ => gateway.arrive(&mut random),
        };
        let Some(report) = report else { continue };
        let (method, sent) = report.sent();
        let context = format!("seed {seed} step {step}: {method} {sent}");
        let ended = model.observe(&report);
        assert_eq!(adapter.observe(method, &sent).unwrap(), ended, "{context}");
        *counts.entry("ended").or_insert(0) += usize::from(ended.is_some());
        gateway.check(&model, &context);
    }

    // What was recorded replays, one change after another, to the model's fleet.
    let (entries, granted, exposed) = fleet_of(&path);
    assert_eq!(entries, model.recorded, "seed {seed}");
    assert_eq!(granted, model.approved, "seed {seed}");
    assert_eq!(
        exposed,
        model.exposed(&fleet, &model.approved),
        "seed {seed}"
    );
    let reached_sink = exposed.iter().any(|node| Model::is_sink(&fleet, node));
    assert!(!reached_sink, "seed {seed}");

    // Another catalog is taken exactly when it would have approved everything that
    // took effect, and then gives the fleet that deciding it all again gives.
    let other = fleet.changed(seed);
    let out = path.with_extension("rebased");
    let history = verified(&path).0;
    check_origins(&history, seed);
    let rebased = openshell::rebase(kernel(), &history, other.catalog(), "operator", &out);
    let again = decided_again(&other, &model.took_effect);
    // What may hold a secret, and is still there to pass it on, still may.
    let lost = again.as_ref().ok().map(|again| {
        let after = again.exposed(&other, &again.approved);
        // A place that data could have come from holds it whatever it is called.
        let host = |(name, _, zone): &(String, Kind, &str)| format!("{name}.{zone}");
        let reached =
            |name: &String| (model.ever.iter()).any(|(from, to)| from == name || to == name);
        let places = (fleet.listed.iter())
            .filter(|(name, ..)| exposed.contains(name) && reached(name))
            .filter(|place| {
                let now = other.listed.iter().find(|found| host(found) == host(place));
                !now.is_some_and(|(name, ..)| after.contains(name))
            });
        let there = |node: &&String| {
            let mut ends = model.approved.iter();
            node.contains('/') && ends.any(|(from, to)| from == *node || to == *node)
        };
        let sandboxes = exposed.iter().filter(|node| !after.contains(*node));
        places.count() + sandboxes.filter(there).count()
    });
    match (again, rebased) {
        (Ok(_), Err(error)) if lost > Some(0) => {
            assert!(error.to_string().contains("may hold a secret"), "{error}");
            assert!(!out.exists(), "seed {seed}");
            *counts.entry("would forget").or_insert(0) += 1;
        }
        (Ok(again), Ok(decided)) => {
            assert_eq!(lost, Some(0), "seed {seed}");
            assert_eq!(decided, model.took_effect.len(), "seed {seed}");
            // The last entry says which ledger this one was made from.
            let found = fleet_of(&out);
            assert_eq!(found.0, again.recorded + 1, "seed {seed}");
            assert_eq!(found.1, again.approved, "seed {seed}");
            if again.recorded > 0 {
                assert_eq!(
                    found.2,
                    again.exposed(&other, &again.approved),
                    "seed {seed}"
                );
            }
            *counts.entry("taken").or_insert(0) += 1;
        }
        (Err((revision, why)), Err(error)) => {
            let expected = format!("revision {revision} {why}");
            assert!(
                error.to_string().contains(&expected),
                "seed {seed}: {error}"
            );
            assert!(!out.exists(), "seed {seed}");
            *counts.entry("turned down").or_insert(0) += 1;
        }
        (expected, found) => {
            let expected = expected.map(|model| model.recorded);
            panic!("seed {seed}: the model expected {expected:?}, rebase gave {found:?}");
        }
    }
    counts
}

#[test]
fn the_gate_rules_as_a_model_of_the_fleet_does() {
    let mut counts = BTreeMap::new();
    std::thread::scope(|scope| {
        let playing = |thread: u64| {
            let seeds = (0..60).filter(move |seed| seed % 6 == thread);
            scope.spawn(move || seeds.map(play).collect::<Vec<_>>())
        };
        let playing: Vec<_> = (0..6).map(playing).collect();
        for played in playing
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
        {
            for (kind, count) in played {
                *counts.entry(kind).or_insert(0) += count;
            }
        }
    });
    eprintln!("{counts:?}");
    for kind in [
        "unaffected",
        "unresolved",
        "approved",
        "rejected",
        "ended",
        "restarted",
        "freed",
    ] {
        assert!(
            counts.get(kind).is_some_and(|count| *count > 100),
            "{kind}: {counts:?}"
        );
    }
    for kind in ["taken", "turned down", "would forget"] {
        assert!(
            counts.get(kind).is_some_and(|count| *count > 5),
            "{kind}: {counts:?}"
        );
    }
}
