use super::{DEFAULT_CATALOG, DEFAULT_PLAN, LEDGER, REBASED};
use piecemeal::Presence;
use piecemeal::error::{self, Error, Result};
use piecemeal::ledger::Ledger;
use piecemeal::openshell::Mode;
use std::ffi::OsString;
use std::path::PathBuf;

pub(super) const HELP: &str = "Piecemeal · Information-flow checks for a fleet of agents' sandboxes

  init [--example release]          Create plan.yaml, or the release example's files
  doctor                            Check the installed kernel and protocol
  check [PLAN] [--ledger FILE]      Preview changes without recording them
  record [PLAN] --ledger FILE [--create]
                                    Decide changes and record every decision
  check|record --sandbox NAME --policy FILE [--catalog FILE] ...
                                    Decide what a new OpenShell policy lets a sandbox reach
  check|record --new-sandbox NAME --policy FILE [--catalog FILE] ...
                                    The same for a sandbox the ledger has not seen
  status --ledger FILE              Show the grants in force and the exposed nodes
  explain REVISION --ledger FILE    Show one recorded decision
  audit export --ledger FILE --out FILE
                                    Write the recorded history and print its head
  audit replay FILE --expected-head HEAD
                                    Verify an exported history against that head
  rebase --ledger FILE --catalog FILE --out FILE
  rebase --state DIR --catalog FILE Decide a ledger's history again under another catalog
  serve --state DIR [--create] [--enforce] [--config FILE] [--trace FILE]
                                    Decide an OpenShell gateway's operations as it asks
  prune --state DIR --gateway NAME [--config FILE]
                                    End the grants of sandboxes the gateway has no longer
  export prepare STORE --from REPO --at COMMIT --path PATH --state DIR
                                    Copy a file of a store at a commit, for review
  export inspect EXPORT --state DIR Show an export's files and its digest
  declassify EXPORT --digest DIGEST --to SINK --reason TEXT --state DIR
                                    Release a reviewed export for one sink

Read plan.yaml by default or use - for stdin.
Add --json to check, record, status or explain for a single JSON result.
A plan lists every node it uses under sources, sinks or nodes.
Each edge points from source to recipient. A removal counts once it is confirmed.
Without a ledger a plan starts with no grants. With one it continues the record.
A policy is read against the catalog, piecemeal.yaml by default, which says what
each destination is. Its grants are added to those in force. A ledger keeps to
the catalog it was started with.
Rejected steps change nothing. No live permissions are modified.
A ledger is replayed through the kernel every time it is opened. With
--expected-head HEAD a command stops unless the ledger still has that head.
rebase writes a new ledger if the catalog would have approved everything that
was approved, and says which revision it would have refused if not. With --state
it replaces the ledger serve keeps there, while serve is stopped, and keeps the
old one beside it.
serve answers a gateway as an interceptor, on a socket in DIR, and keeps its
ledger there. The first time it is run with --create, and never again: without
its ledger what the fleet may know is lost. It reads the catalog, piecemeal.yaml by default. Without --enforce
it allows every operation and logs what it would have refused. What it records
then knows less than the fleet does, so a state directory keeps to the way it
was first served, with --enforce or without. With --trace each operation it was
asked about is appended to FILE with its answer.
prune asks the gateway, by the name openshell has it registered under, which
sandboxes there are, once it has made sure that the gateway asks the serve that
keeps DIR. A gateway does not say when the deletion of a running sandbox is done.
An export holds one file of a store's repository at a full commit id, and a
manifest whose digest names exactly those bytes. declassify takes that digest
again, records who released the export for which sink and why, and puts its
files where the catalog says releases for that sink are served. It sends nothing.
A sandbox that reads what was released for a sink may send to that sink only.
Only the owner of the state directory may release.
Exit 0 means approved or verified, 1 a rejected step or a failed audit replay,
2 an error, 3 a policy that reaches something the catalog cannot classify.
A ledger that no longer replays is an error.";

const UNKNOWN: &str = "Unknown arguments. Run piecemeal --help.";
const VALUED: [&str; 18] = [
    "--gateway",
    "--ledger",
    "--out",
    "--expected-head",
    "--example",
    "--sandbox",
    "--new-sandbox",
    "--policy",
    "--catalog",
    "--config",
    "--state",
    "--trace",
    "--from",
    "--at",
    "--path",
    "--digest",
    "--to",
    "--reason",
];

#[derive(Debug, PartialEq)]
pub(super) enum Command {
    Init(Template),
    Doctor,
    Check {
        input: Input,
        ledger: Option<Ledger>,
        format: Format,
    },
    Record {
        input: Input,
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
    Rebase {
        ledger: Ledger,
        catalog: PathBuf,
        out: PathBuf,
        /// The state directory whose ledger the new one replaces, if any.
        state: Option<PathBuf>,
    },
    Serve {
        config: PathBuf,
        state: PathBuf,
        mode: Mode,
        create: bool,
        trace: Option<PathBuf>,
    },
    Prune {
        state: PathBuf,
        config: PathBuf,
        gateway: String,
    },
    ExportPrepare {
        state: PathBuf,
        config: PathBuf,
        store: String,
        from: String,
        commit: String,
        path: String,
    },
    ExportInspect {
        state: PathBuf,
        id: String,
    },
    Declassify {
        state: PathBuf,
        config: PathBuf,
        id: String,
        digest: String,
        sink: String,
        reason: String,
    },
    Help,
    Version,
}

/// The changes to decide: a plan of edges, or a policy to turn into one.
#[derive(Debug, PartialEq)]
pub(super) enum Input {
    Plan(PathBuf),
    Policy {
        sandbox: String,
        presence: Presence,
        policy: PathBuf,
        catalog: PathBuf,
    },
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
    enforce: bool,
}

impl Arguments {
    fn read(mut args: impl Iterator<Item = OsString>) -> Result<Self> {
        let mut read = Self {
            words: Vec::new(),
            options: Vec::new(),
            json: false,
            create: false,
            enforce: false,
        };
        while let Some(arg) = args.next() {
            if let Some(name) = VALUED.into_iter().find(|name| arg == *name) {
                let value = args
                    .next()
                    .filter(|value| !value.as_encoded_bytes().starts_with(b"--"))
                    .ok_or_else(|| Error::invalid(format!("{name} needs a value")))?;
                if read.options.iter().any(|(given, _)| *given == name) {
                    return error::invalid(format!("{name} was given twice"));
                }
                read.options.push((name, value));
            } else if arg == "--json" && !read.json {
                read.json = true;
            } else if arg == "--create" && !read.create {
                read.create = true;
            } else if arg == "--enforce" && !read.enforce {
                read.enforce = true;
            } else if arg == "-" || !arg.as_encoded_bytes().starts_with(b"-") {
                read.words.push(arg);
            } else {
                return error::invalid(UNKNOWN);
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

    fn required(&mut self, name: &str) -> Result<PathBuf> {
        self.option(name)
            .map(PathBuf::from)
            .ok_or_else(|| Error::invalid(format!("{name} FILE is required")))
    }

    /// An option whose value is text and not a file.
    fn text(&mut self, name: &str) -> Result<String> {
        let given = self.option(name).and_then(|value| value.into_string().ok());
        given.ok_or_else(|| Error::invalid(format!("{name} is required")))
    }

    /// The next word, which names something.
    fn name(&mut self, what: &str) -> Result<String> {
        let given = self.word().and_then(|word| word.into_string().ok());
        given.ok_or_else(|| Error::invalid(format!("{what} is required")))
    }

    fn config(&mut self) -> PathBuf {
        (self.option("--config")).map_or_else(|| DEFAULT_CATALOG.into(), PathBuf::from)
    }

    fn head(&mut self) -> Result<Option<String>> {
        match self.option("--expected-head") {
            None => Ok(None),
            Some(head) => head
                .into_string()
                .map(Some)
                .map_err(|_| Error::invalid(UNKNOWN)),
        }
    }

    fn ledger(&mut self) -> Result<Option<Ledger>> {
        match self.option("--ledger") {
            None => Ok(None),
            Some(file) => Ok(Some(Ledger {
                path: file.into(),
                head: self.head()?,
            })),
        }
    }

    fn required_ledger(&mut self) -> Result<Ledger> {
        self.ledger()?
            .ok_or_else(|| Error::invalid("--ledger FILE is required"))
    }

    fn input(&mut self) -> Result<Input> {
        let known = self.option("--sandbox");
        let fresh = self.option("--new-sandbox");
        let policy = self.option("--policy");
        let catalog = self.option("--catalog");
        let sandbox = match (known, fresh) {
            (None, None) => None,
            (Some(name), None) => Some((name, Presence::Known)),
            (None, Some(name)) => Some((name, Presence::New)),
            (Some(_), Some(_)) => {
                return error::invalid("give --sandbox or --new-sandbox, not both");
            }
        };
        match (sandbox, policy) {
            (None, None) if catalog.is_none() => Ok(Input::Plan(
                self.word()
                    .map_or_else(|| DEFAULT_PLAN.into(), PathBuf::from),
            )),
            (Some((sandbox, presence)), Some(policy)) => Ok(Input::Policy {
                sandbox: sandbox.into_string().map_err(|_| Error::invalid(UNKNOWN))?,
                presence,
                policy: policy.into(),
                catalog: catalog.map_or_else(|| DEFAULT_CATALOG.into(), PathBuf::from),
            }),
            _ => error::invalid("a sandbox and --policy FILE go together"),
        }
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
    pub(super) fn parse(args: impl Iterator<Item = OsString>) -> Result<Self> {
        let args: Vec<_> = args.collect();
        match args.as_slice() {
            [] => return Ok(Self::Help),
            [flag] if flag == "--help" || flag == "-h" => return Ok(Self::Help),
            [flag] if flag == "--version" => return Ok(Self::Version),
            _ => {}
        }
        let mut given = Arguments::read(args.into_iter())?;
        let command = given.word().ok_or_else(|| Error::invalid(UNKNOWN))?;
        let parsed = match command.to_str() {
            Some("init") => match given.option("--example") {
                None => Self::Init(Template::Starter),
                Some(name) if name == "release" => Self::Init(Template::Release),
                Some(_) => return error::invalid(UNKNOWN),
            },
            Some("doctor") => Self::Doctor,
            Some("check") => Self::Check {
                input: given.input()?,
                ledger: given.ledger()?,
                format: given.format(),
            },
            Some("record") => {
                let ledger = given.required_ledger()?;
                let create = std::mem::take(&mut given.create);
                if create && ledger.head.is_some() {
                    return error::invalid("--create starts a ledger, which has no head yet");
                }
                Self::Record {
                    input: given.input()?,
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
                    .ok_or_else(|| Error::invalid("explain needs a revision, counted from 1"))?,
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
                        .ok_or_else(|| Error::invalid("replay needs a FILE"))?,
                    head: given
                        .head()?
                        .ok_or_else(|| Error::invalid("replay needs --expected-head HEAD"))?,
                },
                _ => return error::invalid(UNKNOWN),
            },
            Some("rebase") => match given.option("--state").map(PathBuf::from) {
                Some(state) => Self::Rebase {
                    ledger: Ledger {
                        path: state.join(LEDGER),
                        head: given.head()?,
                    },
                    catalog: given.required("--catalog")?,
                    out: state.join(REBASED),
                    state: Some(state),
                },
                None => Self::Rebase {
                    ledger: given.required_ledger()?,
                    catalog: given.required("--catalog")?,
                    out: given.required("--out")?,
                    state: None,
                },
            },
            Some("export") => match given.word().as_ref().and_then(|word| word.to_str()) {
                Some("prepare") => Self::ExportPrepare {
                    store: given.name("a store")?,
                    state: given.required("--state")?,
                    config: given.config(),
                    from: given.text("--from")?,
                    commit: given.text("--at")?,
                    path: given.text("--path")?,
                },
                Some("inspect") => Self::ExportInspect {
                    id: given.name("an export")?,
                    state: given.required("--state")?,
                },
                _ => return error::invalid(UNKNOWN),
            },
            Some("declassify") => Self::Declassify {
                id: given.name("an export")?,
                state: given.required("--state")?,
                config: given.config(),
                digest: given.text("--digest")?,
                sink: given.text("--to")?,
                reason: given.text("--reason")?,
            },
            Some("prune") => Self::Prune {
                state: given.required("--state")?,
                config: given.config(),
                gateway: given.text("--gateway")?,
            },
            Some("serve") => Self::Serve {
                config: given
                    .option("--config")
                    .map_or_else(|| DEFAULT_CATALOG.into(), PathBuf::from),
                state: given.required("--state")?,
                mode: match std::mem::take(&mut given.enforce) {
                    true => Mode::Enforcing,
                    false => Mode::Advisory,
                },
                create: std::mem::take(&mut given.create),
                trace: given.option("--trace").map(PathBuf::from),
            },
            _ => return error::invalid(UNKNOWN),
        };
        let flagged = given.json || given.create || given.enforce;
        if given.words.is_empty() && given.options.is_empty() && !flagged {
            Ok(parsed)
        } else {
            error::invalid(UNKNOWN)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Format, Input, Ledger, Mode, Presence, Template};
    use std::ffi::OsString;

    fn parse(line: &str) -> super::Result<Command> {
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
            input: Input::Plan(plan.into()),
            ledger,
            format,
        };
        let record = |create, head| Command::Record {
            input: Input::Plan("p.yaml".into()),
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
            (
                "check --policy w.yaml --new-sandbox writer",
                Command::Check {
                    input: Input::Policy {
                        sandbox: "writer".into(),
                        presence: Presence::New,
                        policy: "w.yaml".into(),
                        catalog: "piecemeal.yaml".into(),
                    },
                    ledger: None,
                    format: Format::Text,
                },
            ),
            (
                "record --sandbox writer --catalog c.yaml --ledger f --policy w.yaml --json",
                Command::Record {
                    input: Input::Policy {
                        sandbox: "writer".into(),
                        presence: Presence::Known,
                        policy: "w.yaml".into(),
                        catalog: "c.yaml".into(),
                    },
                    ledger: target(None),
                    create: false,
                    format: Format::Json,
                },
            ),
            (
                "rebase --out n --ledger f --catalog c.yaml",
                Command::Rebase {
                    ledger: target(None),
                    catalog: "c.yaml".into(),
                    out: "n".into(),
                    state: None,
                },
            ),
            (
                "rebase --catalog c.yaml --state s",
                Command::Rebase {
                    ledger: Ledger {
                        path: "s/ledger.sqlite".into(),
                        head: None,
                    },
                    catalog: "c.yaml".into(),
                    out: "s/ledger.sqlite.rebased".into(),
                    state: Some("s".into()),
                },
            ),
            (
                "export prepare docs --from r --at c0 --path a/b.md --state s",
                Command::ExportPrepare {
                    state: "s".into(),
                    config: "piecemeal.yaml".into(),
                    store: "docs".into(),
                    from: "r".into(),
                    commit: "c0".into(),
                    path: "a/b.md".into(),
                },
            ),
            (
                "export inspect exp_1 --state s",
                Command::ExportInspect {
                    state: "s".into(),
                    id: "exp_1".into(),
                },
            ),
            (
                "declassify exp_1 --state s --to out --digest d --reason why --config c.yaml",
                Command::Declassify {
                    state: "s".into(),
                    config: "c.yaml".into(),
                    id: "exp_1".into(),
                    digest: "d".into(),
                    sink: "out".into(),
                    reason: "why".into(),
                },
            ),
            (
                "prune --state s --config c.yaml --gateway g",
                Command::Prune {
                    state: "s".into(),
                    config: "c.yaml".into(),
                    gateway: "g".into(),
                },
            ),
            (
                "serve --state s",
                Command::Serve {
                    config: "piecemeal.yaml".into(),
                    state: "s".into(),
                    mode: Mode::Advisory,
                    create: false,
                    trace: None,
                },
            ),
            (
                "serve --create --enforce --config c.yaml --state s --trace t",
                Command::Serve {
                    config: "c.yaml".into(),
                    state: "s".into(),
                    mode: Mode::Enforcing,
                    create: true,
                    trace: Some("t".into()),
                },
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
            "check --sandbox writer",
            "serve",
            "rebase --ledger f --out n",
            "rebase --ledger f --catalog c.yaml",
            "rebase --state s --catalog c.yaml --out n",
            "rebase --state s --catalog c.yaml --ledger f",
            "export",
            "export prepare docs --at c0 --path a --state s",
            "export prepare --from r --at c0 --path a --state s",
            "export inspect --state s",
            "export inspect exp_1 --state s --json",
            "declassify exp_1 --state s --to out --digest d",
            "declassify exp_1 --state s --to out --digest d --reason why --ledger f",
            "serve --state s --json",
            "serve --state s --ledger f",
            "check --enforce",
            "check --sandbox writer --new-sandbox writer --policy w.yaml",
            "check --policy w.yaml",
            "check --catalog c.yaml",
            "check p.yaml --sandbox writer --policy w.yaml",
            "status --ledger f --sandbox writer --policy w.yaml",
            "check --sandbox writer --policy w.yaml --policy x.yaml",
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
