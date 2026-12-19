use super::DEFAULT_PLAN;
use piecemeal::ledger::Ledger;
use std::ffi::OsString;
use std::path::PathBuf;

pub(super) const HELP: &str = "Piecemeal · Offline information-flow checks

  init [--example release]          Create plan.yaml in the current directory
  doctor                            Check the installed kernel and protocol
  check [PLAN] [--ledger FILE]      Preview changes without recording them
  record [PLAN] --ledger FILE [--create]
                                    Decide changes and record every decision
  status --ledger FILE              Show the grants in force and the exposed nodes
  explain REVISION --ledger FILE    Show one recorded decision
  audit export --ledger FILE --out FILE
                                    Write the recorded history and print its head
  audit replay FILE --expected-head HEAD
                                    Verify an exported history against that head

Read plan.yaml by default or use - for stdin.
Add --json to check, record, status or explain for a single JSON result.
A plan lists every node it uses under sources, sinks or nodes.
Each edge points from source to recipient. A removal counts once it is confirmed.
Without a ledger a plan starts with no grants. With one it continues the record.
Rejected steps change nothing. No live permissions are modified.
A ledger is replayed through the kernel every time it is opened. With
--expected-head HEAD a command stops unless the ledger still has that head.
Exit 0 means approved or verified, 1 a rejected step or a failed audit replay,
2 an error. A ledger that no longer replays is an error.";

const UNKNOWN: &str = "Unknown arguments. Run piecemeal --help.";
const VALUED: [&str; 4] = ["--ledger", "--out", "--expected-head", "--example"];

#[derive(Debug, PartialEq)]
pub(super) enum Command {
    Init(Template),
    Doctor,
    Check {
        plan: PathBuf,
        ledger: Option<Ledger>,
        format: Format,
    },
    Record {
        plan: PathBuf,
        ledger: Ledger,
        create: bool,
        format: Format,
    },
    Status {
        ledger: Ledger,
        format: Format,
    },
    Explain {
        revision: usize,
        ledger: Ledger,
        format: Format,
    },
    Export {
        ledger: Ledger,
        out: PathBuf,
    },
    Replay {
        bundle: PathBuf,
        head: String,
    },
    Help,
    Version,
}

#[derive(Debug, PartialEq)]
pub(super) enum Template {
    Starter,
    Release,
}

#[derive(Debug, PartialEq)]
pub(super) enum Format {
    Text,
    Json,
}

struct Arguments {
    words: Vec<OsString>,
    options: Vec<(&'static str, OsString)>,
    json: bool,
    create: bool,
}

impl Arguments {
    fn read(mut args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut read = Self {
            words: Vec::new(),
            options: Vec::new(),
            json: false,
            create: false,
        };
        while let Some(arg) = args.next() {
            if let Some(name) = VALUED.into_iter().find(|name| arg == *name) {
                let value = args
                    .next()
                    .filter(|value| !value.as_encoded_bytes().starts_with(b"--"))
                    .ok_or(format!("{name} needs a value"))?;
                if read.options.iter().any(|(given, _)| *given == name) {
                    return Err(format!("{name} was given twice"));
                }
                read.options.push((name, value));
            } else if arg == "--json" && !read.json {
                read.json = true;
            } else if arg == "--create" && !read.create {
                read.create = true;
            } else if arg == "-" || !arg.as_encoded_bytes().starts_with(b"-") {
                read.words.push(arg);
            } else {
                return Err(UNKNOWN.into());
            }
        }
        read.words.reverse();
        Ok(read)
    }

    fn word(&mut self) -> Option<OsString> {
        self.words.pop()
    }

    fn option(&mut self, name: &str) -> Option<OsString> {
        let index = self.options.iter().position(|(given, _)| *given == name)?;
        Some(self.options.remove(index).1)
    }

    fn required(&mut self, name: &str) -> Result<PathBuf, String> {
        self.option(name)
            .map(PathBuf::from)
            .ok_or(format!("{name} FILE is required"))
    }

    fn head(&mut self) -> Result<Option<String>, String> {
        match self.option("--expected-head") {
            None => Ok(None),
            Some(head) => head.into_string().map(Some).map_err(|_| UNKNOWN.into()),
        }
    }

    fn ledger(&mut self) -> Result<Option<Ledger>, String> {
        match self.option("--ledger") {
            None => Ok(None),
            Some(file) => Ok(Some(Ledger {
                path: file.into(),
                head: self.head()?,
            })),
        }
    }

    fn required_ledger(&mut self) -> Result<Ledger, String> {
        self.ledger()?.ok_or("--ledger FILE is required".into())
    }

    fn plan(&mut self) -> PathBuf {
        self.word()
            .map_or_else(|| DEFAULT_PLAN.into(), PathBuf::from)
    }

    fn format(&mut self) -> Format {
        if std::mem::take(&mut self.json) {
            Format::Json
        } else {
            Format::Text
        }
    }
}

impl Command {
    pub(super) fn parse(args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let args: Vec<_> = args.collect();
        match args.as_slice() {
            [] => return Ok(Self::Help),
            [flag] if flag == "--help" || flag == "-h" => return Ok(Self::Help),
            [flag] if flag == "--version" => return Ok(Self::Version),
            _ => {}
        }
        let mut given = Arguments::read(args.into_iter())?;
        let command = given.word().ok_or(UNKNOWN)?;
        let parsed = match command.to_str() {
            Some("init") => match given.option("--example") {
                None => Self::Init(Template::Starter),
                Some(name) if name == "release" => Self::Init(Template::Release),
                Some(_) => return Err(UNKNOWN.into()),
            },
            Some("doctor") => Self::Doctor,
            Some("check") => Self::Check {
                plan: given.plan(),
                ledger: given.ledger()?,
                format: given.format(),
            },
            Some("record") => {
                let ledger = given.required_ledger()?;
                let create = std::mem::take(&mut given.create);
                if create && ledger.head.is_some() {
                    return Err("--create starts a ledger, which has no head yet".into());
                }
                Self::Record {
                    plan: given.plan(),
                    ledger,
                    create,
                    format: given.format(),
                }
            }
            Some("status") => Self::Status {
                ledger: given.required_ledger()?,
                format: given.format(),
            },
            Some("explain") => Self::Explain {
                revision: given
                    .word()
                    .as_ref()
                    .and_then(|word| word.to_str())
                    .filter(|word| !word.starts_with(['0', '+']))
                    .and_then(|word| word.parse().ok())
                    .ok_or("explain needs a revision, counted from 1")?,
                ledger: given.required_ledger()?,
                format: given.format(),
            },
            Some("audit") => match given.word().as_ref().and_then(|word| word.to_str()) {
                Some("export") => Self::Export {
                    ledger: given.required_ledger()?,
                    out: given.required("--out")?,
                },
                Some("replay") => Self::Replay {
                    bundle: given
                        .word()
                        .map(PathBuf::from)
                        .ok_or("replay needs a FILE")?,
                    head: given.head()?.ok_or("replay needs --expected-head HEAD")?,
                },
                _ => return Err(UNKNOWN.into()),
            },
            _ => return Err(UNKNOWN.into()),
        };
        if given.words.is_empty() && given.options.is_empty() && !given.json && !given.create {
            Ok(parsed)
        } else {
            Err(UNKNOWN.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Format, Ledger, Template};
    use std::ffi::OsString;

    fn parse(line: &str) -> Result<Command, String> {
        Command::parse(line.split_whitespace().map(OsString::from))
    }

    fn target(head: Option<&str>) -> Ledger {
        Ledger {
            path: "f".into(),
            head: head.map(Into::into),
        }
    }

    #[test]
    fn commands_take_their_options_in_any_order() {
        let check = |plan: &str, ledger: Option<Ledger>, format| Command::Check {
            plan: plan.into(),
            ledger,
            format,
        };
        let record = |create, head| Command::Record {
            plan: "p.yaml".into(),
            ledger: target(head),
            create,
            format: Format::Json,
        };
        for (line, expected) in [
            ("", Command::Help),
            ("-h", Command::Help),
            ("--version", Command::Version),
            ("doctor", Command::Doctor),
            ("init", Command::Init(Template::Starter)),
            ("init --example release", Command::Init(Template::Release)),
            ("check", check("plan.yaml", None, Format::Text)),
            ("check --json -", check("-", None, Format::Json)),
            (
                "check --ledger f p.yaml",
                check("p.yaml", Some(target(None)), Format::Text),
            ),
            (
                "check --expected-head abc --ledger f",
                check("plan.yaml", Some(target(Some("abc"))), Format::Text),
            ),
            ("record p.yaml --json --ledger f", record(false, None)),
            (
                "record --create --ledger f p.yaml --json",
                record(true, None),
            ),
            (
                "record p.yaml --ledger f --json --expected-head abc",
                record(false, Some("abc")),
            ),
            (
                "status --ledger f",
                Command::Status {
                    ledger: target(None),
                    format: Format::Text,
                },
            ),
            (
                "explain --ledger f 12",
                Command::Explain {
                    revision: 12,
                    ledger: target(None),
                    format: Format::Text,
                },
            ),
            (
                "audit export --out o --ledger f --expected-head abc",
                Command::Export {
                    ledger: target(Some("abc")),
                    out: "o".into(),
                },
            ),
            (
                "audit replay b --expected-head abc",
                Command::Replay {
                    bundle: "b".into(),
                    head: "abc".into(),
                },
            ),
        ] {
            assert_eq!(parse(line), Ok(expected), "{line}");
        }
    }

    #[test]
    fn anything_a_command_does_not_take_is_refused() {
        for line in [
            "unknown",
            "--help extra",
            "check a b",
            "check --json --json",
            "check --unknown",
            "check -x",
            "check --out o",
            "check --create",
            "check --expected-head abc",
            "doctor --json",
            "doctor --ledger f",
            "init --example other",
            "init --json",
            "record",
            "record p.yaml",
            "record --create",
            "record --ledger f --create --create",
            "record --ledger f --create --expected-head abc",
            "record --ledger f --expected-head",
            "record --ledger f --expected-head --create",
            "record --ledger f --expected-head a --expected-head b",
            "check --ledger f --create",
            "explain 1 --ledger f --create",
            "audit export --ledger f --out o --create",
            "status",
            "status --ledger",
            "status --ledger a --ledger b",
            "status --ledger f extra",
            "status --ledger f --create",
            "explain --ledger f",
            "explain 0 --ledger f",
            "explain +2 --ledger f",
            "explain 02 --ledger f",
            "explain two --ledger f",
            "explain 99999999999999999999999 --ledger f",
            "audit",
            "audit other",
            "audit export --ledger f",
            "audit export --ledger f --out o --json",
            "audit replay b",
            "audit replay --expected-head abc",
            "audit replay b --expected-head abc --ledger f",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
    }
}
