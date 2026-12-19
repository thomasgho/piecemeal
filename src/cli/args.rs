use super::DEFAULT_PLAN;
use std::ffi::OsString;
use std::path::PathBuf;

pub(super) const HELP: &str = "Piecemeal · Offline information-flow checks

  init [--example release]   Create plan.yaml in the current directory
  doctor                     Check the installed kernel and protocol
  check [PLAN] [--json]      Preview a history of grants and confirmed removals

Read plan.yaml by default or use - for stdin.
Plans start with no grants. Each edge points from source to recipient.
Rejected steps leave the fleet unchanged. No live permissions are modified.
Check exits 0 for approval, 1 for any rejection, or 2 for an error.";

pub(super) enum Command {
    Init(Template),
    Doctor,
    Check { path: PathBuf, format: Format },
    Help,
    Version,
}

pub(super) enum Template {
    Starter,
    Release,
}

pub(super) enum Format {
    Text,
    Json,
}

impl Command {
    pub(super) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let Some(command) = args.next() else {
            return Ok(Self::Help);
        };
        if command == "check" {
            return Self::check(args);
        }
        let rest: Vec<_> = args.collect();
        match (command.to_str(), rest.as_slice()) {
            (Some("init"), []) => Ok(Self::Init(Template::Starter)),
            (Some("init"), [flag, name]) if flag == "--example" && name == "release" => {
                Ok(Self::Init(Template::Release))
            }
            (Some("doctor"), []) => Ok(Self::Doctor),
            (Some("--version"), []) => Ok(Self::Version),
            (Some("--help" | "-h"), []) => Ok(Self::Help),
            _ => Err("Unknown arguments. Run piecemeal --help.".into()),
        }
    }

    fn check(args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut path = None;
        let mut format = Format::Text;
        for arg in args {
            if arg == "--json" && matches!(format, Format::Text) {
                format = Format::Json;
            } else if path.is_none() && (arg == "-" || !arg.as_encoded_bytes().starts_with(b"-")) {
                path = Some(PathBuf::from(arg));
            } else {
                return Err("Usage: piecemeal check [PLAN] [--json]".into());
            }
        }
        Ok(Self::Check {
            path: path.unwrap_or_else(|| DEFAULT_PLAN.into()),
            format,
        })
    }
}
