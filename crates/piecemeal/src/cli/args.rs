use super::state::{StateDirectory, catalog_or_default};
use clap::{ArgGroup, Args, Parser, Subcommand};
use piecemeal::decider::ExpectedNode;
use piecemeal::error::Result;
use std::path::PathBuf;

const ABOUT: &str =
    "Decides whether a change to what agents' sandboxes may reach lets a secret out";
const EXIT_CODES: &str = "Exit codes:
  0  approved
  1  rejected, or the kernel check failed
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
    /// Check that the installed kernel works
    Doctor,
    /// Decide whether a sandbox policy would be approved now, without recording it
    ///
    /// It is decided on top of the ledger in the state directory. If the default directory holds
    /// none yet, it is decided on a fleet with no flows; a directory named with --state must
    /// hold one. What providers would add to the policy is not counted here.
    Check {
        policy: PathBuf,
        #[command(flatten)]
        sandbox: SandboxArgs,
        #[command(flatten)]
        served: ServedArgs,
        /// Print one line of JSON
        #[arg(long)]
        json: bool,
    },
    /// Show the flows in force and what is tainted
    Status {
        #[command(flatten)]
        state: StateArgs,
        /// Print one line of JSON
        #[arg(long)]
        json: bool,
    },
    /// Show one entry of the ledger, and which entry permitted each flow on a refused path
    Explain {
        /// Counted from 1
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        entry: u32,
        #[command(flatten)]
        state: StateArgs,
        /// Print one line of JSON
        #[arg(long)]
        json: bool,
    },
    /// Decide the ledger again under a changed catalog
    ///
    /// The ledger is replaced only if the catalog would have approved everything that was
    /// approved, and takes no place for clean that may hold a secret. The old one is kept
    /// beside it. The gateway must not be served meanwhile.
    Rebase {
        #[command(flatten)]
        served: ServedArgs,
        /// Stop unless the ledger has this head
        #[arg(long, value_name = "HEAD", hide_short_help = true)]
        expected_head: Option<String>,
    },
    /// Decide an OpenShell gateway's operations as it asks, on sockets in the state directory
    ///
    /// Writes gateway.toml beside them, for the gateway's gateway.d folder of drop-in configs.
    /// The gateway has to run as the same user.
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
        /// Allow every operation, and only log what would have been refused. The ledger
        /// then holds less than the sandboxes can reach, so it can never be enforced
        #[arg(long, requires = "create")]
        advisory: bool,
        /// The name the gateway is registered under with openshell. Its sandboxes are then
        /// listed, as a platform administrator, to end the flows of those that are gone: the
        /// gateway does not always report it
        #[arg(long, value_name = "NAME")]
        gateway: Option<String>,
        /// Stop unless the ledger has the head that was printed when it was last served
        #[arg(long, value_name = "HEAD", hide_short_help = true)]
        expected_head: Option<String>,
        /// Add every operation and its answer to a file, as lines of JSON
        #[arg(long, value_name = "FILE", hide_short_help = true)]
        trace: Option<PathBuf>,
    },
    /// Release a file that you reviewed, for one sink
    ///
    /// Records who released which bytes and why, and puts a copy where the catalog says
    /// releases for the sink are served. Nothing is sent. A sandbox that reads it there may
    /// send to that sink only. Only the owner of the state directory may release.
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

#[derive(Debug, Args)]
#[command(group = ArgGroup::new("sandbox_name").required(true))]
pub(super) struct SandboxArgs {
    /// A sandbox the ledger holds, by WORKSPACE/NAME
    #[arg(long, value_name = "NAME", group = "sandbox_name")]
    sandbox: Option<String>,
    /// A sandbox the ledger does not hold yet
    #[arg(long, value_name = "NAME", group = "sandbox_name")]
    new_sandbox: Option<String>,
}

impl SandboxArgs {
    pub(super) fn named(self) -> (String, ExpectedNode) {
        match (self.sandbox, self.new_sandbox) {
            (Some(name), _) => (name, ExpectedNode::Existing),
            (None, name) => (name.unwrap_or_default(), ExpectedNode::New),
        }
    }
}

#[derive(Debug, Args)]
pub(super) struct StateArgs {
    /// The directory that holds the gateway's ledger [default: $XDG_STATE_HOME/piecemeal]
    #[arg(long, value_name = "DIR")]
    state: Option<PathBuf>,
}

impl StateArgs {
    pub(super) fn resolve(self) -> Result<PathBuf> {
        StateDirectory::or_default(self.state)
    }
}

#[derive(Debug, Args)]
pub(super) struct ServedArgs {
    #[command(flatten)]
    state: StateArgs,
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
    pub(super) fn names_state(&self) -> bool {
        self.state.state.is_some()
    }

    pub(super) fn resolve(self) -> Result<Served> {
        Ok(Served {
            state: self.state.resolve()?,
            catalog: catalog_or_default(self.catalog)?,
        })
    }
}

#[cfg(test)]
mod tests;
