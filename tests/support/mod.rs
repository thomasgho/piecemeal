pub mod command;
pub mod gateway;
pub mod random;
pub mod served;

use piecemeal::catalog::Catalog;
use piecemeal::ledger::{self, History, LedgerFile};
use piecemeal::{Kernel, Outcome};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub const KERNEL: &str = "target/libexec/piecemeal/kernel";

pub const CATALOG: &str = include_str!("../../examples/release/piecemeal.yaml");
pub const CUSTOMERS: &str = "customers.internal.test";
pub const DOCS: &str = "docs.internal.test";
pub const COLLECTOR: &str = "collector.public.test";

pub const PLAN: &str = include_str!("../../examples/release/plan.yaml");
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
        self.file("fleet.sqlite")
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

pub fn verified(path: &Path) -> (History, Outcome) {
    let ledger = LedgerFile {
        path: path.to_path_buf(),
        expected_head: None,
    };
    ledger::read_verified(&kernel(), &ledger).unwrap()
}

pub fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(std::string::ToString::to_string).collect()
}
