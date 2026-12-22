//! What an OpenClaw installation knows that no OpenShell gateway is told.

use crate::catalog::{Catalog, Role, parse_endpoint};
use crate::error::{Error, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, BTreeSet};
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
/// These say something of the agent's own session, read configured static skills, or discover
/// and dispatch tools the session's policy already allows.
const OWN_SESSION_TOOLS: [&str; 10] = [
    "create_goal",
    "dispatch_action",
    "get_goal",
    "session_project",
    "session_status",
    "sessions_yield",
    "skills_read",
    "tool_describe",
    "tool_search",
    "update_goal",
];

#[derive(Debug, Deserialize)]
struct Agent {
    id: String,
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
    session_is_sandboxed: bool,
    effective_host_workspace_root: String,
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

/// Every model an agent may use, with aliases resolved.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Models {
    resolved_default: String,
    image_model: Option<String>,
    #[serde(default)]
    fallbacks: Vec<String>,
    #[serde(default)]
    image_fallbacks: Vec<String>,
    #[serde(default)]
    allowed: Vec<String>,
}

impl Models {
    fn providers(&self) -> BTreeSet<&str> {
        let lists = [&self.fallbacks, &self.image_fallbacks, &self.allowed];
        let models = [&self.resolved_default]
            .into_iter()
            .chain(&self.image_model);
        models
            .chain(lists.into_iter().flatten())
            .map(|model| model.split('/').next().unwrap_or(model))
            .collect()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Plugin {
    policy: Option<String>,
    mode: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Runtime {
    container_name: String,
    backend_id: Option<String>,
    session_key: String,
}

#[derive(Debug, Deserialize)]
struct Runtimes {
    containers: Vec<Runtime>,
}

/// The session of each OpenShell sandbox OpenClaw has, by the sandbox's name. It names a sandbox
/// after the session alone, whatever the gateway's workspace.
pub fn sessions(openclaw: &Path) -> Result<BTreeMap<String, String>> {
    let listed: Runtimes = ask(openclaw, &["sandbox", "list", "--json"])?
        .ok_or_else(|| Error::invalid("openclaw lists no sandboxes"))?;
    Ok(listed
        .containers
        .into_iter()
        .filter(|runtime| runtime.backend_id.as_deref() == Some("openshell"))
        .map(|runtime| (runtime.container_name, runtime.session_key))
        .collect())
}

pub struct Installation {
    agents: Vec<(Agent, Explained, Models)>,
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
            let args = ["models", "status", "--json", "--agent", &agent.id];
            let models = ask(openclaw, &args)?.ok_or_else(nothing)?;
            agents.push((agent, explained, models));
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
        for (agent, explained, models) in &self.agents {
            let about = |text: String| format!("{}: {text}", agent.id);
            let workspace = &explained.sandbox.effective_host_workspace_root;
            workspaces.entry(workspace).or_default().push(&agent.id);
            warnings.extend(explained.warnings().into_iter().map(about));
            let providers = models.providers().into_iter();
            let of_provider = |provider| self.provider_warning(catalog, provider);
            warnings.extend(providers.filter_map(of_provider).map(about));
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
        if self.plugin.mode.as_deref() != Some("remote") {
            warnings.push(
                "what a sandbox writes is copied to the workspace on the host and from there to \
                 the next sandbox, which no gateway is asked about. Set \
                 plugins.entries.openshell.config.mode to remote"
                    .to_string(),
            );
        }
        if self.plugin.policy.is_none() {
            warnings.push(
                "the openshell plugin names no policy, and a sandbox that is created without one \
                 is refused. Set plugins.entries.openshell.config.policy"
                    .to_string(),
            );
        }
        warnings
    }

    fn provider_warning(&self, catalog: &Catalog, provider: &str) -> Option<String> {
        let configured = self.providers.get(provider);
        let Some(url) = configured.and_then(|provider| provider.base_url.as_deref()) else {
            return Some(format!(
                "what its tools return may go to the model provider {provider}. If that may hold \
                 your secrets, set models.providers.{provider}.baseUrl and list the host as trusted"
            ));
        };
        let origin: Vec<&str> = url.splitn(4, '/').take(3).collect();
        // The rest of the address may hold a password.
        let place = match parse_endpoint(&origin.join("/")) {
            Ok((host, port)) if catalog.role_of(&host, port) == Some(&Role::Trusted) => {
                return None;
            }
            Ok((host, port)) => format!("{host}:{port}"),
            Err(_) => "an address that names no plain host".to_string(),
        };
        Some(format!(
            "what its tools return may go to the model provider {provider} at {place}, which the \
             catalog does not list as trusted"
        ))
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
        } else if !sandbox.session_is_sandboxed {
            warnings.push(
                "its main session has no sandbox, though the sandbox mode is all. Its tools run \
                 on the host"
                    .to_string(),
            );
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
        let Tools { allow, deny } = &sandbox.tools;
        if deny.iter().any(|tool| tool == "*") {
            return warnings;
        }
        if allow.is_empty() {
            warnings.push(
                "its list of allowed tools is empty, which allows every tool that is not \
                 denied, also those that do not run in its sandbox. List what it needs in tools.sandbox.tools.allow"
                    .to_string(),
            );
        }
        let is_known = |tool: &String| {
            SANDBOXED_TOOLS.contains(&tool.as_str()) || OWN_SESSION_TOOLS.contains(&tool.as_str())
        };
        let outside: Vec<&str> = allow
            .iter()
            .filter(|tool| !is_known(tool) && !deny.contains(tool))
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
