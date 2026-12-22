mod file;
mod history;
mod open;

pub use file::{LedgerFile, with_lock_at_head};
pub use history::{Entry, History};
pub(crate) use open::OpenLedger;

use crate::error::{self, Result};
use crate::graph::{Change, Edge};
use crate::kernel::{Decision, Kernel};
use crate::plan::Plan;
use std::collections::BTreeSet;

/// A history that the kernel decided again, with what holds after it.
#[derive(Debug)]
pub struct Verified {
    pub history: History,
    pub grants: Vec<Edge>,
    pub exposed: Vec<String>,
}

pub fn read_verified(kernel: &Kernel, ledger: &LedgerFile) -> Result<Verified> {
    let mut open = OpenLedger::open(kernel, &ledger.path)?;
    ledger.check_head(&open.history().head)?;
    let (grants, exposed) = open.state()?;
    Ok(Verified {
        history: open.into_history(),
        grants,
        exposed,
    })
}

#[derive(Debug)]
pub struct DecidedPlan {
    pub baseline: usize,
    pub decisions: Vec<Decision>,
    pub head: String,
}

pub fn check_plan(kernel: &Kernel, ledger: Option<&LedgerFile>, plan: Plan) -> Result<DecidedPlan> {
    let mut open = match ledger {
        Some(ledger) => {
            let open = OpenLedger::open(kernel, &ledger.path)?;
            ledger.check_head(&open.history().head)?;
            open
        }
        None => OpenLedger::unsaved(kernel, plan.sources.clone(), plan.sinks.clone(), None)?,
    };
    decide_plan(&mut open, plan)
}

pub fn record_plan(
    kernel: &Kernel,
    ledger: &LedgerFile,
    plan: Plan,
    create: bool,
) -> Result<DecidedPlan> {
    let path = &ledger.path;
    let mut open = if create {
        OpenLedger::create(kernel, path, plan.sources.clone(), plan.sinks.clone(), None)?
    } else {
        let mut open = OpenLedger::open(kernel, path)?;
        if !open.begin(path)? {
            return error::ledger("the ledger was replaced meanwhile. Try again");
        }
        open
    };
    ledger.check_head(&open.history().head)?;
    let decided = decide_plan(&mut open, plan)?;
    open.commit()?;
    Ok(decided)
}

fn decide_plan(ledger: &mut OpenLedger, plan: Plan) -> Result<DecidedPlan> {
    let history = ledger.history();
    if history.catalog().is_some() {
        return error::invalid(
            "the ledger was started with a catalog, so it goes on from policies and not from plans",
        );
    }
    let same = |some: &[String], others: &[String]| {
        some.iter().collect::<BTreeSet<_>>() == others.iter().collect()
    };
    if !same(&plan.sources, &history.sources) || !same(&plan.sinks, &history.sinks) {
        return error::invalid("the plan and the ledger name different sources or sinks");
    }
    let names = plan.steps.iter().flat_map(Change::names);
    history.check_similar_names(names.map(String::as_str))?;
    let baseline = history.entries.len();
    let decisions = plan
        .steps
        .into_iter()
        .map(|change| ledger.record(change, None))
        .collect::<Result<_>>()?;
    Ok(DecidedPlan {
        baseline,
        decisions,
        head: ledger.history().head.clone(),
    })
}
