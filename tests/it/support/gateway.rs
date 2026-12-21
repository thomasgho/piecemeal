//! What a gateway sends an interceptor and reports to it, and an adapter to send it to.

use super::{CATALOG, catalog, kernel};
use piecemeal::catalog::Catalog;
use piecemeal::ledger::History;
use piecemeal::openshell::{Adapter, Mode};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

/// An adapter on the ledger at a path, which is started if there is none.
pub fn adapter(ledger: &Path) -> Adapter {
    with_catalog(ledger, catalog(CATALOG))
}

pub fn with_catalog(ledger: &Path, catalog: Catalog) -> Adapter {
    let path = ledger.to_path_buf();
    let adapter = match ledger.exists() {
        true => Adapter::open(kernel(), catalog, path),
        false => Adapter::start(kernel(), catalog, path, Mode::Enforcing),
    };
    adapter.unwrap().with_time_to_carry_out(Duration::ZERO)
}

pub fn policy(hosts: &[&str]) -> Value {
    let endpoints: Vec<_> = hosts
        .iter()
        .map(|host| json!({"host": host, "port": 443.0}))
        .collect();
    json!({"version": 1.0, "networkPolicies": {"r": {"name": "r", "endpoints": endpoints}}})
}

pub fn create(name: &str, hosts: &[&str]) -> Value {
    json!({
        "name": name,
        "workspaceScope": {"workspace": "default"},
        "spec": {"policy": policy(hosts)},
    })
}

pub fn update(name: &str, fields: Value) -> Value {
    let mut operation = json!({"sandbox": name, "workspaceScope": {"workspace": "default"}});
    let fields = fields.as_object().unwrap().clone();
    operation.as_object_mut().unwrap().extend(fields);
    operation
}

pub fn created(name: &str, id: &str) -> Value {
    json!({"sandbox": {"metadata": {"id": id, "name": name, "workspace": "default"}}})
}

pub fn deleted(id: &str, outcome: &str) -> Value {
    json!({"sandboxId": id, "outcome": outcome})
}

pub fn profile(id: &str, hosts: &[&str]) -> Value {
    let endpoint = |host: &&str| json!({"host": host, "port": 443.0});
    let endpoints: Vec<Value> = hosts.iter().map(endpoint).collect();
    json!({"id": id, "endpoints": endpoints})
}

pub fn revision(adapter: &Adapter) -> usize {
    let entries = |history: &History| history.entries.len();
    adapter.read_history(entries).unwrap()
}
