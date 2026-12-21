//! Operations as an OpenShell gateway hands them to an interceptor before it commits them:
//! the request as sent, in protobuf's JSON form. The fields are those of OpenShell v0.1.12.
//! A field it does not have is not passed over, since a newer gateway may mean more by it.

use super::record::Reached;
use super::{Endpoint, Failure, Policy};
use serde_json::{Map, Value};

/// What an operation asks for, as far as it bears on what a sandbox can reach.
#[derive(Debug, PartialEq, Eq)]
pub enum Proposal {
    Grant {
        /// The sandbox by workspace and name. A gateway gives a name out again.
        sandbox: String,
        /// Whether the gateway is asked to create the sandbox.
        creating: bool,
        policy: Policy,
    },
    /// Provider profiles to import, or one to replace: the name of each and where its
    /// endpoints lead.
    Profiles(Vec<(String, Vec<Reached>)>),
    /// A provider to create, and the profile its type names.
    Provider { provider: String, kind: String },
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
const ATTACH: [&str; 5] = [
    "workspaceScope",
    "sandbox",
    "provider",
    "expectedResourceVersion",
    "requestId",
];
const IMPORT: [&str; 3] = ["workspaceScope", "profiles", "requestId"];
const REPLACE: [&str; 5] = [
    "workspaceScope",
    "profile",
    "expectedResourceVersion",
    "id",
    "requestId",
];
const PROFILE: [&str; 14] = [
    "id",
    "displayName",
    "description",
    "category",
    "credentials",
    "endpoints",
    "binaries",
    "inferenceCapable",
    "discovery",
    "resourceVersion",
    "annotations",
    "source",
    "scope",
    "files",
];
/// A credential may also have a `tokenGrant`, which has the sandbox's supervisor call a
/// service that no endpoint names.
const PROFILE_CREDENTIAL: [&str; 10] = [
    "name",
    "description",
    "envVars",
    "required",
    "authStyle",
    "headerName",
    "queryParam",
    "refresh",
    "pathTemplate",
    "stablePlaceholder",
];
/// How many hosts and ports a profile may name, and how long a host's name may be.
const MAX_PLACES: usize = 1_000;
const MAX_HOST: usize = 253;
/// The annotation an import is given to say which profile it is of.
const LABEL: &str = "piecemeal/profile";
const PROVIDER: [&str; 6] = [
    "metadata",
    "type",
    "credentials",
    "config",
    "credentialExpirationTimes",
    "profileWorkspace",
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

fn label(name: &str) -> Result<&str, Failure> {
    match is_label(name) {
        true => Ok(name),
        false => unresolved(format!("{name:?} is not a name a gateway gives out")),
    }
}

fn workspace(operation: &Fields) -> Result<&str, Failure> {
    let scope = operation.get("workspaceScope").unwrap_or(&Value::Null);
    let scope = fields(scope, "the workspace scope", &["workspace"])?;
    match text(scope, "workspace", "the workspace scope")? {
        "" => unresolved("the operation names no workspace"),
        workspace => label(workspace),
    }
}

/// A sandbox is named within its workspace.
fn sandbox(operation: &Fields, field: &str) -> Result<String, Failure> {
    let name = text(operation, field, "the operation")?;
    if name.is_empty() {
        return unresolved("the operation names no sandbox, so the gateway would choose one");
    }
    Ok(format!("{}/{}", workspace(operation)?, label(name)?))
}

/// A provider is named within its workspace, by a name the gateway hardly limits.
fn provider(workspace: &str, name: &str) -> Result<String, Failure> {
    let plain = |c: u8| c.is_ascii_alphanumeric() || b"-_.".contains(&c);
    match name.len() {
        0 => unresolved("the operation names no provider, so the gateway would choose one"),
        1..=253 if name.bytes().all(plain) => Ok(format!("{workspace}/{name}")),
        _ => unresolved(format!(
            "{name:?} is not a provider's name this version reads"
        )),
    }
}

/// The name of a profile: its id, which the gateway takes without regard to case, within
/// its workspace or for the whole platform.
fn profile_name(workspace: &str, id: &str) -> Result<String, Failure> {
    let id = id.trim().to_ascii_lowercase();
    let id = label(&id)?;
    Ok(match workspace {
        "" => id.to_string(),
        workspace => format!("{workspace}/{id}"),
    })
}

/// A profile's id and where its endpoints lead.
fn profile(value: &Value) -> Result<(&str, Vec<Reached>), Failure> {
    let fields_of = fields(value, "a provider profile", &PROFILE)?;
    for credential in list(fields_of, "credentials", "a provider profile")? {
        fields(credential, "a profile's credential", &PROFILE_CREDENTIAL)?;
    }
    let endpoints = list(fields_of, "endpoints", "a provider profile")?;
    let endpoints = endpoints.iter().map(endpoint).collect::<Result<_, _>>()?;
    let policy = Policy::of(endpoints);
    if policy.endpoints.iter().any(|endpoint| endpoint.addresses) {
        return unresolved("a provider profile sets allowed_ips, which lets a name be any address");
    }
    // It is recorded before the gateway looks at it, for each host and port.
    let places: usize = policy
        .endpoints
        .iter()
        .map(|endpoint| endpoint.ports.len())
        .sum();
    let long = |endpoint: &Endpoint| endpoint.host.len() > MAX_HOST;
    if places > MAX_PLACES || policy.endpoints.iter().any(long) {
        return unresolved(format!(
            "a provider profile names more than {MAX_PLACES} places, or a host longer than \
             {MAX_HOST} bytes"
        ));
    }
    let id = text(fields_of, "id", "a provider profile")?;
    Ok((id, policy.reached()))
}

fn import(value: &Value) -> Result<Proposal, Failure> {
    let operation = fields(value, "ImportProviderProfiles", &IMPORT)?;
    let items = list(operation, "profiles", "the operation")?;
    let profiles = profiles(operation, items)?;
    // The gateway reports an import by its label, and one without it would never be known.
    for ((name, _), item) in profiles.iter().zip(items) {
        if item["profile"]["annotations"][LABEL] != name.as_str() {
            return unresolved(format!(
                "the import of {name} is not labelled. The gateway has to ask this interceptor \
                 in the modify_operation phase too, as the registration it prints says"
            ));
        }
    }
    Ok(Proposal::Profiles(profiles))
}

fn replace(value: &Value) -> Result<Proposal, Failure> {
    let operation = fields(value, "UpdateProviderProfiles", &REPLACE)?;
    profiles(operation, operation.get("profile")).map(Proposal::Profiles)
}

fn profiles<'a>(
    operation: &Fields,
    items: impl IntoIterator<Item = &'a Value>,
) -> Result<Vec<(String, Vec<Reached>)>, Failure> {
    // No workspace means the platform.
    let workspace = match set(operation, "workspaceScope") {
        Some(_) => workspace(operation)?,
        None => "",
    };
    let read = |item| {
        let item = fields(item, "a profile to import", &["profile", "source"])?;
        let (id, endpoints) = profile(item.get("profile").unwrap_or(&Value::Null))?;
        Ok((profile_name(workspace, id)?, endpoints))
    };
    items.into_iter().map(read).collect()
}

/// The annotations each profile of an import is to have, with its name for a label. The
/// gateway keeps them and reports them, and does not report the workspace otherwise. None
/// for an import that cannot be read, which is refused when it is decided.
pub fn labels(operation: &Value) -> Option<Vec<Value>> {
    let items = operation["profiles"].as_array()?;
    let named = profiles(operation.as_object()?, items).ok()?;
    let labelled = named.into_iter().zip(items).map(|((name, _), item)| {
        let given = item["profile"]["annotations"].as_object();
        let mut annotations = given.cloned().unwrap_or_default();
        annotations.insert(LABEL.to_string(), name.into());
        Value::Object(annotations)
    });
    Some(labelled.collect())
}

fn create_provider(value: &Value) -> Result<Proposal, Failure> {
    let known = ["workspaceScope", "provider", "requestId"];
    let operation = fields(value, "CreateProvider", &known)?;
    let workspace = workspace(operation)?;
    let created = operation.get("provider").unwrap_or(&Value::Null);
    let created = fields(created, "the provider", &PROVIDER)?;
    let name = created
        .get("metadata")
        .and_then(|metadata| metadata["name"].as_str());
    let scope = text(created, "profileWorkspace", "the provider")?;
    if !["", workspace].contains(&scope) {
        return unresolved("the provider's profile is of another workspace");
    }
    Ok(Proposal::Provider {
        provider: provider(workspace, name.unwrap_or_default())?,
        kind: profile_name(scope, text(created, "type", "the provider")?)?,
    })
}

fn attach(value: &Value) -> Result<Proposal, Failure> {
    let operation = fields(value, "AttachSandboxProvider", &ATTACH)?;
    let name = text(operation, "provider", "the operation")?;
    let mut policy = Policy::of(Vec::new());
    policy.providers = vec![provider(workspace(operation)?, name)?];
    Ok(Proposal::Grant {
        sandbox: sandbox(operation, "sandbox")?,
        creating: false,
        policy,
    })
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
    if let Some(template) = spec.get("template") {
        fields(template, "the sandbox template", &TEMPLATE)?;
    }
    let Some(stated) = spec.get("policy") else {
        return unresolved("a sandbox created without a policy takes one later, from inside");
    };
    let mut endpoints = Vec::new();
    policy(stated, &mut endpoints)?;
    let mut policy = Policy::of(endpoints);
    for name in list(spec, "providers", "the sandbox spec")? {
        let name = name.as_str().unwrap_or_default();
        policy
            .providers
            .push(provider(workspace(operation)?, name)?);
    }
    policy.providers.sort();
    policy.providers.dedup();
    Ok(Proposal::Grant {
        sandbox,
        creating: true,
        policy,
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
        policy: Policy::of(endpoints),
    })
}

pub fn read(method: &str, operation: &Value) -> Result<Proposal, Failure> {
    match method {
        "CreateSandbox" => create(operation),
        "UpdateConfig" => update(operation),
        "AttachSandboxProvider" => attach(operation),
        "ImportProviderProfiles" => import(operation),
        "UpdateProviderProfiles" => replace(operation),
        "CreateProvider" => create_provider(operation),
        _ => unresolved(format!("{method} is not an operation this version decides")),
    }
}

#[cfg(test)]
mod tests;

/// What a gateway reports once it has committed an operation, as far as it says what a name
/// stands for.
#[derive(Debug, PartialEq, Eq)]
pub enum Committed {
    /// A sandbox was created under a name and given an id.
    Created { sandbox: String, id: String },
    /// The sandbox with this id is gone.
    Deleted { id: String },
    /// Provider profiles were imported: the name of each, and whether the gateway had
    /// something to say about it. The one warning there is means that it covers a profile
    /// of the platform.
    Imported(Vec<(String, bool)>),
    /// A provider was created, by workspace and name.
    Provided { provider: String },
    /// Nothing that changes what a name stands for.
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
        "ImportProviderProfiles" if response["imported"] == true => {
            let listed = |name: &str| response[name].as_array().into_iter().flatten();
            let read = |profile: &Value| {
                let name = profile["annotations"][LABEL].as_str()?;
                let id = profile_name("", profile["id"].as_str()?).ok()?;
                if name.rsplit('/').next() != Some(&id) {
                    return None;
                }
                let covers = listed("diagnostics").any(|noted| noted["profileId"] == profile["id"]);
                Some((name.to_string(), covers))
            };
            Committed::Imported(listed("profiles").filter_map(read).collect())
        }
        "CreateProvider" => {
            let metadata = &response["provider"]["metadata"];
            match (field(metadata, "workspace"), field(metadata, "name")) {
                (Some(workspace), Some(name)) => Committed::Provided {
                    provider: format!("{workspace}/{name}"),
                },
                _ => Committed::Other,
            }
        }
        _ => Committed::Other,
    }
}
