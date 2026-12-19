mod args;
mod report;

use args::{Command, Format, Template};
use piecemeal::{Decision, Kernel, PROTOCOL, Plan};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

const DEFAULT_PLAN: &str = "plan.yaml";

pub fn run(args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    match Command::parse(args)? {
        Command::Check { path, format } => return check(&path, format),
        Command::Doctor => {
            if let Err(error) = doctor() {
                eprintln!("Kernel check failed: {error}");
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Init(template) => init(template)?,
        Command::Version => println!("piecemeal {}", env!("CARGO_PKG_VERSION")),
        Command::Help => println!("{}", args::HELP),
    }
    Ok(ExitCode::SUCCESS)
}

fn doctor() -> Result<(), String> {
    let kernel = Kernel::bundled()?;
    let path = kernel.probe()?;
    println!("Kernel OK  {PROTOCOL}  {}", path.display());
    Ok(())
}

fn init(template: Template) -> Result<(), String> {
    let contents = match template {
        Template::Starter => {
            "version: 1\nsources: [private]\nsinks: [public]\nsteps:\n  - add: [[private, worker]]\n"
        }
        Template::Release => include_str!("../examples/release/plan.yaml"),
    };
    let mut file = File::create_new(DEFAULT_PLAN).map_err(|e| format!("{DEFAULT_PLAN}: {e}"))?;
    file.write_all(contents.as_bytes())
        .map_err(|e| e.to_string())?;
    println!("Created {DEFAULT_PLAN}. Run piecemeal check.");
    if matches!(template, Template::Release) {
        println!("The last step demonstrates a rejected publication (exit 1).");
    }
    Ok(())
}

fn check(path: &Path, format: Format) -> Result<ExitCode, String> {
    let plan = if path == Path::new("-") {
        Plan::read(io::stdin().lock())
    } else {
        File::open(path)
            .map_err(|e| e.to_string())
            .and_then(Plan::read)
    }
    .map_err(|error| format!("{}: {error}", path.display()))?;

    let decisions = Kernel::bundled()?.check(&plan)?;
    match format {
        Format::Text => report::text(path, &decisions),
        Format::Json => report::json(&decisions),
    }
    if decisions
        .iter()
        .any(|d| matches!(d, Decision::Reject { .. }))
    {
        Ok(ExitCode::FAILURE)
    } else {
        Ok(ExitCode::SUCCESS)
    }
}
