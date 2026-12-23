use super::args::Served;
use super::state::StateDirectory;
use super::{InFile, print, read_catalog, report};
use piecemeal::Kernel;
use piecemeal::catalog::PUBLIC;
use piecemeal::decider::{Decider, ExpectedNode, Grant, Ruling, Transaction};
use piecemeal::error::{self, Error, Result};
use piecemeal::openshell::{self, Basis, Policy};
use std::fs::File;
use std::path::Path;
use std::process::ExitCode;

pub(super) fn check(
    path: &Path,
    (name, expected_node): (String, ExpectedNode),
    served: &Served,
    empty_allowed: bool,
    json: bool,
) -> Result<ExitCode> {
    let kernel = Kernel::bundled()?;
    let catalog = read_catalog(&served.catalog)?;
    let opened = File::open(path).map_err(Error::invalid);
    let policy = opened.and_then(Policy::read).in_file(path)?;
    let ledger = Some(StateDirectory::ledger_in(&served.state)).filter(|ledger| ledger.exists());
    if ledger.is_none() && !empty_allowed {
        return error::invalid("there is no ledger here").in_file(&served.state);
    }
    let request = Request {
        name,
        expected_node,
        policy,
        has_history: ledger.is_some(),
    };
    let decide = |transaction: &mut Transaction| request.decide(transaction);
    let decided = Decider::preview(&kernel, &catalog, ledger.as_deref(), decide);
    let decided = match &ledger {
        Some(ledger) => decided.in_file(ledger)?,
        None => decided?,
    };

    print(if json {
        report::check_json(ledger.as_ref().map(|_| decided.baseline), &decided.ruling)
    } else {
        let on = match &ledger {
            Some(ledger) => format!("after entry {} of {}", decided.baseline, ledger.display()),
            None => format!("no ledger in {}, so no flows", served.state.display()),
        };
        let title = format!("Check · {} as {} · {on}", path.display(), request.name);
        report::check_text(title, decided.baseline + 1, &decided.ruling) + &decided.note
    })?;
    let is_rejected = matches!(decided.ruling, Ruling::Rejected { .. });
    Ok(if is_rejected {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

struct Request {
    name: String,
    expected_node: ExpectedNode,
    policy: Policy,
    has_history: bool,
}

struct Decided {
    baseline: usize,
    ruling: Ruling,
    note: String,
}

impl Request {
    fn decide(&self, transaction: &mut Transaction) -> Result<Decided> {
        let name = &self.name;
        if !self.has_history && self.expected_node == ExpectedNode::Existing {
            return error::invalid(format!(
                "{name} is not known without a ledger. Use --new-sandbox to add it"
            ));
        }
        let baseline = transaction.history().entries.len();
        let node = openshell::current_node(transaction.history(), name)?;
        let edges = openshell::edges(transaction.catalog(), &node, &self.policy)?;
        let grant = Grant {
            basis: Some(Basis::for_policy(&self.policy, &node, &node, false).to_value()),
            subject: node,
            expected_node: self.expected_node,
            typed_by_person: true,
            edges: edges.into_iter().collect(),
            always_record: !self.policy.is_empty(),
        };
        transaction.check(&grant)?;
        let unlisted = openshell::unlisted_destinations(transaction.catalog(), &self.policy);
        let hosts = unlisted.join(", ");
        let ruling = transaction.decide(&grant)?;
        let note = match &ruling {
            Ruling::Unresolved(reason) => return error::unresolved(reason.clone()),
            Ruling::Unaffected => "\n   Reaches nothing on the network".to_string(),
            Ruling::Approved { .. } if !unlisted.is_empty() => {
                format!("\n   Not in the catalog, so taken to hold no secret: {hosts}")
            }
            Ruling::Rejected { route, .. } => match route.as_slice() {
                [.., last, sink]
                    if sink == PUBLIC && *last == grant.subject && !unlisted.is_empty() =>
                {
                    format!("\n   {PUBLIC} here means {hosts}")
                }
                _ => String::new(),
            },
            Ruling::Approved { .. } => String::new(),
        };
        Ok(Decided {
            baseline,
            ruling,
            note,
        })
    }
}
