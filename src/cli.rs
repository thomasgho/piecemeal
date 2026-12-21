mod args;
mod prune;
mod release;
mod report;
mod serve;

use args::{Command, Format, Input, Template};
use piecemeal::admission::Grant;
use piecemeal::catalog::{Catalog, PUBLIC};
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::{self, History, Ledger, Replay};
use piecemeal::openshell::{self, Failure, Policy};
use piecemeal::{Decision, Kernel, Origin, Outcome, PROTOCOL, Plan, Presence};
use rusqlite::{Connection, ErrorCode};
use std::ffi::OsString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const DEFAULT_PLAN: &str = "plan.yaml";
const DEFAULT_CATALOG: &str = "piecemeal.yaml";
/// The ledger and the socket that `serve` keeps in its state directory.
const LEDGER: &str = "ledger.sqlite";
const SOCKET: &str = "interceptor.sock";
/// Held by whoever writes to a state directory's ledger as its interceptor would.
const LOCK: &str = "lock";
/// Where `rebase --state` writes a ledger before it takes the place of the one served.
const REBASED: &str = "ledger.sqlite.rebased";

pub fn run(args: impl Iterator<Item = OsString>) -> Result<ExitCode> {
    match Command::parse(args)? {
        Command::Check {
            input,
            ledger,
            format,
        } => check(&input, ledger.as_ref(), format),
        Command::Record {
            input,
            ledger,
            create,
            format,
        } => record(&input, &ledger, create, format),
        Command::Status { ledger, format } => status(&ledger, format),
        Command::Explain {
            revision,
            ledger,
            format,
        } => explain(revision, &ledger, format),
        Command::Export { ledger, out } => export(&ledger, &out),
        Command::Replay { bundle, head } => replay(&bundle, &head),
        Command::Rebase {
            ledger,
            catalog,
            out,
            state,
        } => rebase(&ledger, &catalog, &out, state.as_deref()),
        Command::Serve {
            config,
            state,
            mode,
            create,
            trace,
        } => serve::serve(&config, &state, mode, create, trace.as_deref()),
        Command::Prune {
            state,
            config,
            gateway,
        } => prune::prune(&state, &config, &gateway),
        Command::ExportPrepare {
            state,
            config,
            store,
            from,
            commit,
            path,
        } => release::prepare(&state, &config, &store, &from, &commit, &path),
        Command::ExportInspect { state, id } => release::inspect(&state, &id),
        Command::Declassify {
            state,
            config,
            id,
            digest,
            sink,
            reason,
        } => release::declassify(&state, &config, &id, &digest, &sink, &reason),
        Command::Doctor => doctor(),
        Command::Init(template) => init(template),
        Command::Version => print(format!("piecemeal {}", env!("CARGO_PKG_VERSION"))),
        Command::Help => print(args::HELP),
    }
}

fn print(text: impl AsRef<str>) -> Result<ExitCode> {
    writeln!(io::stdout().lock(), "{}", text.as_ref())
        .map_err(|error| Error::invalid(format!("cannot write the result: {error}")))?;
    Ok(ExitCode::SUCCESS)
}

fn doctor() -> Result<ExitCode> {
    let kernel = Kernel::bundled()?;
    match kernel.probe() {
        Ok(path) => {
            let pinned = if Kernel::pinned() {
                ""
            } else {
                "\nThis build did not record which kernel it belongs to."
            };
            print(format!("Kernel OK  {PROTOCOL}  {}{pinned}", path.display()))
        }
        Err(error) => {
            eprintln!("Kernel check failed: {error}");
            Ok(ExitCode::FAILURE)
        }
    }
}

fn init(template: Template) -> Result<ExitCode> {
    let starter = [(DEFAULT_PLAN, include_str!("../examples/starter.yaml"))];
    let release = [
        (DEFAULT_PLAN, include_str!("../examples/release/plan.yaml")),
        (
            DEFAULT_CATALOG,
            include_str!("../examples/release/piecemeal.yaml"),
        ),
        (
            "writer.yaml",
            include_str!("../examples/release/writer.yaml"),
        ),
        (
            "publisher.yaml",
            include_str!("../examples/release/publisher.yaml"),
        ),
    ];
    let files = match template {
        Template::Starter => &starter[..],
        Template::Release => &release[..],
    };
    let present = |name: &str| Path::new(name).symlink_metadata().is_ok();
    if let Some((name, _)) = files.iter().find(|(name, _)| present(name)) {
        return error::invalid(format!("{name} already exists"));
    }
    for (name, contents) in files {
        let mut file =
            File::create_new(name).map_err(|e| Error::invalid(format!("{name}: {e}")))?;
        file.write_all(contents.as_bytes())
            .map_err(|e| Error::invalid(format!("{name}: {e}")))?;
    }
    let names: Vec<_> = files.iter().map(|(name, _)| *name).collect();
    let mut message = format!("Created {}. Run piecemeal check.", names.join(", "));
    if matches!(template, Template::Release) {
        message += "\nThe last step demonstrates a rejected publication (exit 1).\n\
                    The same history from policy files, with --ledger FILE on each:\n  \
                    piecemeal record --create --new-sandbox writer --policy writer.yaml\n  \
                    piecemeal check --new-sandbox publisher --policy publisher.yaml";
    }
    print(message)
}

fn named<T>(path: &Path, result: Result<T>) -> Result<T> {
    result.map_err(|error| error.within(path.display()))
}

/// The directory that holds the ledger and the socket, open to its owner only. One that
/// is there already and open to others is refused: they could put back an older ledger.
fn private_directory(state: &Path) -> Result<PathBuf> {
    let made = DirBuilder::new().recursive(true).mode(0o700).create(state);
    let found = made.and_then(|()| state.canonicalize());
    let directory = named(state, found.map_err(Error::invalid))?;
    let mode = std::fs::metadata(&directory).map(|found| found.permissions().mode());
    match named(state, mode.map_err(Error::invalid))? & 0o077 {
        0 => Ok(directory),
        _ => named(
            state,
            error::invalid("it is open to other users. Make it 0700"),
        ),
    }
}

/// Takes a state directory for this process alone, until what is returned is dropped or the
/// process ends, however it ends. Which sandbox a name stands for is read from the ledger
/// and then written to, so two interceptors on one ledger could each miss what the other
/// was told. The lock is SQLite's, on a database that stays empty.
fn claim(state: &Path) -> Result<Connection> {
    let busy = "an interceptor is serving this state. Stop it first";
    named(state, exclusive(&state.join(LOCK), Duration::ZERO, busy))
}

/// Holds a file against other processes until the connection is dropped. What to say if one
/// has it for longer than the caller waits.
fn exclusive(path: &Path, wait: Duration, busy: &str) -> Result<Connection> {
    let taken = Connection::open(path).and_then(|lock| {
        lock.busy_timeout(wait)?;
        lock.execute_batch("BEGIN EXCLUSIVE")?;
        Ok(lock)
    });
    taken.map_err(|error| match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy) => Error::ledger(busy),
        _ => Error::ledger(error).within(path.display()),
    })
}

fn verified(ledger: &Ledger) -> Result<(History, Outcome)> {
    named(&ledger.path, ledger::verified(&Kernel::bundled()?, ledger))
}

fn read(path: &Path) -> Result<Plan> {
    let plan = if path == Path::new("-") {
        Plan::read(io::stdin().lock())
    } else {
        File::open(path)
            .map_err(Error::invalid)
            .and_then(Plan::read)
    };
    named(path, plan)
}

/// What a command was asked to decide, and the name to report it under.
enum Loaded {
    /// A plan, and for one made from a policy the destinations the catalog does not list.
    Plan(Plan, String, Vec<String>),
    /// The policy lets the sandbox reach nothing, so there is nothing to decide.
    Nothing(Origin, String),
}

/// What was asked, and the ledger to decide it against. A policy is read with the ledger,
/// which says what sandbox a name stands for, so the ledger is held to the head it had then.
fn load(input: &Input, ledger: Option<&Ledger>) -> Result<(Loaded, Option<Ledger>)> {
    let mut held = ledger.cloned();
    let (sandbox, presence, policy, catalog) = match input {
        Input::Plan(path) => {
            let name = path.display().to_string();
            return Ok((Loaded::Plan(read(path)?, name, Vec::new()), held));
        }
        Input::Policy {
            sandbox,
            presence,
            policy,
            catalog,
        } => (sandbox, *presence, policy, catalog),
    };
    let open = |path: &Path| File::open(path).map_err(Error::invalid);
    let classified = named(catalog, open(catalog).and_then(Catalog::read))?;
    let document = named(policy, open(policy).and_then(Policy::read))?;
    let title = format!("{} as {sandbox}", policy.display());
    // A ledger kept for a gateway may say that the name stands for a new sandbox by now.
    let recorded = ledger.filter(|ledger| ledger.path.exists());
    let recorded = recorded.map(|ledger| named(&ledger.path, ledger::recorded(ledger)));
    let recorded = recorded.transpose()?;
    if let (Some(held), Some(history)) = (&mut held, &recorded) {
        held.head = Some(history.head.clone());
    }
    let sandbox = &match recorded {
        Some(history) if history.catalog().is_some() => openshell::node(&history, sandbox)?,
        _ => sandbox.clone(),
    };
    let grant = match openshell::edges(&classified, sandbox, &document) {
        Ok(edges) => Grant {
            subject: sandbox.clone(),
            presence,
            typed: true,
            edges: edges.into_iter().collect(),
            // A policy that leads nowhere under any catalog leaves nothing to record.
            basis: Some(document.record(sandbox, sandbox, false).basis()),
            news: !document.is_idle(),
        },
        Err(Failure::Invalid(error)) => return named(policy, error::invalid(error)),
        Err(Failure::Unresolved(reason)) => return named(policy, error::unresolved(reason)),
    };
    let loaded = match named(policy, grant.plan(&classified))? {
        (_, Some(plan)) => {
            let unlisted = openshell::unlisted(&classified, &document);
            Loaded::Plan(plan, title, unlisted)
        }
        (origin, None) => Loaded::Nothing(origin, title),
    };
    Ok((loaded, held))
}

/// Without a ledger there is no sandbox whose policy could change.
fn unknown(sandbox: &str) -> String {
    format!("{sandbox} is not known without a ledger. Use --new-sandbox to add it")
}

/// Reports a policy that reaches nothing. A ledger is still opened and held to its head
/// and catalog, so that the report is about the history it names.
fn nothing(
    origin: &Origin,
    title: &str,
    ledger: Option<&Ledger>,
    format: Format,
) -> Result<ExitCode> {
    let recorded = match ledger {
        None if origin.presence == Presence::New => None,
        None => return error::invalid(unknown(&origin.subject)),
        Some(ledger) => {
            let (history, _) = verified(ledger)?;
            named(&ledger.path, history.accepts(Some(origin), &[]))?;
            Some(history)
        }
    };
    let baseline = recorded.as_ref().map(|history| history.entries.len());
    let head = recorded.as_ref().map(|history| history.head.as_str());
    print(match format {
        Format::Json => report::steps_json(baseline, head, &[]),
        Format::Text => format!("{title} reaches nothing on the network. Nothing to decide."),
    })
}

/// What `public` stands for where a policy's own sandbox is the one that reaches it.
fn public(plan: &Plan, unlisted: &[String], decisions: &[Decision]) -> String {
    let reaches = |decision: &Decision| match (decision, plan.origin()) {
        (Decision::Reject(route), Some(origin)) => {
            matches!(route.as_slice(), [.., last, sink] if sink == PUBLIC && *last == origin.subject)
        }
        _ => false,
    };
    match decisions.iter().any(reaches) && !unlisted.is_empty() {
        true => format!("\n   {PUBLIC} here is {}", unlisted.join(", ")),
        false => String::new(),
    }
}

fn verdict(decisions: &[Decision]) -> ExitCode {
    if decisions.iter().any(|d| matches!(d, Decision::Reject(_))) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn check(input: &Input, ledger: Option<&Ledger>, format: Format) -> Result<ExitCode> {
    let (loaded, ledger) = load(input, ledger)?;
    let ledger = ledger.as_ref();
    let (plan, name, unlisted) = match loaded {
        Loaded::Plan(plan, name, unlisted) => (plan, name, unlisted),
        Loaded::Nothing(origin, title) => return nothing(&origin, &title, ledger, format),
    };
    let kernel = Kernel::bundled()?;
    let (baseline, decisions) = match ledger {
        None => {
            // A plan written by hand with no recorded history is everything there is. A
            // catalog lists more than one policy reaches.
            if let (Input::Plan(path), Some(name)) = (input, plan.unused_endpoint()) {
                let unused = format!("{name} is a source or sink that no step uses");
                return named(path, error::invalid(unused));
            }
            if let Some(origin) = plan
                .origin()
                .filter(|origin| origin.presence != Presence::New)
            {
                return error::invalid(unknown(&origin.subject));
            }
            (None, kernel.check(&plan)?.decisions)
        }
        Some(ledger) => {
            let preview = ledger::preview(&kernel, ledger, &plan);
            let admission = named(&ledger.path, preview)?;
            (Some(admission.baseline), admission.decisions)
        }
    };
    print(match format {
        Format::Json => report::steps_json(baseline, None, &decisions),
        Format::Text => {
            let start = match (baseline, ledger) {
                (Some(revision), Some(ledger)) => {
                    format!("after revision {revision} of {}", ledger.path.display())
                }
                _ => "initial grants: none".into(),
            };
            let title = format!("Offline preview · {name} · {start}");
            report::steps_text(title, baseline.unwrap_or(0), &decisions)
                + &public(&plan, &unlisted, &decisions)
        }
    })?;
    Ok(verdict(&decisions))
}

fn record(input: &Input, ledger: &Ledger, create: bool, format: Format) -> Result<ExitCode> {
    let (loaded, held) = load(input, Some(ledger))?;
    let ledger = held.as_ref().unwrap_or(ledger);
    let (plan, name, unlisted) = match loaded {
        Loaded::Plan(plan, name, unlisted) => (plan, name, unlisted),
        Loaded::Nothing(_, title) if create => {
            return error::invalid(format!("{title} reaches nothing, so no ledger is started"));
        }
        Loaded::Nothing(origin, title) => return nothing(&origin, &title, Some(ledger), format),
    };
    let file = &ledger.path;
    let recorded = ledger::record(&Kernel::bundled()?, ledger, &plan, create);
    let admission = named(file, recorded)?;
    let (baseline, head, decisions) = (admission.baseline, admission.head, admission.decisions);
    print(match format {
        Format::Json => report::steps_json(Some(baseline), Some(&head), &decisions),
        Format::Text => {
            let title = format!("Recorded · {name} · {}", file.display());
            report::steps_text(title, baseline, &decisions)
                + &public(&plan, &unlisted, &decisions)
                + &format!("\nHead  {head}")
        }
    })
    .map_err(|error| Error::invalid(format!("the steps were recorded, but {error}")))?;
    Ok(verdict(&decisions))
}

/// Puts the ledger a state directory keeps aside under the start of its head and the one
/// that was decided again in its place. The old ledger stays where it is until the new one
/// takes its name, so that a state never stands without one.
fn replace_ledger(ledger: &Ledger, history: &History, out: &Path) -> Result<PathBuf> {
    let kept = ledger
        .path
        .with_extension(format!("sqlite.{}", &history.head[..12]));
    let aside = || {
        if let Err(error) = std::fs::hard_link(&ledger.path, &kept) {
            // The same history may have been put aside before.
            let same = Ledger {
                path: kept.clone(),
                head: Some(history.head.clone()),
            };
            if error.kind() != io::ErrorKind::AlreadyExists || ledger::recorded(&same).is_err() {
                return Err(Error::ledger(error).within(kept.display()));
            }
        }
        std::fs::rename(out, &ledger.path).map_err(Error::ledger)
    };
    // `declassify` may write while this runs. What it wrote is then not in the new ledger.
    let replaced = ledger::while_at(&ledger.path, &history.head, aside);
    named(&ledger.path, replaced)?;
    Ok(kept)
}

fn rebase(ledger: &Ledger, catalog: &Path, out: &Path, state: Option<&Path>) -> Result<ExitCode> {
    // An interceptor that is serving holds the ledger open and would go on recording to
    // the old one.
    let _claimed = state.map(claim).transpose()?;
    if state.is_some() {
        // What an attempt that was cut short left is of no use.
        let _ = std::fs::remove_file(out);
    }
    let (history, _) = verified(ledger)?;
    let opened = File::open(catalog).map_err(Error::invalid);
    let classified = named(catalog, opened.and_then(Catalog::read))?;
    let decided = named(
        out,
        openshell::rebase(
            Kernel::bundled()?,
            &history,
            classified,
            &release::caller()?.0,
            out,
        ),
    )?;
    let mut written = out;
    if state.is_some() {
        // What was decided again is of no use once the ledger has moved on.
        let kept =
            replace_ledger(ledger, &history, out).inspect_err(|_| _ = std::fs::remove_file(out))?;
        written = &ledger.path;
        println!("The ledger before is kept as {}", kept.display());
    }
    let left = history.entries.len() - decided;
    print(format!(
        "Decided {decided} entries again under {} · {}\n\
         {left} that were rejected never took effect and are left out.",
        catalog.display(),
        written.display()
    ))
}

fn status(ledger: &Ledger, format: Format) -> Result<ExitCode> {
    let (history, outcome) = verified(ledger)?;
    print(match format {
        Format::Json => report::status_json(&history, &outcome),
        Format::Text => report::status_text(&ledger.path, &history, &outcome),
    })
}

fn explain(revision: usize, ledger: &Ledger, format: Format) -> Result<ExitCode> {
    let (history, _) = verified(ledger)?;
    let file = &ledger.path;
    let missing = || {
        let last = history.entries.len();
        Error::invalid(format!("no revision {revision}, the last is {last}")).within(file.display())
    };
    if !(1..=history.entries.len()).contains(&revision) {
        return Err(missing());
    }
    print(match format {
        Format::Json => report::entry_json(revision, &history),
        Format::Text => report::entry_text(revision, file, &history),
    })
}

fn export(ledger: &Ledger, out: &Path) -> Result<ExitCode> {
    let (history, _) = verified(ledger)?;
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out);
    let bundle = named(out, created.map_err(Error::invalid))?;
    let mut writer = BufWriter::new(bundle);
    let written = serde_json::to_writer(&mut writer, &history)
        .map_err(Error::invalid)
        .and_then(|()| writer.flush().map_err(Error::invalid))
        .and_then(|()| {
            let size = writer.get_ref().metadata().map_err(Error::invalid)?.len();
            match size > ledger::MAX_BUNDLE {
                true => error::invalid("the history is too long for a bundle that can be replayed"),
                false => Ok(()),
            }
        });
    if written.is_err() {
        let _ = std::fs::remove_file(out);
    }
    named(out, written)?;
    let count = history.entries.len();
    print(format!(
        "Exported {count} decisions to {}\nHead  {}",
        out.display(),
        history.head
    ))
    .map_err(|error| Error::invalid(format!("the bundle was written, but {error}")))
}

fn replay(bundle: &Path, head: &str) -> Result<ExitCode> {
    let file = named(bundle, File::open(bundle).map_err(Error::invalid))?;
    let history = named(bundle, History::read(file))?;
    let mismatch = if history.head != head {
        Some(format!("the bundle has head {}", history.head))
    } else {
        match named(bundle, history.replay(&Kernel::bundled()?))? {
            Replay::Consistent(_) => None,
            Replay::Diverged(reason) => Some(reason),
        }
    };
    if let Some(reason) = mismatch {
        eprintln!("piecemeal: {}: {reason}", bundle.display());
        return Ok(ExitCode::FAILURE);
    }
    let count = history.entries.len();
    print(format!("Verified {count} decisions against head {head}"))
}
