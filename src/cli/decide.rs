//! `check` and `record`: deciding a plan, or a policy for one sandbox.

use super::args::Input;
use super::{in_file, print, read_catalog, read_verified, report};
use piecemeal::catalog::PUBLIC;
use piecemeal::decider::Grant;
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::{self, LedgerFile};
use piecemeal::openshell::{self, Basis, Policy};
use piecemeal::{Decision, ExpectedNode, GrantContext, Kernel, Plan};
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::process::ExitCode;

/// An input as it is decided.
enum Loaded {
    Plan {
        title: String,
        plan: Plan,
        /// The destinations of a policy that the catalog does not list.
        unlisted: Vec<String>,
    },
    /// A policy that lets the sandbox reach nothing, so there is nothing to decide.
    EmptyPolicy {
        title: String,
        context: GrantContext,
    },
}

pub(super) fn check(input: &Input, ledger: Option<LedgerFile>, json: bool) -> Result<ExitCode> {
    let (loaded, ledger) = load(input, ledger)?;
    let (title, plan, unlisted) = match loaded {
        Loaded::Plan {
            title,
            plan,
            unlisted,
        } => (title, plan, unlisted),
        Loaded::EmptyPolicy { title, context } => {
            return report_empty_policy(&title, &context, ledger.as_ref(), json);
        }
    };
    let kernel = Kernel::bundled()?;
    let Some(ledger) = ledger else {
        if let (Input::Plan(path), Some(name)) = (input, plan.unused_source_or_sink()) {
            let unused = format!("{name} is a source or sink that no step uses");
            return in_file(path, error::invalid(unused));
        }
        if let Some(context) = plan.context() {
            check_is_new(context)?;
        }
        let decisions = kernel.check(&plan)?.decisions;
        print(match json {
            true => report::steps_json(None, None, &decisions),
            false => {
                let title = format!("Offline preview · {title} · initial grants: none");
                let text = report::steps_text(title, 0, &decisions);
                text + &explain_public(&plan, &unlisted, &decisions)
            }
        })?;
        return Ok(exit_code(&decisions));
    };
    let decided = in_file(&ledger.path, ledger::preview(&kernel, &ledger, &plan))?;
    print(match json {
        true => report::steps_json(Some(decided.baseline), None, &decided.decisions),
        false => {
            let (baseline, file) = (decided.baseline, ledger.path.display());
            let title = format!("Offline preview · {title} · after revision {baseline} of {file}");
            let text = report::steps_text(title, baseline, &decided.decisions);
            text + &explain_public(&plan, &unlisted, &decided.decisions)
        }
    })?;
    Ok(exit_code(&decided.decisions))
}

pub(super) fn record(
    input: &Input,
    ledger: LedgerFile,
    create: bool,
    json: bool,
) -> Result<ExitCode> {
    let (loaded, held) = load(input, Some(ledger.clone()))?;
    let ledger = held.unwrap_or(ledger);
    let (title, plan, unlisted) = match loaded {
        Loaded::Plan {
            title,
            plan,
            unlisted,
        } => (title, plan, unlisted),
        Loaded::EmptyPolicy { title, .. } if create => {
            return error::invalid(format!("{title} reaches nothing, so no ledger is started"));
        }
        Loaded::EmptyPolicy { title, context } => {
            return report_empty_policy(&title, &context, Some(&ledger), json);
        }
    };
    let recorded = ledger::record(&Kernel::bundled()?, &ledger, &plan, create);
    let recorded = in_file(&ledger.path, recorded)?;
    let (baseline, head) = (recorded.baseline, &recorded.head);
    print(match json {
        true => report::steps_json(Some(baseline), Some(head), &recorded.decisions),
        false => {
            let title = format!("Recorded · {title} · {}", ledger.path.display());
            let text = report::steps_text(title, baseline, &recorded.decisions);
            let public = explain_public(&plan, &unlisted, &recorded.decisions);
            format!("{text}{public}\nHead  {head}")
        }
    })
    .map_err(|error| Error::invalid(format!("the steps were recorded, but {error}")))?;
    Ok(exit_code(&recorded.decisions))
}

/// Reads an input, and the ledger it is to be decided on. For a policy the ledger says which
/// node the sandbox's name stands for, so the ledger returned must still have the same head
/// when the policy is decided.
fn load(input: &Input, ledger: Option<LedgerFile>) -> Result<(Loaded, Option<LedgerFile>)> {
    let (name, expected_node, policy_path, catalog) = match input {
        Input::Plan(path) => {
            let loaded = Loaded::Plan {
                title: path.display().to_string(),
                plan: read_plan(path)?,
                unlisted: Vec::new(),
            };
            return Ok((loaded, ledger));
        }
        Input::Policy {
            sandbox,
            expected_node,
            policy,
            catalog,
        } => (sandbox, *expected_node, policy, read_catalog(catalog)?),
    };
    let opened = File::open(policy_path).map_err(Error::invalid);
    let policy = in_file(policy_path, opened.and_then(Policy::read))?;
    let (node, ledger) = find_node(name, ledger)?;
    let edges = in_file(policy_path, openshell::edges(&catalog, &node, &policy))?;
    let grant = Grant {
        basis: Some(Basis::for_policy(&policy, &node, &node, false).to_value()),
        subject: node,
        expected_node,
        typed_by_person: true,
        edges: edges.into_iter().collect(),
        always_record: !policy.is_empty(),
    };
    let title = format!("{} as {name}", policy_path.display());
    let loaded = match in_file(policy_path, grant.plan(&catalog))? {
        (_, Some(plan)) => Loaded::Plan {
            title,
            plan,
            unlisted: openshell::unlisted_destinations(&catalog, &policy),
        },
        (context, None) => Loaded::EmptyPolicy { title, context },
    };
    Ok((loaded, ledger))
}

fn read_plan(path: &Path) -> Result<Plan> {
    let plan = match path == Path::new("-") {
        true => Plan::read(io::stdin().lock()),
        false => File::open(path)
            .map_err(Error::invalid)
            .and_then(Plan::read),
    };
    in_file(path, plan)
}

/// The node a sandbox's name stands for, and the ledger held to the head it was found at.
fn find_node(name: &str, ledger: Option<LedgerFile>) -> Result<(String, Option<LedgerFile>)> {
    let Some(mut ledger) = ledger else {
        return Ok((name.to_string(), None));
    };
    // An empty file is left by a `record --create` that was cut short.
    if !fs::metadata(&ledger.path).is_ok_and(|file| file.len() > 0) {
        return Ok((name.to_string(), Some(ledger)));
    }
    let history = in_file(&ledger.path, ledger::read_unverified(&ledger))?;
    let node = match history.catalog() {
        Some(_) => openshell::current_node(&history, name)?,
        None => name.to_string(),
    };
    ledger.expected_head = Some(history.head);
    Ok((node, Some(ledger)))
}

/// Without a ledger there is no sandbox whose policy could change.
fn check_is_new(context: &GrantContext) -> Result<()> {
    match context.expected_node {
        ExpectedNode::New => Ok(()),
        ExpectedNode::Existing | ExpectedNode::Either => error::invalid(format!(
            "{} is not known without a ledger. Use --new-sandbox to add it",
            context.subject
        )),
    }
}

/// The ledger is still opened, so that a wrong head, catalog or name is noticed.
fn report_empty_policy(
    title: &str,
    context: &GrantContext,
    ledger: Option<&LedgerFile>,
    json: bool,
) -> Result<ExitCode> {
    let history = match ledger {
        None => {
            check_is_new(context)?;
            None
        }
        Some(ledger) => {
            let (history, _) = read_verified(ledger)?;
            in_file(&ledger.path, history.check_context(Some(context), &[]))?;
            Some(history)
        }
    };
    let baseline = history.as_ref().map(|history| history.entries.len());
    let head = history.as_ref().map(|history| history.head.as_str());
    print(match json {
        true => report::steps_json(baseline, head, &[]),
        false => format!("{title} reaches nothing on the network. Nothing to decide."),
    })
}

/// Which destinations of a policy count as `public` because the catalog does not list them.
/// An approval rests on that, and a rejected route may end there.
fn explain_public(plan: &Plan, unlisted: &[String], decisions: &[Decision]) -> String {
    let is_approved = |decision: &Decision| matches!(decision, Decision::Approve(_));
    let reaches_public = |decision: &Decision| match (decision, plan.context()) {
        (Decision::Reject(route), Some(context)) => {
            matches!(route.as_slice(), [.., last, sink] if sink == PUBLIC && *last == context.subject)
        }
        _ => false,
    };
    let hosts = unlisted.join(", ");
    if unlisted.is_empty() {
        String::new()
    } else if decisions.iter().all(is_approved) {
        format!("\n   Not in the catalog, so taken to hold no secret: {hosts}")
    } else if decisions.iter().any(reaches_public) {
        format!("\n   {PUBLIC} here is {hosts}")
    } else {
        String::new()
    }
}

fn exit_code(decisions: &[Decision]) -> ExitCode {
    match decisions
        .iter()
        .any(|decision| matches!(decision, Decision::Reject(_)))
    {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    }
}
