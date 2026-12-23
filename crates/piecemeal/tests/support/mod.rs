pub mod command;
pub mod gateway;
pub mod plans;
pub mod random;
pub mod served;

use piecemeal::Kernel;
use piecemeal::catalog::Catalog;
use piecemeal::ledger::{self, LedgerFile, Verified};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// A path in the repository's top directory, where make builds.
macro_rules! top {
    ($path:literal) => {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../", $path)
    };
}
pub(crate) use top;

pub const KERNEL: &str = top!("target/libexec/piecemeal/kernel");

pub const CATALOG_PATH: &str = top!("examples/shared-store/catalog.yaml");
pub const CATALOG: &str = include_str!(top!("examples/shared-store/catalog.yaml"));
pub const CUSTOMERS: &str = "customers.internal.test";
pub const DOCS: &str = "docs.internal.test";
pub const COLLECTOR: &str = "collector.public.test";

pub const PLAN: &str = include_str!("../fixtures/plan.yaml");
pub const NEXT_PLAN: &str = "version: 1
sources: [customer-data]
sinks: [public]
nodes: [docs, approved-export, fresh-publisher]
steps:
  - add: [[approved-export, fresh-publisher], [fresh-publisher, public]]
  - add: [[docs, fresh-publisher]]
";

pub struct Scratch(TempDir);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let prefix = format!("piecemeal-{name}-");
        Self(tempfile::Builder::new().prefix(&prefix).tempdir().unwrap())
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    pub fn ledger(&self) -> PathBuf {
        self.file("ledger.sqlite")
    }

    /// The ledger of a state directory of its own.
    pub fn ledger_in(&self, state: &str) -> PathBuf {
        let state = self.file(state);
        fs::create_dir_all(&state).unwrap();
        state.join("ledger.sqlite")
    }
}

thread_local! {
    static HELD: RefCell<Vec<Scratch>> = const { RefCell::new(Vec::new()) };
}

pub fn scratch_ledger(name: &str) -> PathBuf {
    let scratch = Scratch::new(name);
    let path = scratch.ledger();
    HELD.with_borrow_mut(|held| held.push(scratch));
    path
}

pub fn kernel() -> Kernel {
    Kernel::at_path(fs::canonicalize(KERNEL).expect("run make kernel first"))
}

pub fn catalog(text: &str) -> Catalog {
    Catalog::read(text.as_bytes()).unwrap()
}

pub fn verified(path: &Path) -> Verified {
    let ledger = LedgerFile {
        path: path.to_path_buf(),
        expected_head: None,
    };
    ledger::read_verified(&kernel(), &ledger).unwrap()
}

pub fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(std::string::ToString::to_string).collect()
}
