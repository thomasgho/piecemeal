//! What the operations ask for that an OpenShell gateway is about to carry out. Each comes as
//! its request in protobuf's JSON form, with the fields of OpenShell v0.1.12. A field that is
//! not known is an error, since it could change what the others mean.

use super::events::{RecordedEndpoint, recorded_endpoints};
use super::{Endpoint, Policy};
use crate::error::{self, Result};
use serde_json::{Map, Value};

/// What an operation asks for, as far as it concerns what sandboxes can reach.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// Access for a sandbox.
    Access {
        /// `WORKSPACE/NAME`. The gateway may have given the name to several sandboxes in turn.
        sandbox_name: String,
        /// Whether the sandbox is to be created with the policy, or the policy added to it.
        creating: bool,
        policy: Policy,
    },
    /// Provider profiles to import, or one to replace: the name of each and where its
    /// endpoints lead.
    Profiles(Vec<(String, Vec<RecordedEndpoint>)>),
    /// A provider to create, and the profile its type names.
    Provider { provider: String, profile: String },
    /// Nothing that a sandbox could reach by it that it cannot reach already.
    NothingNew,
}

type Fields = Map<String, Value>;

const CREATE_SANDBOX_FIELDS: [&str; 9] = [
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
const SANDBOX_SPEC_FIELDS: [&str; 10] = [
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
const SANDBOX_TEMPLATE_FIELDS: [&str; 3] = ["image", "resources", "userNamespaces"];
const UPDATE_CONFIG_FIELDS: [&str; 11] = [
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
const POLICY_FIELDS: [&str; 5] = [
    "version",
    "filesystem",
    "landlock",
    "process",
    "networkPolicies",
];
const RULE_FIELDS: [&str; 3] = ["name", "endpoints", "binaries"];
const ENDPOINT_FIELDS: [&str; 27] = [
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
const ATTACH_PROVIDER_FIELDS: [&str; 5] = [
    "workspaceScope",
    "sandbox",
    "provider",
    "expectedResourceVersion",
    "requestId",
];
const IMPORT_PROFILES_FIELDS: [&str; 3] = ["workspaceScope", "profiles", "requestId"];
const UPDATE_PROFILE_FIELDS: [&str; 5] = [
    "workspaceScope",
    "profile",
    "expectedResourceVersion",
    "id",
    "requestId",
];
const PROFILE_FIELDS: [&str; 14] = [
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
const PROFILE_CREDENTIAL_FIELDS: [&str; 10] = [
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
/// Limits for a profile, which is recorded before the gateway checks it.
const MAX_PROFILE_PLACES: usize = 1_000;
const MAX_HOST_LENGTH: usize = 253;
/// The annotation that names the profile on every import. See `import_annotations`.
pub(super) const PROFILE_ANNOTATION: &str = "piecemeal/profile";
const PROVIDER_FIELDS: [&str; 6] = [
    "metadata",
    "type",
    "credentials",
    "config",
    "credentialExpirationTimes",
    "profileWorkspace",
];
/// Changes to a policy that add no endpoint. `addAllowRules` adds methods and paths to an
/// endpoint the policy has.
const MERGES_WITHOUT_NEW_ENDPOINTS: [&str; 5] = [
    "removeEndpoint",
    "removeRule",
    "removeBinary",
    "addDenyRules",
    "addAllowRules",
];

fn known_fields<'a>(value: &'a Value, what: &str, known: &[&str]) -> Result<&'a Fields> {
    let Some(fields) = value.as_object() else {
        return error::unresolved(format!("{what} is not an object"));
    };
    match fields.keys().find(|name| !known.contains(&name.as_str())) {
        Some(name) => error::unresolved(format!("{what} has the field {name}, which is not known")),
        None => Ok(fields),
    }
}

/// A field, if it is there with another value than its default. Protobuf's JSON form may leave
/// a default out, so both mean the same.
fn given<'a>(fields: &'a Fields, name: &str) -> Option<&'a Value> {
    let is_default = |value: &Value| match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(_) => false,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
    };
    fields.get(name).filter(|value| !is_default(value))
}

fn text_field<'a>(fields: &'a Fields, name: &str, what: &str) -> Result<&'a str> {
    match fields.get(name) {
        None => Ok(""),
        Some(Value::String(text)) => Ok(text),
        Some(_) => error::unresolved(format!("{what} has a {name} that is not a string")),
    }
}

fn list_field<'a>(fields: &'a Fields, name: &str, what: &str) -> Result<&'a [Value]> {
    match fields.get(name) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => error::unresolved(format!("{what} has a {name} that is not a list")),
    }
}

fn read_port(value: &Value) -> Result<u16> {
    let whole = value.as_f64().filter(|port| port.fract() == 0.0);
    match whole.filter(|port| (0.0..=65535.0).contains(port)) {
        Some(port) => Ok(port as u16),
        None => error::unresolved(format!("{value} is not a port")),
    }
}

fn read_endpoint(value: &Value) -> Result<Endpoint> {
    let fields = known_fields(value, "an endpoint", &ENDPOINT_FIELDS)?;
    let mut ports = Vec::new();
    for value in fields
        .get("port")
        .into_iter()
        .chain(list_field(fields, "ports", "an endpoint")?)
    {
        ports.push(read_port(value)?);
    }
    ports.retain(|port| *port != 0);
    ports.sort();
    ports.dedup();
    let host = text_field(fields, "host", "an endpoint")?.to_string();
    if ports.is_empty() {
        return error::unresolved(format!("the endpoint for {host:?} names no port"));
    }
    Ok(Endpoint {
        host,
        ports,
        sets_allowed_ips: given(fields, "allowedIps").is_some(),
    })
}

fn read_rule(value: &Value, endpoints: &mut Vec<Endpoint>) -> Result<()> {
    let fields = known_fields(value, "a network rule", &RULE_FIELDS)?;
    for value in list_field(fields, "endpoints", "a network rule")? {
        endpoints.push(read_endpoint(value)?);
    }
    Ok(())
}

fn read_policy(value: &Value, endpoints: &mut Vec<Endpoint>) -> Result<()> {
    // Other fields, such as those for middlewares, are refused: they are not in the list.
    let fields = known_fields(value, "a policy", &POLICY_FIELDS)?;
    match fields.get("networkPolicies") {
        None => Ok(()),
        Some(Value::Object(rules)) => rules
            .values()
            .try_for_each(|value| read_rule(value, endpoints)),
        Some(_) => error::unresolved("networkPolicies is not a map of rules"),
    }
}

/// Whether a name is one a gateway gives a workspace or a sandbox: a DNS label. It holds
/// no `/` and no `:`, which the names of nodes use to tell workspaces and lifetimes apart.
fn is_dns_label(name: &str) -> bool {
    let plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let inner = name.bytes().all(|c| plain(c) || c == b'-');
    let ends = name.bytes().next().is_some_and(plain) && name.bytes().last().is_some_and(plain);
    name.len() <= 63 && inner && ends
}

fn dns_label(name: &str) -> Result<&str> {
    match is_dns_label(name) {
        true => Ok(name),
        false => error::unresolved(format!("{name:?} is not a name a gateway gives out")),
    }
}

fn workspace_name(operation: &Fields) -> Result<&str> {
    let scope = operation.get("workspaceScope").unwrap_or(&Value::Null);
    let scope = known_fields(scope, "the workspace scope", &["workspace"])?;
    match text_field(scope, "workspace", "the workspace scope")? {
        "" => error::unresolved("the operation names no workspace"),
        workspace => dns_label(workspace),
    }
}

/// A sandbox is named within its workspace.
fn sandbox_name(operation: &Fields, field: &str) -> Result<String> {
    let name = text_field(operation, field, "the operation")?;
    if name.is_empty() {
        return error::unresolved(
            "the operation names no sandbox, so the gateway would choose one",
        );
    }
    Ok(format!(
        "{}/{}",
        workspace_name(operation)?,
        dns_label(name)?
    ))
}

/// A provider is named within its workspace, by a name the gateway hardly limits.
fn provider_name(workspace: &str, name: &str) -> Result<String> {
    let plain = |c: u8| c.is_ascii_alphanumeric() || b"-_.".contains(&c);
    match name.len() {
        0 => error::unresolved("the operation names no provider, so the gateway would choose one"),
        1..=253 if name.bytes().all(plain) => Ok(format!("{workspace}/{name}")),
        _ => error::unresolved(format!(
            "{name:?} is not a provider's name this version reads"
        )),
    }
}

/// The name of a profile: its id, which the gateway takes without regard to case, within
/// its workspace or for the whole platform.
pub(super) fn profile_name(workspace: &str, id: &str) -> Result<String> {
    let id = id.trim().to_ascii_lowercase();
    let id = dns_label(&id)?;
    Ok(match workspace {
        "" => id.to_string(),
        workspace => format!("{workspace}/{id}"),
    })
}

/// A profile's id and where its endpoints lead.
fn read_profile(value: &Value) -> Result<(&str, Vec<RecordedEndpoint>)> {
    let fields_of = known_fields(value, "a provider profile", &PROFILE_FIELDS)?;
    for credential in list_field(fields_of, "credentials", "a provider profile")? {
        known_fields(
            credential,
            "a profile's credential",
            &PROFILE_CREDENTIAL_FIELDS,
        )?;
    }
    let endpoints = list_field(fields_of, "endpoints", "a provider profile")?;
    let endpoints = endpoints.iter().map(read_endpoint).collect::<Result<_>>()?;
    let policy = Policy::from_endpoints(endpoints);
    if policy
        .endpoints
        .iter()
        .any(|endpoint| endpoint.sets_allowed_ips)
    {
        return error::unresolved(
            "a provider profile sets allowed_ips, which lets a name be any address",
        );
    }
    let places: usize = policy
        .endpoints
        .iter()
        .map(|endpoint| endpoint.ports.len())
        .sum();
    let long = |endpoint: &Endpoint| endpoint.host.len() > MAX_HOST_LENGTH;
    if places > MAX_PROFILE_PLACES || policy.endpoints.iter().any(long) {
        return error::unresolved(format!(
            "a provider profile names more than {MAX_PROFILE_PLACES} places, or a host longer than \
             {MAX_HOST_LENGTH} bytes"
        ));
    }
    let id = text_field(fields_of, "id", "a provider profile")?;
    Ok((id, recorded_endpoints(&policy)))
}

fn read_import_profiles(value: &Value) -> Result<Request> {
    let operation = known_fields(value, "ImportProviderProfiles", &IMPORT_PROFILES_FIELDS)?;
    let items = list_field(operation, "profiles", "the operation")?;
    let profiles = read_profiles(operation, items)?;
    // Without the annotation the gateway's report would not say which profile it is about.
    for ((name, _), item) in profiles.iter().zip(items) {
        if item["profile"]["annotations"][PROFILE_ANNOTATION] != name.as_str() {
            return error::unresolved(format!(
                "the import of {name} lacks its annotation, which this interceptor adds in the \
                 modify_operation phase. Give the gateway the registration that serve prints"
            ));
        }
    }
    Ok(Request::Profiles(profiles))
}

fn read_update_profile(value: &Value) -> Result<Request> {
    let operation = known_fields(value, "UpdateProviderProfiles", &UPDATE_PROFILE_FIELDS)?;
    read_profiles(operation, operation.get("profile")).map(Request::Profiles)
}

fn read_profiles<'a>(
    operation: &Fields,
    items: impl IntoIterator<Item = &'a Value>,
) -> Result<Vec<(String, Vec<RecordedEndpoint>)>> {
    // No workspace means the platform.
    let workspace = match given(operation, "workspaceScope") {
        Some(_) => workspace_name(operation)?,
        None => "",
    };
    let read = |item| {
        let item = known_fields(item, "a profile to import", &["profile", "source"])?;
        let (id, endpoints) = read_profile(item.get("profile").unwrap_or(&Value::Null))?;
        Ok((profile_name(workspace, id)?, endpoints))
    };
    items.into_iter().map(read).collect()
}

/// The annotations each profile of an import is to have: its own, and one with its full name.
/// The gateway keeps annotations and includes them in its report, which does not name the
/// workspace otherwise. None for an import that cannot be read, which is refused later.
pub fn import_annotations(operation: &Value) -> Option<Vec<Value>> {
    let items = operation["profiles"].as_array()?;
    let named = read_profiles(operation.as_object()?, items).ok()?;
    let annotated = named.into_iter().zip(items).map(|((name, _), item)| {
        let given = item["profile"]["annotations"].as_object();
        let mut annotations = given.cloned().unwrap_or_default();
        annotations.insert(PROFILE_ANNOTATION.to_string(), name.into());
        Value::Object(annotations)
    });
    Some(annotated.collect())
}

fn read_create_provider(value: &Value) -> Result<Request> {
    let known = ["workspaceScope", "provider", "requestId"];
    let operation = known_fields(value, "CreateProvider", &known)?;
    let workspace = workspace_name(operation)?;
    let created = operation.get("provider").unwrap_or(&Value::Null);
    let created = known_fields(created, "the provider", &PROVIDER_FIELDS)?;
    let name = created
        .get("metadata")
        .and_then(|metadata| metadata["name"].as_str());
    let scope = text_field(created, "profileWorkspace", "the provider")?;
    if !["", workspace].contains(&scope) {
        return error::unresolved("the provider's profile is of another workspace");
    }
    Ok(Request::Provider {
        provider: provider_name(workspace, name.unwrap_or_default())?,
        profile: profile_name(scope, text_field(created, "type", "the provider")?)?,
    })
}

fn read_attach_provider(value: &Value) -> Result<Request> {
    let operation = known_fields(value, "AttachSandboxProvider", &ATTACH_PROVIDER_FIELDS)?;
    let name = text_field(operation, "provider", "the operation")?;
    let mut policy = Policy::from_endpoints(Vec::new());
    policy.providers = vec![provider_name(workspace_name(operation)?, name)?];
    Ok(Request::Access {
        sandbox_name: sandbox_name(operation, "sandbox")?,
        creating: false,
        policy,
    })
}

fn read_create_sandbox(value: &Value) -> Result<Request> {
    let operation = known_fields(value, "CreateSandbox", &CREATE_SANDBOX_FIELDS)?;
    let sandbox_name = sandbox_name(operation, "name")?;
    if given(operation, "workloadTemplate").is_some() {
        return error::unresolved("a workload template can bring a policy of its own");
    }
    if given(operation, "serviceExposures").is_some() {
        return error::unresolved("an exposed service answers callers the policy does not name");
    }
    let spec = operation.get("spec").unwrap_or(&Value::Null);
    let spec = known_fields(spec, "the sandbox spec", &SANDBOX_SPEC_FIELDS)?;
    if let Some(template) = spec.get("template") {
        known_fields(template, "the sandbox template", &SANDBOX_TEMPLATE_FIELDS)?;
    }
    let Some(policy_field) = spec.get("policy") else {
        return error::unresolved(
            "name a policy with --policy. A sandbox created without one takes its policy from its \
             image later, which nobody decides",
        );
    };
    let mut endpoints = Vec::new();
    read_policy(policy_field, &mut endpoints)?;
    let mut policy = Policy::from_endpoints(endpoints);
    for name in list_field(spec, "providers", "the sandbox spec")? {
        let name = name.as_str().unwrap_or_default();
        policy
            .providers
            .push(provider_name(workspace_name(operation)?, name)?);
    }
    policy.providers.sort();
    policy.providers.dedup();
    Ok(Request::Access {
        sandbox_name,
        creating: true,
        policy,
    })
}

fn read_update_config(value: &Value) -> Result<Request> {
    let operation = known_fields(value, "UpdateConfig", &UPDATE_CONFIG_FIELDS)?;
    if given(operation, "global").is_some() {
        return error::unresolved("a global policy replaces every sandbox's own");
    }
    let setting = ["settingKey", "settingValue", "deleteSetting"];
    if setting.iter().any(|name| given(operation, name).is_some()) {
        return error::unresolved("a setting can change how policies are approved");
    }
    let sandbox_name = sandbox_name(operation, "sandbox")?;
    let mut endpoints = Vec::new();
    if let Some(policy_field) = operation.get("policy") {
        read_policy(policy_field, &mut endpoints)?;
    }
    for merge in list_field(operation, "mergeOperations", "UpdateConfig")? {
        let merge = merge.as_object().filter(|merge| merge.len() == 1);
        match merge.and_then(|merge| merge.iter().next()) {
            Some((kind, added)) if kind == "addRule" => {
                let added = known_fields(added, "addRule", &["ruleName", "rule"])?;
                read_rule(added.get("rule").unwrap_or(&Value::Null), &mut endpoints)?;
            }
            Some((kind, _)) if MERGES_WITHOUT_NEW_ENDPOINTS.contains(&kind.as_str()) => {}
            _ => return error::unresolved("a merge operation is of a kind that is not known"),
        }
    }
    if endpoints.is_empty() {
        return Ok(Request::NothingNew);
    }
    Ok(Request::Access {
        sandbox_name,
        creating: false,
        policy: Policy::from_endpoints(endpoints),
    })
}

pub fn read(method: &str, operation: &Value) -> Result<Request> {
    match method {
        "CreateSandbox" => read_create_sandbox(operation),
        "UpdateConfig" => read_update_config(operation),
        "AttachSandboxProvider" => read_attach_provider(operation),
        "ImportProviderProfiles" => read_import_profiles(operation),
        "UpdateProviderProfiles" => read_update_profile(operation),
        "CreateProvider" => read_create_provider(operation),
        _ => error::unresolved(format!("{method} is not an operation this version decides")),
    }
}

#[cfg(test)]
mod tests;
