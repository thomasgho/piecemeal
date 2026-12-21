//! Operations as an OpenShell gateway hands them to an interceptor before it commits them:
//! the request as sent, in protobuf's JSON form. The fields are those of OpenShell v0.1.12.
//! A field it does not have is not passed over, since a newer gateway may mean more by it.

use super::{Endpoint, Failure, Policy};
use serde_json::{Map, Value};

/// What an operation asks for, as far as it bears on what a sandbox can reach.
#[derive(Debug)]
pub enum Proposal {
    Grant {
        /// The sandbox by workspace and name. A gateway gives a name out again.
        sandbox: String,
        /// Whether the gateway is asked to create the sandbox.
        creating: bool,
        policy: Policy,
    },
    /// Nothing that widens what any sandbox can reach.
    Unaffected,
}

type Fields = Map<String, Value>;

const CREATE: [&str; 9] = [
    "workspaceScope",
    "spec",
    "name",
    "labels",
    "annotations",
    "awaitMainProcessAttachment",
    "workloadTemplate",
    "requestId",
    "serviceExposures",
];
const SPEC: [&str; 10] = [
    "logLevel",
    "environment",
    "template",
    "policy",
    "providers",
    "resourceRequirements",
    "command",
    "tty",
    "providerAttachmentEpoch",
    "restartPolicy",
];
/// What of a template is known to change nothing a sandbox can reach. A driver's own
/// settings can mount storage that other sandboxes share.
const TEMPLATE: [&str; 3] = ["image", "resources", "userNamespaces"];
const UPDATE: [&str; 11] = [
    "workspaceScope",
    "policy",
    "settingKey",
    "settingValue",
    "deleteSetting",
    "global",
    "mergeOperations",
    "expectedResourceVersion",
    "annotations",
    "sandbox",
    "requestId",
];
const POLICY: [&str; 5] = [
    "version",
    "filesystem",
    "landlock",
    "process",
    "networkPolicies",
];
const RULE: [&str; 3] = ["name", "endpoints", "binaries"];
const ENDPOINT: [&str; 27] = [
    "host",
    "port",
    "ports",
    "allowedIps",
    "protocol",
    "tls",
    "enforcement",
    "access",
    "rules",
    "denyRules",
    "allowEncodedSlash",
    "persistedQueries",
    "graphqlPersistedQueries",
    "graphqlMaxBodyBytes",
    "path",
    "websocketCredentialRewrite",
    "requestBodyCredentialRewrite",
    "advisorProposed",
    "credentialSigning",
    "signingService",
    "signingRegion",
    "jsonRpcMaxBodyBytes",
    "mcp",
    "credentialBinding",
    "allowUninspectedCredentials",
    "providerCredentialed",
    "tokenGrantOwner",
];
/// Changes to a policy that leave where it leads as it was or take from it.
const NARROWING: [&str; 5] = [
    "removeEndpoint",
    "removeRule",
    "removeBinary",
    "addDenyRules",
    "addAllowRules",
];

fn unresolved<T>(reason: impl Into<String>) -> Result<T, Failure> {
    Err(Failure::Unresolved(reason.into()))
}

fn fields<'a>(value: &'a Value, what: &str, known: &[&str]) -> Result<&'a Fields, Failure> {
    let Some(fields) = value.as_object() else {
        return unresolved(format!("{what} is not an object"));
    };
    match fields.keys().find(|name| !known.contains(&name.as_str())) {
        Some(name) => unresolved(format!("{what} has the field {name}, which is not known")),
        None => Ok(fields),
    }
}

/// Protobuf leaves a field at its default out of the JSON form, so both mean unset.
fn set<'a>(fields: &'a Fields, name: &str) -> Option<&'a Value> {
    let unset = |value: &Value| match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(_) => false,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
    };
    fields.get(name).filter(|value| !unset(value))
}

fn text<'a>(fields: &'a Fields, name: &str, what: &str) -> Result<&'a str, Failure> {
    match fields.get(name) {
        None => Ok(""),
        Some(Value::String(text)) => Ok(text),
        Some(_) => unresolved(format!("{what} has a {name} that is not a string")),
    }
}

fn list<'a>(fields: &'a Fields, name: &str, what: &str) -> Result<&'a [Value], Failure> {
    match fields.get(name) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => unresolved(format!("{what} has a {name} that is not a list")),
    }
}

fn port(value: &Value) -> Result<u16, Failure> {
    let whole = value.as_f64().filter(|port| port.fract() == 0.0);
    match whole.filter(|port| (0.0..=65535.0).contains(port)) {
        Some(port) => Ok(port as u16),
        None => unresolved(format!("{value} is not a port")),
    }
}

fn endpoint(value: &Value) -> Result<Endpoint, Failure> {
    let fields = fields(value, "an endpoint", &ENDPOINT)?;
    let mut ports = Vec::new();
    for value in fields
        .get("port")
        .into_iter()
        .chain(list(fields, "ports", "an endpoint")?)
    {
        ports.push(port(value)?);
    }
    ports.retain(|port| *port != 0);
    ports.sort();
    ports.dedup();
    let host = text(fields, "host", "an endpoint")?.to_string();
    if ports.is_empty() {
        return unresolved(format!("the endpoint for {host:?} names no port"));
    }
    Ok(Endpoint {
        host,
        ports,
        addresses: set(fields, "allowedIps").is_some(),
    })
}

fn rule(value: &Value, endpoints: &mut Vec<Endpoint>) -> Result<(), Failure> {
    let fields = fields(value, "a network rule", &RULE)?;
    for value in list(fields, "endpoints", "a network rule")? {
        endpoints.push(endpoint(value)?);
    }
    Ok(())
}

fn policy(value: &Value, endpoints: &mut Vec<Endpoint>) -> Result<(), Failure> {
    // Middlewares, provider rules and the rest are fields this list leaves out.
    let fields = fields(value, "a policy", &POLICY)?;
    match fields.get("networkPolicies") {
        None => Ok(()),
        Some(Value::Object(rules)) => rules.values().try_for_each(|value| rule(value, endpoints)),
        Some(_) => unresolved("networkPolicies is not a map of rules"),
    }
}

/// Whether a name is one a gateway gives a workspace or a sandbox: a DNS label. It holds
/// no `/` and no `:`, which the names of nodes use to tell workspaces and lifetimes apart.
fn is_label(name: &str) -> bool {
    let plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let inner = name.bytes().all(|c| plain(c) || c == b'-');
    let ends = name.bytes().next().is_some_and(plain) && name.bytes().last().is_some_and(plain);
    name.len() <= 63 && inner && ends
}

/// A sandbox is named within its workspace.
fn sandbox(operation: &Fields, field: &str) -> Result<String, Failure> {
    let name = text(operation, field, "the operation")?;
    if name.is_empty() {
        return unresolved("the operation names no sandbox, so the gateway would choose one");
    }
    let scope = operation.get("workspaceScope").unwrap_or(&Value::Null);
    let scope = fields(scope, "the workspace scope", &["workspace"])?;
    let workspace = text(scope, "workspace", "the workspace scope")?;
    if workspace.is_empty() {
        return unresolved("the operation names no workspace");
    }
    match [workspace, name].into_iter().find(|name| !is_label(name)) {
        Some(odd) => unresolved(format!("{odd:?} is not a name a gateway gives out")),
        None => Ok(format!("{workspace}/{name}")),
    }
}

fn create(value: &Value) -> Result<Proposal, Failure> {
    let operation = fields(value, "CreateSandbox", &CREATE)?;
    let sandbox = sandbox(operation, "name")?;
    if set(operation, "workloadTemplate").is_some() {
        return unresolved("a workload template can bring a policy of its own");
    }
    if set(operation, "serviceExposures").is_some() {
        return unresolved("an exposed service answers callers the policy does not name");
    }
    let spec = operation.get("spec").unwrap_or(&Value::Null);
    let spec = fields(spec, "the sandbox spec", &SPEC)?;
    if set(spec, "providers").is_some() {
        return unresolved("a provider adds network rules of its own");
    }
    if let Some(template) = spec.get("template") {
        fields(template, "the sandbox template", &TEMPLATE)?;
    }
    let Some(stated) = spec.get("policy") else {
        return unresolved("a sandbox created without a policy takes one later, from inside");
    };
    let mut endpoints = Vec::new();
    policy(stated, &mut endpoints)?;
    Ok(Proposal::Grant {
        sandbox,
        creating: true,
        policy: Policy {
            endpoints,
            unmodelled: None,
        },
    })
}

fn update(value: &Value) -> Result<Proposal, Failure> {
    let operation = fields(value, "UpdateConfig", &UPDATE)?;
    if set(operation, "global").is_some() {
        return unresolved("a global policy replaces every sandbox's own");
    }
    let setting = ["settingKey", "settingValue", "deleteSetting"];
    if setting.iter().any(|name| set(operation, name).is_some()) {
        return unresolved("a setting can change how policies are approved");
    }
    let sandbox = sandbox(operation, "sandbox")?;
    let mut endpoints = Vec::new();
    if let Some(stated) = operation.get("policy") {
        policy(stated, &mut endpoints)?;
    }
    for merge in list(operation, "mergeOperations", "UpdateConfig")? {
        let merge = merge.as_object().filter(|merge| merge.len() == 1);
        match merge.and_then(|merge| merge.iter().next()) {
            Some((kind, added)) if kind == "addRule" => {
                let added = fields(added, "addRule", &["ruleName", "rule"])?;
                rule(added.get("rule").unwrap_or(&Value::Null), &mut endpoints)?;
            }
            Some((kind, _)) if NARROWING.contains(&kind.as_str()) => {}
            _ => return unresolved("a merge operation is of a kind that is not known"),
        }
    }
    if endpoints.is_empty() {
        return Ok(Proposal::Unaffected);
    }
    Ok(Proposal::Grant {
        sandbox,
        creating: false,
        policy: Policy {
            endpoints,
            unmodelled: None,
        },
    })
}

pub fn read(method: &str, operation: &Value) -> Result<Proposal, Failure> {
    match method {
        "CreateSandbox" => create(operation),
        "UpdateConfig" => update(operation),
        _ => unresolved(format!("{method} is not an operation this version decides")),
    }
}

#[cfg(test)]
mod tests;

/// What a gateway reports once it has committed an operation, as far as it says which
/// sandbox a name stands for.
#[derive(Debug, PartialEq, Eq)]
pub enum Committed {
    /// A sandbox was created under a name and given an id.
    Created { sandbox: String, id: String },
    /// The sandbox with this id is gone.
    Deleted { id: String },
    /// Nothing that changes which sandbox a name stands for.
    Other,
}

/// Reads the response to an operation. A deletion counts only once the gateway says it is
/// complete. One that is accepted with cleanup still pending may leave the sandbox running.
pub fn committed(method: &str, response: &Value) -> Committed {
    let field = |value: &Value, name: &str| {
        let given = value.get(name).and_then(Value::as_str);
        given.filter(|text| !text.is_empty()).map(String::from)
    };
    match method {
        "CreateSandbox" => {
            let metadata = &response["sandbox"]["metadata"];
            let named = (field(metadata, "workspace"), field(metadata, "name"));
            match (named, field(metadata, "id")) {
                ((Some(workspace), Some(name)), Some(id)) => Committed::Created {
                    sandbox: format!("{workspace}/{name}"),
                    id,
                },
                _ => Committed::Other,
            }
        }
        "DeleteSandbox" if response["outcome"] == "DELETION_OUTCOME_COMPLETED" => {
            match field(response, "sandboxId") {
                Some(id) => Committed::Deleted { id },
                None => Committed::Other,
            }
        }
        _ => Committed::Other,
    }
}
