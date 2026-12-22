use super::kernel;
use piecemeal::error::Result;
use piecemeal::ledger::{self, DecidedPlan, LedgerFile};
use piecemeal::{Decision, Kernel, Plan};
use std::path::Path;

fn file(ledger: &Path, expected_head: Option<&str>) -> LedgerFile {
    LedgerFile {
        path: ledger.to_path_buf(),
        expected_head: expected_head.map(String::from),
    }
}

pub fn start(ledger: &Path, plan: &str) -> Result<DecidedPlan> {
    start_with(&kernel(), ledger, plan)
}

pub fn start_with(kernel: &Kernel, ledger: &Path, plan: &str) -> Result<DecidedPlan> {
    let plan = Plan::read(plan.as_bytes())?;
    ledger::record_plan(kernel, &file(ledger, None), plan, true)
}

pub fn record(ledger: &Path, plan: &str) -> Result<DecidedPlan> {
    record_with(&kernel(), ledger, plan, None)
}

pub fn record_with(
    kernel: &Kernel,
    ledger: &Path,
    plan: &str,
    expected_head: Option<&str>,
) -> Result<DecidedPlan> {
    let plan = Plan::read(plan.as_bytes())?;
    ledger::record_plan(kernel, &file(ledger, expected_head), plan, false)
}

pub fn check(ledger: Option<&Path>, plan: &str) -> Result<DecidedPlan> {
    let plan = Plan::read(plan.as_bytes())?;
    let ledger = ledger.map(|ledger| file(ledger, None));
    ledger::check_plan(&kernel(), ledger.as_ref(), plan)
}

pub fn rejects(decided: &DecidedPlan) -> bool {
    let is_rejected = |decision: &Decision| matches!(decision, Decision::Reject(_));
    decided.decisions.iter().any(is_rejected)
}

#[track_caller]
pub fn fails<T: std::fmt::Debug>(result: Result<T>, reason: &str) {
    let error = result.unwrap_err().to_string();
    assert!(error.contains(reason), "{error}");
}
