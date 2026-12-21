//! What the tests share. Nothing here decides anything.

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
use std::sync::atomic::{AtomicUsize, Ordering};

pub const CATALOG: &str = include_str!("../../../examples/release/piecemeal.yaml");
/// The hosts that catalog lists as a secret, a store and a sink.
pub const CUSTOMERS: &str = "customers.internal.test";
pub const DOCS: &str = "docs.internal.test";
pub const COLLECTOR: &str = "collector.public.test";

/// The plan of the example, which the last step makes unsafe.
pub const PLAN: &str = include_str!("../../../examples/release/plan.yaml");
/// More steps for the same fleet, of which the last is unsafe.
pub const NEXT_PLAN: &str = "version: 1
sources: [customer-data]
sinks: [public]
nodes: [docs, approved-export, fresh-publisher]
steps:
  - add: [[approved-export, fresh-publisher], [fresh-publisher, public]]
  - add: [[docs, fresh-publisher]]
";

/// A directory of one test's own, which goes with it whether or not it passes.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let (process, index) = (std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(format!("piecemeal-{process}-{index}-{name}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn ledger(&self) -> PathBuf {
        self.file("fleet.sqlite")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

thread_local! {
    static HELD: RefCell<Vec<Scratch>> = const { RefCell::new(Vec::new()) };
}

/// Where a test may put a ledger. Its directory goes with the thread the test runs on.
pub fn scratch_ledger(name: &str) -> PathBuf {
    let scratch = Scratch::new(name);
    let path = scratch.ledger();
    HELD.with_borrow_mut(|held| held.push(scratch));
    path
}

pub fn kernel() -> Kernel {
    Kernel::at_path(fs::canonicalize("dist/libexec/piecemeal/kernel").unwrap())
}

pub fn catalog(text: &str) -> Catalog {
    Catalog::read(text.as_bytes()).unwrap()
}

/// The history in a ledger and the state it leaves, as the kernel decides it again.
pub fn verified(path: &Path) -> (History, Outcome) {
    let ledger = LedgerFile {
        path: path.to_path_buf(),
        expected_head: None,
    };
    ledger::read_verified(&kernel(), &ledger).unwrap()
}

pub fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}
