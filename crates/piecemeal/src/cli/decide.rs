use super::args::{Input, PolicyArgs};
use super::{InFile, print, read_catalog, report};
use piecemeal::catalog::PUBLIC;
use piecemeal::decider::{Decider, ExpectedNode, Grant, Ruling, Transaction};
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::{self, DecidedPlan, LedgerFile};
use piecemeal::openshell::{self, Basis, Policy};
use piecemeal::{Decision, Kernel, Plan};
use std::fs::File;
use std::io;
use std::path::Path;
use std::process::ExitCode;

pub(super) fn check(input: Input, ledger: Option<&LedgerFile>, json: bool) -> Result<ExitCode> {
    let kernel = Kernel::bundled()?;
    let path = ledger.map(|ledger| ledger.path.as_path());
    let decided = match input {
        Input::Plan(plan) => {
            let title = plan.display().to_string();
            let read = read_plan(&plan)?;
            if let (None, Some(name)) = (ledger, read.unused_source_or_sink()) {
                let unused = format!("{name} is a source or sink that no step uses");
                return error::invalid(unused).in_file(&plan);
            }
            ledger::check_plan(&kernel, ledger, read).map(|decided| (title, decided.into()))
        }
        Input::Policy(args) => {
            let catalog = read_catalog(&args.catalog)?;
            let request = PolicyRequest::read(args, false)?;
            let decide = |transaction: &mut Transaction| request.decide(transaction, ledger);
            Decider::preview(&kernel, &catalog, path, decide)
                .map(|decided| (request.title(), decided))
        }
    };

    let (title, decided) = match path {
        Some(path) => decided.in_file(path)?,
        None => decided?,
    };
    let title = match path {
        None => format!("Offline preview · {title} · initial grants: none"),
        Some(path) => format!(
            "Offline preview · {title} · after revision {} of {}",
            decided.baseline,
            path.display()
        ),
    };

    print(if json {
        report::steps_json(path.map(|_| decided.baseline), None, &decided.decisions)
    } else {
        decided.text(title)
    })?;
    Ok(decided.exit_code())
}

pub(super) fn record(
    input: Input,
    ledger: &LedgerFile,
    create: bool,
    json: bool,
) -> Result<ExitCode> {
    let kernel = Kernel::bundled()?;
    let path = &ledger.path;
    if !create && !path.exists() {
        return error::invalid("there is no ledger here; pass --create to start one").in_file(path);
    }

    let recorded = match input {
        Input::Plan(plan) => {
            let title = plan.display().to_string();
            ledger::record_plan(&kernel, ledger, read_plan(&plan)?, create)
                .map(|decided| (title, decided.into()))
        }
        Input::Policy(args) => {
            let catalog = read_catalog(&args.catalog)?;
            let request = PolicyRequest::read(args, create)?;
            let decide = |transaction: &mut Transaction| request.decide(transaction, Some(ledger));
            let decided = if create {
                Decider::create(kernel, catalog, path.clone(), decide).map(|(_, decided)| decided)
            } else {
                Decider::open(kernel, catalog, path.clone())
                    .and_then(|decider| decider.transaction(decide))
            };
            decided.map(|decided| (request.title(), decided))
        }
    };

    let (title, decided) = recorded.in_file(path)?;
    print(if json {
        report::steps_json(
            Some(decided.baseline),
            Some(&decided.head),
            &decided.decisions,
        )
    } else {
        let title = format!("Recorded · {title} · {}", path.display());
        format!("{}\nHead  {}", decided.text(title), decided.head)
    })
    .map_err(|error| Error::invalid(format!("the steps were recorded, but {error}")))?;
    Ok(decided.exit_code())
}

struct Decided {
    baseline: usize,
    first: usize,
    decisions: Vec<Decision>,
    head: String,
    note: String,
}

impl From<DecidedPlan> for Decided {
    fn from(plan: DecidedPlan) -> Self {
        Self {
            baseline: plan.baseline,
            first: plan.baseline + 1,
            decisions: plan.decisions,
            head: plan.head,
            note: String::new(),
        }
    }
}

impl Decided {
    fn text(&self, title: String) -> String {
        report::steps_text(title, self.first, &self.decisions) + &self.note
    }

    fn exit_code(&self) -> ExitCode {
        let is_rejected = |decision: &Decision| matches!(decision, Decision::Reject(_));
        if self.decisions.iter().any(is_rejected) {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }
}

struct PolicyRequest {
    args: PolicyArgs,
    policy: Policy,
    creates_ledger: bool,
}

impl PolicyRequest {
    fn read(args: PolicyArgs, creates_ledger: bool) -> Result<Self> {
        let opened = File::open(&args.policy).map_err(Error::invalid);
        let policy = opened.and_then(Policy::read).in_file(&args.policy)?;
        Ok(Self {
            args,
            policy,
            creates_ledger,
        })
    }

    fn title(&self) -> String {
        format!("{} as {}", self.args.policy.display(), self.args.sandbox)
    }

    fn decide(
        &self,
        transaction: &mut Transaction,
        ledger: Option<&LedgerFile>,
    ) -> Result<Decided> {
        let name = &self.args.sandbox;
        match ledger {
            Some(ledger) => ledger.check_head(&transaction.history().head)?,
            None if self.args.expected_node == ExpectedNode::Existing => {
                return error::invalid(format!(
                    "{name} is not known without a ledger. Use --new-sandbox to add it"
                ));
            }
            None => {}
        }
        let baseline = transaction.history().entries.len();
        let node = openshell::current_node(transaction.history(), name)?;
        let edges = openshell::edges(transaction.catalog(), &node, &self.policy)?;
        let grant = Grant {
            basis: Some(Basis::for_policy(&self.policy, &node, &node, false).to_value()),
            subject: node,
            expected_node: self.args.expected_node,
            typed_by_person: true,
            edges: edges.into_iter().collect(),
            always_record: !self.policy.is_empty(),
        };
        transaction.check(&grant)?;
        let unlisted = openshell::unlisted_destinations(transaction.catalog(), &self.policy);
        let hosts = unlisted.join(", ");
        let (first, decisions, note) = match transaction.decide(&grant)? {
            Ruling::Unresolved(reason) => return error::unresolved(reason),
            Ruling::Unaffected if self.creates_ledger => {
                return error::invalid("the policy reaches nothing, so no ledger is started");
            }
            Ruling::Unaffected => {
                let note = "\n   Reaches nothing on the network. Nothing to decide";
                (baseline, Vec::new(), note.to_string())
            }
            Ruling::Approved {
                revision,
                newly_exposed,
            } => {
                let note = if unlisted.is_empty() {
                    String::new()
                } else {
                    format!("\n   Not in the catalog, so taken to hold no secret: {hosts}")
                };
                (revision, vec![Decision::Approve(newly_exposed)], note)
            }
            Ruling::Rejected { revision, route } => {
                let note = match route.as_slice() {
                    [.., last, sink]
                        if sink == PUBLIC && *last == grant.subject && !unlisted.is_empty() =>
                    {
                        format!("\n   {PUBLIC} here is {hosts}")
                    }
                    _ => String::new(),
                };
                (revision, vec![Decision::Reject(route)], note)
            }
        };
        Ok(Decided {
            baseline,
            first,
            decisions,
            head: transaction.history().head.clone(),
            note,
        })
    }
}

fn read_plan(path: &Path) -> Result<Plan> {
    let plan = if path == Path::new("-") {
        Plan::read(io::stdin().lock())
    } else {
        File::open(path)
            .map_err(Error::invalid)
            .and_then(Plan::read)
    };
    plan.in_file(path)
}
