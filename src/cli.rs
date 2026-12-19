mod args;
mod report;

use args::{Command, Format, Template};
use piecemeal::ledger::{self, History, Ledger, Replay};
use piecemeal::{Decision, Kernel, Outcome, PROTOCOL, Plan};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;

const DEFAULT_PLAN: &str = "plan.yaml";

pub fn run(args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    match Command::parse(args)? {
        Command::Check {
            plan,
            ledger,
            format,
        } => check(&plan, ledger.as_ref(), format),
        Command::Record {
            plan,
            ledger,
            create,
            format,
        } => record(&plan, &ledger, create, format),
        Command::Status { ledger, format } => status(&ledger, format),
        Command::Explain {
            revision,
            ledger,
            format,
        } => explain(revision, &ledger, format),
        Command::Export { ledger, out } => export(&ledger, &out),
        Command::Replay { bundle, head } => replay(&bundle, &head),
        Command::Doctor => doctor(),
        Command::Init(template) => init(template),
        Command::Version => print(format!("piecemeal {}", env!("CARGO_PKG_VERSION"))),
        Command::Help => print(args::HELP),
    }
}

fn print(text: impl AsRef<str>) -> Result<ExitCode, String> {
    writeln!(io::stdout().lock(), "{}", text.as_ref())
        .map_err(|error| format!("cannot write the result: {error}"))?;
    Ok(ExitCode::SUCCESS)
}

fn doctor() -> Result<ExitCode, String> {
    let probed = Kernel::bundled().and_then(|kernel| Ok(kernel.probe()?.to_path_buf()));
    match probed {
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

fn init(template: Template) -> Result<ExitCode, String> {
    let contents = match template {
        Template::Starter => include_str!("../examples/starter.yaml"),
        Template::Release => include_str!("../examples/release/plan.yaml"),
    };
    let mut file = File::create_new(DEFAULT_PLAN).map_err(|e| format!("{DEFAULT_PLAN}: {e}"))?;
    file.write_all(contents.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut message = format!("Created {DEFAULT_PLAN}. Run piecemeal check.");
    if matches!(template, Template::Release) {
        message += "\nThe last step demonstrates a rejected publication (exit 1).";
    }
    print(message)
}

fn named<T>(path: &Path, result: Result<T, String>) -> Result<T, String> {
    result.map_err(|error| format!("{}: {error}", path.display()))
}

fn verified(ledger: &Ledger) -> Result<(History, Outcome), String> {
    named(&ledger.path, ledger::verified(&Kernel::bundled()?, ledger))
}

fn read(path: &Path) -> Result<Plan, String> {
    let plan = if path == Path::new("-") {
        Plan::read(io::stdin().lock())
    } else {
        File::open(path)
            .map_err(|e| e.to_string())
            .and_then(Plan::read)
    };
    named(path, plan)
}

fn verdict(decisions: &[Decision]) -> ExitCode {
    if decisions.iter().any(|d| matches!(d, Decision::Reject(_))) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn check(path: &Path, ledger: Option<&Ledger>, format: Format) -> Result<ExitCode, String> {
    let plan = read(path)?;
    let kernel = Kernel::bundled()?;
    let (baseline, decisions) = match ledger {
        None => {
            // With no recorded history the plan is everything there is.
            if let Some(name) = plan.unused_endpoint() {
                let unused = format!("{name} is a source or sink that no step uses");
                return named(path, Err(unused));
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
            let title = format!("Offline preview · {} · {start}", path.display());
            report::steps_text(title, baseline.unwrap_or(0), &decisions)
        }
    })?;
    Ok(verdict(&decisions))
}

fn record(path: &Path, ledger: &Ledger, create: bool, format: Format) -> Result<ExitCode, String> {
    let plan = read(path)?;
    let file = &ledger.path;
    let recorded = ledger::record(&Kernel::bundled()?, ledger, &plan, create);
    let admission = named(file, recorded)?;
    let (baseline, head, decisions) = (admission.baseline, admission.head, admission.decisions);
    print(match format {
        Format::Json => report::steps_json(Some(baseline), Some(&head), &decisions),
        Format::Text => {
            let title = format!("Recorded · {} · {}", path.display(), file.display());
            report::steps_text(title, baseline, &decisions) + &format!("\nHead  {head}")
        }
    })
    .map_err(|error| format!("the steps were recorded, but {error}"))?;
    Ok(verdict(&decisions))
}

fn status(ledger: &Ledger, format: Format) -> Result<ExitCode, String> {
    let (history, outcome) = verified(ledger)?;
    print(match format {
        Format::Json => report::status_json(&history, &outcome),
        Format::Text => report::status_text(&ledger.path, &history, &outcome),
    })
}

fn explain(revision: usize, ledger: &Ledger, format: Format) -> Result<ExitCode, String> {
    let (history, _) = verified(ledger)?;
    let file = &ledger.path;
    let entry = history.entries.get(revision - 1).ok_or(format!(
        "{}: no revision {revision}, the last is {}",
        file.display(),
        history.entries.len()
    ))?;
    print(match format {
        Format::Json => report::entry_json(revision, entry),
        Format::Text => report::entry_text(revision, file, entry),
    })
}

fn export(ledger: &Ledger, out: &Path) -> Result<ExitCode, String> {
    let (history, _) = verified(ledger)?;
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out);
    let bundle = named(out, created.map_err(|e| e.to_string()))?;
    let mut writer = BufWriter::new(bundle);
    let written = serde_json::to_writer(&mut writer, &history)
        .map_err(|e| e.to_string())
        .and_then(|()| writer.flush().map_err(|e| e.to_string()));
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
    .map_err(|error| format!("the bundle was written, but {error}"))
}

fn replay(bundle: &Path, head: &str) -> Result<ExitCode, String> {
    let file = named(bundle, File::open(bundle).map_err(|e| e.to_string()))?;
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
