use super::state::StateDirectory;
use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use piecemeal::ExpectedNode;
use piecemeal::ledger::LedgerFile;
use std::path::PathBuf;

const ABOUT: &str =
    "Decides whether a change to what agents' sandboxes may reach lets a secret out";
const EXIT_CODES: &str = "Exit codes:
  0  approved or verified
  1  a rejected step, a history that does not verify, or a failed doctor
  2  an error
  3  unresolved: the catalog cannot say what a policy reaches";

#[derive(Debug, Parser)]
#[command(name = "piecemeal", version, about = ABOUT, after_help = EXIT_CODES)]
pub(super) struct Cli {
    #[command(subcommand)]
    pub(super) command: Command,
}

#[derive(Debug, Subcommand)]
pub(super) enum Command {
    /// Create plan.yaml, or the files of an example
    Init {
        #[arg(long, value_enum)]
        example: Option<Example>,
    },
    /// Check that the installed kernel works
    Doctor,
    /// Decide changes without recording them
    ///
    /// Without a ledger, a plan starts from a fleet with no grants. With one it is decided on
    /// top of what the ledger holds. What providers would add to a policy is not counted here.
    Check {
        #[command(flatten)]
        input: InputArgs,
        #[command(flatten)]
        ledger: LedgerArgs,
        /// Print one line of JSON
        #[arg(long)]
        json: bool,
    },
    /// Decide changes and record every decision in a ledger of your own
    ///
    /// This is for trying things out. It changes no live permission, and the ledger of a
    /// served gateway is recorded by serve alone.
    Record {
        #[command(flatten)]
        input: InputArgs,
        #[arg(long, value_name = "FILE")]
        ledger: PathBuf,
        /// Start a new ledger
        #[arg(long, conflicts_with = "expected_head")]
        create: bool,
        /// Stop unless the ledger has this head
        #[arg(long, value_name = "HEAD")]
        expected_head: Option<String>,
        /// Print one line of JSON
        #[arg(long)]
        json: bool,
    },
    /// Show the grants in force and what a secret could have reached
    Status {
        #[command(flatten)]
        ledger: RequiredLedgerArgs,
        /// Print one line of JSON
        #[arg(long)]
        json: bool,
    },
    /// Show one recorded decision, and where each step of a refused route came from
    Explain {
        /// Counted from 1
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        revision: u32,
        #[command(flatten)]
        ledger: RequiredLedgerArgs,
        /// Print one line of JSON
        #[arg(long)]
        json: bool,
    },
    /// Save a ledger's history to a file, or verify such a file without the ledger
    #[command(subcommand)]
    Audit(AuditCommand),
    /// Decide a ledger's history again under another catalog
    ///
    /// The result is a new ledger. It is written only if the catalog would have approved
    /// everything that was approved, and takes no place for clean that may hold a secret. With
    /// --state it replaces the ledger of a gateway, which must not be served meanwhile. The
    /// old one is kept beside it.
    #[command(group = ArgGroup::new("from").args(["ledger", "state"]).required(true))]
    Rebase {
        #[arg(long, value_name = "FILE", requires = "out")]
        ledger: Option<PathBuf>,
        /// The directory of a served gateway
        #[arg(long, value_name = "DIR", conflicts_with = "out")]
        state: Option<PathBuf>,
        #[arg(long, value_name = "FILE")]
        catalog: PathBuf,
        /// Where to write the new ledger
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// Stop unless the ledger has this head
        #[arg(long, value_name = "HEAD")]
        expected_head: Option<String>,
    },
    /// Decide an OpenShell gateway's operations as it asks, on a socket in DIR
    ///
    /// The gateway has to run as the same user, with what gateway-config prints in its
    /// configuration. Without --enforce every operation is allowed, and what would have been
    /// refused is only logged. The ledger then holds less than the sandboxes can reach, so a
    /// ledger that was started one way cannot go on the other.
    ///
    /// A refusal begins with PM001 if a secret could reach a sink, or with PM002 if it cannot
    /// be told what the operation would do.
    Serve {
        #[command(flatten)]
        served: ServedArgs,
        /// Start the ledger. Only the first time, and only for a fleet whose sandboxes and
        /// stores are new: what older ones hold is not known
        #[arg(long, conflicts_with = "expected_head")]
        create: bool,
        /// Refuse what is unsafe or cannot be decided
        #[arg(long)]
        enforce: bool,
        /// Stop unless the ledger has the head that was printed when it was last served
        #[arg(long, value_name = "HEAD")]
        expected_head: Option<String>,
        /// Add every operation and its answer to a file, as lines of JSON
        #[arg(long, value_name = "FILE")]
        trace: Option<PathBuf>,
    },
    /// Print what to add to the gateway's configuration, so that it asks serve
    GatewayConfig {
        /// The directory that serve is given
        #[arg(long, value_name = "DIR")]
        state: PathBuf,
        /// As given to serve. The gateway then refuses operations while serve is not running
        #[arg(long)]
        enforce: bool,
    },
    /// End the grants of sandboxes the gateway no longer has
    ///
    /// The gateway does not report when a running sandbox is gone, so run this after deleting
    /// some. serve must be running. The sandboxes are listed with openshell, as a platform
    /// administrator.
    Prune {
        #[command(flatten)]
        served: ServedArgs,
        /// The name the gateway is registered under with openshell
        #[arg(long, value_name = "NAME")]
        gateway: String,
    },
    /// Copy a file out of a store, review it, and release it for one sink
    #[command(subcommand)]
    Export(ExportCommand),
}

#[derive(Debug, Subcommand)]
pub(super) enum AuditCommand {
    /// Write the history to a new file and print its head
    Save {
        #[command(flatten)]
        ledger: RequiredLedgerArgs,
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
    },
    /// Check a saved history: that it has this head and that the kernel decides it the same
    Verify {
        file: PathBuf,
        #[arg(long, value_name = "HEAD")]
        expected_head: String,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum ExportCommand {
    /// Copy one file of a store's repository at one commit, for review
    Prepare {
        /// A store in the catalog
        store: String,
        /// The store's repository, as git takes it
        #[arg(long, value_name = "REPOSITORY")]
        from: String,
        /// The commit, by its full object id
        #[arg(long, value_name = "COMMIT")]
        at: String,
        /// The file's path in the repository
        #[arg(long)]
        path: String,
        #[command(flatten)]
        served: ServedArgs,
    },
    /// Show the files of an export and its digest
    Inspect {
        export: String,
        #[arg(long, value_name = "DIR")]
        state: PathBuf,
    },
    /// Release an export that you reviewed, for one sink
    ///
    /// Records who released which bytes and why, and puts the files where the catalog says
    /// releases for the sink are served. Nothing is sent. A sandbox that reads them there may
    /// send to that sink only. Only the owner of DIR may release.
    Release {
        export: String,
        /// The digest of the export, as inspect prints it
        #[arg(long)]
        digest: String,
        /// The sink, by its name in the catalog
        #[arg(long, value_name = "SINK")]
        to: String,
        /// Why, in one line
        #[arg(long)]
        reason: String,
        #[command(flatten)]
        served: ServedArgs,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(super) enum Example {
    Release,
}

/// What to decide: a plan, or a policy for a sandbox.
#[derive(Debug, Args)]
pub(super) struct InputArgs {
    /// A plan, or - for the standard input
    #[arg(default_value = "plan.yaml", conflicts_with = "policy")]
    plan: PathBuf,
    /// An OpenShell policy to decide instead, for --sandbox or --new-sandbox
    #[arg(long, value_name = "FILE", requires = "sandbox_name")]
    policy: Option<PathBuf>,
    /// A sandbox the ledger holds. A served gateway's go by WORKSPACE/NAME
    #[arg(long, value_name = "NAME", group = "sandbox_name", requires = "policy")]
    sandbox: Option<String>,
    /// A sandbox the ledger does not hold yet
    #[arg(long, value_name = "NAME", group = "sandbox_name", requires = "policy")]
    new_sandbox: Option<String>,
    /// What each place is that the policy could reach
    #[arg(long, value_name = "FILE", default_value = "piecemeal.yaml")]
    catalog: PathBuf,
}

#[derive(Debug, PartialEq)]
pub(super) enum Input {
    Plan(PathBuf),
    Policy {
        sandbox: String,
        expected_node: ExpectedNode,
        policy: PathBuf,
        catalog: PathBuf,
    },
}

impl InputArgs {
    pub(super) fn input(self) -> Input {
        let sandbox = match (self.sandbox, self.new_sandbox) {
            (Some(name), _) => Some((name, ExpectedNode::Existing)),
            (None, Some(name)) => Some((name, ExpectedNode::New)),
            (None, None) => None,
        };
        match (sandbox, self.policy) {
            (Some((sandbox, expected_node)), Some(policy)) => Input::Policy {
                sandbox,
                expected_node,
                policy,
                catalog: self.catalog,
            },
            _ => Input::Plan(self.plan),
        }
    }
}

#[derive(Debug, Args)]
pub(super) struct LedgerArgs {
    #[arg(long, value_name = "FILE", group = "any_ledger")]
    ledger: Option<PathBuf>,
    /// The directory of a served gateway, for the ledger in it
    #[arg(long, value_name = "DIR", group = "any_ledger")]
    state: Option<PathBuf>,
    /// Stop unless the ledger has this head
    #[arg(long, value_name = "HEAD", requires = "any_ledger")]
    expected_head: Option<String>,
}

impl LedgerArgs {
    pub(super) fn file(self) -> Option<LedgerFile> {
        let of_state = self.state.map(|state| StateDirectory::ledger_in(&state));
        Some(LedgerFile {
            path: self.ledger.or(of_state)?,
            expected_head: self.expected_head,
        })
    }
}

#[derive(Debug, Args)]
#[command(group = ArgGroup::new("one_ledger").args(["ledger", "state"]).required(true))]
pub(super) struct RequiredLedgerArgs {
    #[arg(long, value_name = "FILE")]
    ledger: Option<PathBuf>,
    /// The directory of a served gateway, for the ledger in it
    #[arg(long, value_name = "DIR")]
    state: Option<PathBuf>,
    /// Stop unless the ledger has this head
    #[arg(long, value_name = "HEAD")]
    expected_head: Option<String>,
}

impl RequiredLedgerArgs {
    pub(super) fn file(self) -> LedgerFile {
        let args = LedgerArgs {
            ledger: self.ledger,
            state: self.state,
            expected_head: self.expected_head,
        };
        args.file().expect("clap requires one of the two")
    }
}

/// The files of a served gateway.
#[derive(Debug, Args)]
pub(super) struct ServedArgs {
    /// The directory that holds the gateway's ledger and exports
    #[arg(long, value_name = "DIR")]
    pub(super) state: PathBuf,
    /// What each place is that a sandbox could reach
    #[arg(long, value_name = "FILE", default_value = "piecemeal.yaml")]
    pub(super) catalog: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::{Cli, Command, Input};
    use clap::{CommandFactory, Parser};
    use piecemeal::ExpectedNode;

    fn parse(line: &str) -> Result<Command, String> {
        let words = std::iter::once("piecemeal").chain(line.split(' '));
        let parsed = Cli::try_parse_from(words);
        parsed
            .map(|cli| cli.command)
            .map_err(|error| error.to_string())
    }

    #[test]
    fn valid_definition() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_input() {
        let input = |line: &str| match parse(line).unwrap() {
            Command::Check { input, .. } | Command::Record { input, .. } => input.input(),
            other => panic!("{other:?}"),
        };
        assert_eq!(input("check"), Input::Plan("plan.yaml".into()));
        assert_eq!(input("record - --ledger l"), Input::Plan("-".into()));
        let policy = |sandbox: &str, expected_node, catalog: &str| Input::Policy {
            sandbox: sandbox.into(),
            expected_node,
            policy: "p".into(),
            catalog: catalog.into(),
        };
        assert_eq!(
            input("check --sandbox a --policy p"),
            policy("a", ExpectedNode::Existing, "piecemeal.yaml")
        );
        assert_eq!(
            input("check --new-sandbox a --policy p --catalog c"),
            policy("a", ExpectedNode::New, "c")
        );
    }

    #[test]
    fn ledger_from_file_or_state() {
        let ledger = |line: &str| match parse(line).unwrap() {
            Command::Check { ledger, .. } => ledger.file().map(|file| file.path),
            Command::Status { ledger, .. } => Some(ledger.file().path),
            other => panic!("{other:?}"),
        };
        assert_eq!(ledger("check"), None);
        assert_eq!(ledger("check --ledger l"), Some("l".into()));
        assert_eq!(ledger("status --state d"), Some("d/ledger.sqlite".into()));
    }

    #[test]
    fn rejects_conflicting_options() {
        for (line, reason) in [
            ("frobnicate", "unrecognized subcommand"),
            ("check --sandbox a", "--policy <FILE>"),
            ("check --policy p", "--sandbox <NAME>|--new-sandbox <NAME>"),
            (
                "check --sandbox a --new-sandbox b --policy p",
                "cannot be used with",
            ),
            ("check plan --sandbox a --policy p", "cannot be used with"),
            ("check --expected-head h", "--ledger <FILE>|--state <DIR>"),
            ("check --ledger l --state d", "cannot be used with"),
            ("status", "--ledger <FILE>|--state <DIR>"),
            (
                "record --ledger l --create --expected-head h",
                "cannot be used with",
            ),
            ("record", "--ledger <FILE>"),
            ("explain 0 --ledger l", "0 is not in 1.."),
            ("rebase --catalog c", "--ledger <FILE>|--state <DIR>"),
            ("rebase --ledger l --catalog c", "--out <FILE>"),
            (
                "rebase --state d --out o --catalog c",
                "cannot be used with",
            ),
            (
                "serve --state d --config c",
                "unexpected argument '--config'",
            ),
            (
                "serve --state d --create --expected-head h",
                "cannot be used with",
            ),
            ("export release e --state d", "--digest <DIGEST>"),
        ] {
            let error = parse(line).unwrap_err();
            assert!(error.contains(reason), "{line}: {error}");
        }
    }
}
