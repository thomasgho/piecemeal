use super::state::{StateDirectory, catalog_or_default};
use clap::{ArgGroup, Args, Parser, Subcommand};
use piecemeal::decider::ExpectedNode;
use piecemeal::error::Result;
use piecemeal::ledger::LedgerFile;
use std::path::PathBuf;

const ABOUT: &str =
    "Decides whether a change to what agents' sandboxes may reach lets a secret out";
const EXIT_CODES: &str = "Exit codes:
  0  approved
  1  a rejected step, a failed doctor, or a warning of openclaw-check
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
    /// Create an example: a catalog and two sandbox policies
    Init,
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
        ledger: InspectedLedgerArgs,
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
        ledger: InspectedLedgerArgs,
        /// Print one line of JSON
        #[arg(long)]
        json: bool,
        /// Name the OpenClaw session of each sandbox, as the openclaw command lists them
        #[arg(long)]
        openclaw: bool,
    },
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
        /// The directory that serve is given [default: $XDG_STATE_HOME/piecemeal]
        #[arg(long, value_name = "DIR")]
        state: Option<PathBuf>,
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
    /// Look for what OpenClaw does that no gateway is asked about
    ///
    /// Asks the openclaw command how each agent is set up. Tools that run on the host, the
    /// provider of the model and a workspace that agents share can carry data past every
    /// sandbox policy.
    ///
    /// To give sandboxed sessions the piecemeal refusal skill, add this installation's skills
    /// directory (such as /usr/share/piecemeal/skills) to skills.load.extraDirs in openclaw.json.
    OpenclawCheck {
        /// What each place is that an agent could reach [default:
        /// $XDG_CONFIG_HOME/piecemeal/catalog.yaml]
        #[arg(long, value_name = "FILE")]
        catalog: Option<PathBuf>,
    },
    /// Release a file that you reviewed, for one sink
    ///
    /// Records who released which bytes and why, and puts a copy where the catalog says
    /// releases for the sink are served. Nothing is sent. A sandbox that reads it there may
    /// send to that sink only. Only the owner of DIR may release.
    Release {
        file: PathBuf,
        /// Stop unless the file has this SHA-256
        #[arg(long, value_name = "SHA256")]
        digest: Option<String>,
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

/// What to decide: a plan, or a policy for a sandbox.
#[derive(Debug, Args)]
#[command(group = ArgGroup::new("input").args(["plan", "policy"]).required(true))]
pub(super) struct InputArgs {
    /// A list of changes to a graph instead of a policy, or - for the standard input
    plan: Option<PathBuf>,
    /// An OpenShell policy, for --sandbox or --new-sandbox
    #[arg(long, value_name = "FILE", requires = "sandbox_name")]
    policy: Option<PathBuf>,
    /// A sandbox the ledger holds. A served gateway's go by WORKSPACE/NAME
    #[arg(long, value_name = "NAME", group = "sandbox_name", requires = "policy")]
    sandbox: Option<String>,
    /// A sandbox the ledger does not hold yet
    #[arg(long, value_name = "NAME", group = "sandbox_name", requires = "policy")]
    new_sandbox: Option<String>,
    /// What each place is that the policy could reach
    #[arg(
        long,
        value_name = "FILE",
        default_value = "catalog.yaml",
        requires = "policy"
    )]
    catalog: PathBuf,
}

#[derive(Debug, PartialEq)]
pub(super) enum Input {
    Plan(PathBuf),
    Policy(PolicyArgs),
}

#[derive(Debug, PartialEq)]
pub(super) struct PolicyArgs {
    pub(super) sandbox: String,
    pub(super) expected_node: ExpectedNode,
    pub(super) policy: PathBuf,
    pub(super) catalog: PathBuf,
}

impl InputArgs {
    pub(super) fn input(self) -> Input {
        let sandbox = match (self.sandbox, self.new_sandbox) {
            (Some(name), _) => Some((name, ExpectedNode::Existing)),
            (None, Some(name)) => Some((name, ExpectedNode::New)),
            (None, None) => None,
        };
        match (sandbox, self.policy) {
            (Some((sandbox, expected_node)), Some(policy)) => Input::Policy(PolicyArgs {
                sandbox,
                expected_node,
                policy,
                catalog: self.catalog,
            }),
            _ => Input::Plan(self.plan.unwrap_or_default()),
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
#[command(group = ArgGroup::new("one_ledger").args(["ledger", "state"]))]
pub(super) struct InspectedLedgerArgs {
    #[arg(long, value_name = "FILE")]
    ledger: Option<PathBuf>,
    /// The directory of a served gateway, for the ledger in it [default:
    /// $XDG_STATE_HOME/piecemeal]
    #[arg(long, value_name = "DIR")]
    state: Option<PathBuf>,
    /// Stop unless the ledger has this head
    #[arg(long, value_name = "HEAD")]
    expected_head: Option<String>,
}

impl InspectedLedgerArgs {
    pub(super) fn file(self) -> Result<LedgerFile> {
        let path = match self.ledger {
            Some(ledger) => ledger,
            None => StateDirectory::ledger_in(&StateDirectory::or_default(self.state)?),
        };
        Ok(LedgerFile {
            path,
            expected_head: self.expected_head,
        })
    }
}

/// The files of a served gateway. The defaults are the user service's.
#[derive(Debug, Args)]
pub(super) struct ServedArgs {
    /// The directory that holds the gateway's ledger and releases [default:
    /// $XDG_STATE_HOME/piecemeal]
    #[arg(long, value_name = "DIR")]
    state: Option<PathBuf>,
    /// What each place is that a sandbox could reach [default:
    /// $XDG_CONFIG_HOME/piecemeal/catalog.yaml]
    #[arg(long, value_name = "FILE")]
    catalog: Option<PathBuf>,
}

pub(super) struct Served {
    pub(super) state: PathBuf,
    pub(super) catalog: PathBuf,
}

impl ServedArgs {
    pub(super) fn resolve(self) -> Result<Served> {
        Ok(Served {
            state: StateDirectory::or_default(self.state)?,
            catalog: catalog_or_default(self.catalog)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Cli, Command, Input, PolicyArgs};
    use clap::{CommandFactory, Parser};
    use piecemeal::decider::ExpectedNode;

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
        assert_eq!(input("check p.yaml"), Input::Plan("p.yaml".into()));
        assert_eq!(input("record - --ledger l"), Input::Plan("-".into()));
        let policy = |sandbox: &str, expected_node, catalog: &str| {
            Input::Policy(PolicyArgs {
                sandbox: sandbox.into(),
                expected_node,
                policy: "p".into(),
                catalog: catalog.into(),
            })
        };
        assert_eq!(
            input("check --sandbox a --policy p"),
            policy("a", ExpectedNode::Existing, "catalog.yaml")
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
            Command::Status { ledger, .. } => Some(ledger.file().unwrap().path),
            other => panic!("{other:?}"),
        };
        assert_eq!(ledger("check p"), None);
        assert_eq!(ledger("check p --ledger l"), Some("l".into()));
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
            ("check", "<PLAN|--policy <FILE>>"),
            ("check p --expected-head h", "--ledger <FILE>|--state <DIR>"),
            ("check p --ledger l --state d", "cannot be used with"),
            ("status --ledger l --state d", "cannot be used with"),
            (
                "record p --ledger l --create --expected-head h",
                "cannot be used with",
            ),
            ("record p", "--ledger <FILE>"),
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
            ("release f --to s --state d", "--reason <REASON>"),
        ] {
            let error = parse(line).unwrap_err();
            assert!(error.contains(reason), "{line}: {error}");
        }
    }
}
