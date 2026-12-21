//! What an OpenClaw installation does that no OpenShell gateway is asked about.

use crate::catalog::{Catalog, Role, parse_endpoint};
use crate::error::{Error, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

const SANDBOXED_TOOLS: [&str; 8] = [
    "apply_patch",
    "edit",
    "exec",
    "ls",
    "process",
    "read",
    "view_image",
    "write",
];
/// These say something of the agent's own session, to that agent.
const OWN_SESSION_TOOLS: [&str; 6] = [
    "create_goal",
    "get_goal",
    "session_project",
    "session_status",
    "sessions_yield",
    "update_goal",
];

#[derive(Debug, Deserialize)]
struct Agent {
    id: String,
    workspace: String,
    model: String,
}

#[derive(Debug, Deserialize)]
struct Explained {
    sandbox: Sandbox,
    elevated: Elevated,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sandbox {
    mode: String,
    backend: String,
    tools: Tools,
}

#[derive(Debug, Deserialize)]
struct Tools {
    allow: Vec<String>,
    deny: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Elevated {
    allowed_by_config: bool,
    always_allowed_by_config: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Provider {
    base_url: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Plugin {
    policy: Option<String>,
}

pub struct Installation {
    agents: Vec<(Agent, Explained)>,
    providers: BTreeMap<String, Provider>,
    plugin: Plugin,
}

#[derive(Deserialize)]
struct Failure {
    error: FailureMessage,
}

#[derive(Deserialize)]
struct FailureMessage {
    message: String,
}

/// None for a setting that has no value.
fn ask<T: DeserializeOwned>(openclaw: &Path, args: &[&str]) -> Result<Option<T>> {
    let failed = |reason: &str| {
        let asked = args.join(" ");
        Error::invalid(format!("openclaw {asked}: {reason}"))
    };
    let mut command = Command::new(openclaw);
    let ran = command
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| failed(&error.to_string()))?;
    if ran.status.success() {
        return serde_json::from_slice(&ran.stdout)
            .map(Some)
            .map_err(|error| failed(&format!("not an answer this version reads: {error}")));
    }
    match serde_json::from_slice::<Failure>(&ran.stdout) {
        Ok(failure) if failure.error.message.contains("valid but unset") => Ok(None),
        Ok(failure) => Err(failed(&failure.error.message)),
        Err(_) => Err(failed(String::from_utf8_lossy(&ran.stderr).trim())),
    }
}

impl Installation {
    /// Asks the openclaw command, which knows what its many settings add up to. One question
    /// after another, as it cannot answer two at once.
    pub fn read(openclaw: &Path) -> Result<Self> {
        let nothing = || Error::invalid("openclaw has no agents");
        let listed: Vec<Agent> =
            ask(openclaw, &["agents", "list", "--json"])?.ok_or_else(nothing)?;
        let mut agents = Vec::new();
        for agent in listed {
            let args = ["sandbox", "explain", "--json", "--agent", &agent.id];
            let explained = ask(openclaw, &args)?.ok_or_else(nothing)?;
            agents.push((agent, explained));
        }
        let setting = |path| ["config", "get", path, "--json"];
        Ok(Self {
            agents,
            providers: ask(openclaw, &setting("models.providers"))?.unwrap_or_default(),
            plugin: ask(openclaw, &setting("plugins.entries.openshell.config"))?
                .unwrap_or_default(),
        })
    }

    pub fn warnings(&self, catalog: &Catalog) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut workspaces: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (agent, explained) in &self.agents {
            let about = |text: String| format!("{}: {text}", agent.id);
            let users = workspaces.entry(&agent.workspace).or_default();
            users.push(&agent.id);
            warnings.extend(explained.warnings().into_iter().map(about));
            warnings.extend(self.model_warning(catalog, &agent.model).map(about));
        }
        for (workspace, agents) in workspaces {
            if agents.len() > 1 {
                warnings.push(format!(
                    "{} share the workspace {workspace} on the host, so one can read what \
                     another wrote. Give each its own",
                    agents.join(" and ")
                ));
            }
        }
        if self.plugin.policy.is_none() {
            warnings.push(
                "the openshell plugin has no policy, so every sandbox it asks for is refused. \
                 Set plugins.entries.openshell.config.policy"
                    .to_string(),
            );
        }
        warnings
    }

    fn model_warning(&self, catalog: &Catalog, model: &str) -> Option<String> {
        let provider = model
            .split_once('/')
            .map_or(model, |(provider, _)| provider);
        let configured = self.providers.get(provider);
        let url = configured.and_then(|provider| provider.base_url.as_deref());
        let Some(url) = url else {
            return Some(format!(
                "what its tools return goes to the model provider {provider}. If that may hold \
                 your secrets, set models.providers.{provider}.baseUrl and list the host as trusted"
            ));
        };
        let origin: Vec<&str> = url.splitn(4, '/').take(3).collect();
        let trusted = parse_endpoint(&origin.join("/"))
            .is_ok_and(|(host, port)| catalog.role_of(&host, port) == Some(&Role::Trusted));
        (!trusted).then(|| {
            format!(
                "what its tools return goes to its model at {url}, which the catalog does not \
                 list as trusted"
            )
        })
    }
}

impl Explained {
    fn warnings(&self) -> Vec<String> {
        let sandbox = &self.sandbox;
        let mut warnings = Vec::new();
        if sandbox.mode != "all" {
            warnings.push(format!(
                "its tools can run on the host, as the sandbox mode is {}. Set \
                 agents.defaults.sandbox.mode to all",
                sandbox.mode
            ));
        }
        if sandbox.backend != "openshell" {
            warnings.push(format!(
                "its sandbox is {}, which no gateway is asked about. Set \
                 agents.defaults.sandbox.backend to openshell",
                sandbox.backend
            ));
        }
        if self.elevated.allowed_by_config || self.elevated.always_allowed_by_config {
            warnings.push(
                "it may run commands outside its sandbox. Set tools.elevated.enabled to false"
                    .to_string(),
            );
        }
        if sandbox.tools.allow.is_empty() && !sandbox.tools.deny.iter().any(|tool| tool == "*") {
            warnings.push(
                "its list of allowed tools is empty, which allows every tool, also those that do \
                 not run in its sandbox. List what it needs in tools.sandbox.tools.allow"
                    .to_string(),
            );
        }
        let is_known = |tool: &String| {
            SANDBOXED_TOOLS.contains(&tool.as_str()) || OWN_SESSION_TOOLS.contains(&tool.as_str())
        };
        let outside: Vec<&str> = sandbox
            .tools
            .allow
            .iter()
            .filter(|tool| !is_known(tool) && !sandbox.tools.deny.contains(tool))
            .map(String::as_str)
            .collect();
        if !outside.is_empty() {
            warnings.push(format!(
                "these tools do not run in its sandbox and may carry data past it: {}. Put them \
                 in tools.sandbox.tools.deny",
                outside.join(", ")
            ));
        }
        warnings
    }
}
