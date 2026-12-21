//! What the operations ask for that an OpenShell gateway is about to carry out.
//!
//! Each comes as its request in protobuf's JSON form. The structures here name every field
//! that a request of OpenShell v0.1.12 may have. One that begins with an underscore cannot
//! change what a sandbox reaches and is not read. A field that is not named is an error, as
//! it could change what the others mean.

use super::events::{RecordedEndpoint, recorded_endpoints};
use super::{Endpoint, Policy};
use crate::error::{self, Error, Result};
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::Value;
use std::collections::BTreeMap;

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
    /// Provider profiles to import, or one to replace, by name.
    Profiles(Vec<(String, Vec<RecordedEndpoint>)>),
    /// A provider to create, and the name of the profile it is to have.
    Provider { provider: String, profile: String },
    /// Nothing that a sandbox could reach by it that it cannot reach already.
    NothingNew,
}

/// Reads an operation by the name of its gRPC method. Any error means that it is not known
/// what the operation would do.
pub fn read(method: &str, operation: &Value) -> Result<Request> {
    let request = match method {
        "CreateSandbox" => parse(operation).and_then(CreateSandbox::request),
        "UpdateConfig" => parse(operation).and_then(UpdateConfig::request),
        "AttachSandboxProvider" => parse(operation).and_then(AttachProvider::request),
        "ImportProviderProfiles" => parse(operation).and_then(ImportProfiles::request),
        "UpdateProviderProfiles" => parse(operation).and_then(UpdateProfile::request),
        "CreateProvider" => parse(operation).and_then(CreateProvider::request),
        _ => {
            return error::unresolved(format!("{method} is not an operation this version decides"));
        }
    };
    request.map_err(Error::unresolved)
}

fn parse<T: DeserializeOwned>(operation: &Value) -> Result<T> {
    let parsed = T::deserialize(operation);
    parsed.map_err(|error| Error::unresolved(format!("the request is not understood: {error}")))
}

/// Whether a field has its default value. Protobuf's JSON form may leave such a field out.
fn is_default(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(_) => false,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct WorkspaceScope {
    workspace: String,
}

impl WorkspaceScope {
    fn name(&self) -> Result<&str> {
        match self.workspace.as_str() {
            "" => error::unresolved("the operation names no workspace"),
            workspace => dns_label(workspace),
        }
    }

    fn sandbox(&self, name: &str) -> Result<String> {
        match name {
            "" => {
                error::unresolved("the operation names no sandbox, so the gateway would choose one")
            }
            name => Ok(format!("{}/{}", self.name()?, dns_label(name)?)),
        }
    }

    /// The gateway accepts almost any name for a provider.
    fn provider(&self, name: &str) -> Result<String> {
        let is_allowed = |c: u8| c.is_ascii_alphanumeric() || b"-_.".contains(&c);
        if name.is_empty() {
            return error::unresolved(
                "the operation names no provider, so the gateway would choose one",
            );
        }
        match name.len() <= 253 && name.bytes().all(is_allowed) {
            true => Ok(format!("{}/{name}", self.name()?)),
            false => error::unresolved(format!(
                "{name:?} is not a provider's name this version reads"
            )),
        }
    }
}

/// A name the gateway gives to a workspace or a sandbox: a DNS label. It holds no `/` and no
/// `:`, which separate the parts of a node's name.
fn dns_label(name: &str) -> Result<&str> {
    let is_plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let inner = name.bytes().all(|c| is_plain(c) || c == b'-');
    let ends = [name.bytes().next(), name.bytes().last()];
    let ends = ends.into_iter().all(|c| c.is_some_and(is_plain));
    match name.len() <= 63 && inner && ends {
        true => Ok(name),
        false => error::unresolved(format!("{name:?} is not a name a gateway gives out")),
    }
}

/// The full name of a profile: `WORKSPACE/ID`, or `ID` for one of the platform, which has no
/// workspace. The gateway ignores the case of an id and spaces around it.
pub(super) fn profile_name(workspace: &str, id: &str) -> Result<String> {
    let id = id.trim().to_ascii_lowercase();
    let id = dns_label(&id)?;
    Ok(match workspace {
        "" => id.to_string(),
        workspace => format!("{}/{id}", dns_label(workspace)?),
    })
}

// Policies

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct SandboxPolicy {
    network_policies: BTreeMap<String, Rule>,
    _version: IgnoredAny,
    _filesystem: IgnoredAny,
    _landlock: IgnoredAny,
    _process: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Rule {
    endpoints: Vec<EndpointField>,
    _name: IgnoredAny,
    // A rule applies only to these programs. It is counted for the whole sandbox.
    _binaries: IgnoredAny,
}

/// The fields that are not read limit what may be sent to the endpoint. See `Policy`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct EndpointField {
    host: String,
    port: Port,
    ports: Vec<Port>,
    allowed_ips: Vec<IgnoredAny>,
    _protocol: IgnoredAny,
    _tls: IgnoredAny,
    _enforcement: IgnoredAny,
    _access: IgnoredAny,
    _rules: IgnoredAny,
    _deny_rules: IgnoredAny,
    _allow_encoded_slash: IgnoredAny,
    _persisted_queries: IgnoredAny,
    _graphql_persisted_queries: IgnoredAny,
    _graphql_max_body_bytes: IgnoredAny,
    _path: IgnoredAny,
    _websocket_credential_rewrite: IgnoredAny,
    _request_body_credential_rewrite: IgnoredAny,
    _advisor_proposed: IgnoredAny,
    _credential_signing: IgnoredAny,
    _signing_service: IgnoredAny,
    _signing_region: IgnoredAny,
    _json_rpc_max_body_bytes: IgnoredAny,
    _mcp: IgnoredAny,
    _credential_binding: IgnoredAny,
    _allow_uninspected_credentials: IgnoredAny,
    _provider_credentialed: IgnoredAny,
    _token_grant_owner: IgnoredAny,
}

/// Protobuf's JSON form has every number as a float.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(try_from = "f64")]
struct Port(u16);

impl TryFrom<f64> for Port {
    type Error = String;

    fn try_from(number: f64) -> std::result::Result<Self, String> {
        let is_port = number.fract() == 0.0 && (0.0..=f64::from(u16::MAX)).contains(&number);
        match is_port {
            true => Ok(Self(number as u16)),
            false => Err(format!("{number} is not a port")),
        }
    }
}

fn read_endpoints(fields: Vec<EndpointField>) -> Result<Vec<Endpoint>> {
    let endpoint = |field: EndpointField| {
        let ports = [field.port].into_iter().chain(field.ports);
        let sets_allowed_ips = !field.allowed_ips.is_empty();
        Endpoint::new(field.host, ports.map(|Port(port)| port), sets_allowed_ips)
    };
    fields.into_iter().map(endpoint).collect()
}

impl SandboxPolicy {
    fn endpoints(self) -> Result<Vec<Endpoint>> {
        let rules = self.network_policies.into_values();
        read_endpoints(rules.flat_map(|rule| rule.endpoints).collect())
    }
}

// Sandboxes

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct CreateSandbox {
    workspace_scope: WorkspaceScope,
    name: String,
    spec: SandboxSpec,
    workload_template: Value,
    service_exposures: Value,
    _labels: IgnoredAny,
    _annotations: IgnoredAny,
    _await_main_process_attachment: IgnoredAny,
    _request_id: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct SandboxSpec {
    policy: Option<SandboxPolicy>,
    providers: Vec<String>,
    _template: SandboxTemplate,
    _log_level: IgnoredAny,
    _environment: IgnoredAny,
    _resource_requirements: IgnoredAny,
    _command: IgnoredAny,
    _tty: IgnoredAny,
    _provider_attachment_epoch: IgnoredAny,
    _restart_policy: IgnoredAny,
}

/// Other fields of a template are refused. A driver's own settings, for one, can mount
/// storage that another sandbox has too.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct SandboxTemplate {
    _image: IgnoredAny,
    _resources: IgnoredAny,
    _user_namespaces: IgnoredAny,
}

impl CreateSandbox {
    fn request(self) -> Result<Request> {
        let sandbox_name = self.workspace_scope.sandbox(&self.name)?;
        if !is_default(&self.workload_template) {
            return error::unresolved("a workload template can bring a policy of its own");
        }
        if !is_default(&self.service_exposures) {
            return error::unresolved(
                "an exposed service answers callers the policy does not name",
            );
        }
        let Some(policy) = self.spec.policy else {
            return error::unresolved(
                "name a policy with --policy. A sandbox created without one takes its policy from \
                 its image later, which nobody decides",
            );
        };
        let mut policy = Policy::from_endpoints(policy.endpoints()?);
        let providers = self.spec.providers.iter();
        let providers = providers.map(|name| self.workspace_scope.provider(name));
        policy.providers = providers.collect::<Result<_>>()?;
        policy.providers.sort();
        policy.providers.dedup();
        Ok(Request::Access {
            sandbox_name,
            creating: true,
            policy,
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct UpdateConfig {
    workspace_scope: WorkspaceScope,
    sandbox: String,
    policy: SandboxPolicy,
    merge_operations: Vec<MergeOperation>,
    global: Value,
    setting_key: Value,
    setting_value: Value,
    delete_setting: Value,
    _expected_resource_version: IgnoredAny,
    _annotations: IgnoredAny,
    _request_id: IgnoredAny,
}

/// A change to a part of a policy. Only `AddRule` can add an endpoint: `AddAllowRules` adds
/// methods and paths to one that the policy has.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum MergeOperation {
    AddRule(AddRule),
    AddDenyRules(IgnoredAny),
    AddAllowRules(IgnoredAny),
    RemoveEndpoint(IgnoredAny),
    RemoveRule(IgnoredAny),
    RemoveBinary(IgnoredAny),
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct AddRule {
    rule: Rule,
    _rule_name: IgnoredAny,
}

impl UpdateConfig {
    fn request(self) -> Result<Request> {
        if !is_default(&self.global) {
            return error::unresolved("a global policy replaces every sandbox's own");
        }
        let settings = [&self.setting_key, &self.setting_value, &self.delete_setting];
        if !settings.into_iter().all(is_default) {
            return error::unresolved("a setting can change how policies are approved");
        }
        let sandbox_name = self.workspace_scope.sandbox(&self.sandbox)?;
        let mut endpoints = self.policy.endpoints()?;
        for operation in self.merge_operations {
            match operation {
                MergeOperation::AddRule(added) => {
                    endpoints.extend(read_endpoints(added.rule.endpoints)?);
                }
                MergeOperation::AddDenyRules(_)
                | MergeOperation::AddAllowRules(_)
                | MergeOperation::RemoveEndpoint(_)
                | MergeOperation::RemoveRule(_)
                | MergeOperation::RemoveBinary(_) => {}
            }
        }
        match endpoints.is_empty() {
            true => Ok(Request::NothingNew),
            false => Ok(Request::Access {
                sandbox_name,
                creating: false,
                policy: Policy::from_endpoints(endpoints),
            }),
        }
    }
}

// Providers

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct AttachProvider {
    workspace_scope: WorkspaceScope,
    sandbox: String,
    provider: String,
    _expected_resource_version: IgnoredAny,
    _request_id: IgnoredAny,
}

impl AttachProvider {
    fn request(self) -> Result<Request> {
        let mut policy = Policy::from_endpoints(Vec::new());
        policy.providers = vec![self.workspace_scope.provider(&self.provider)?];
        Ok(Request::Access {
            sandbox_name: self.workspace_scope.sandbox(&self.sandbox)?,
            creating: false,
            policy,
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct CreateProvider {
    workspace_scope: WorkspaceScope,
    provider: Provider,
    _request_id: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Provider {
    metadata: ProviderMetadata,
    /// The id of the provider's profile.
    r#type: String,
    /// Where the profile is from. Empty for the platform.
    profile_workspace: String,
    _credentials: IgnoredAny,
    _config: IgnoredAny,
    _credential_expiration_times: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ProviderMetadata {
    name: String,
}

impl CreateProvider {
    fn request(self) -> Result<Request> {
        let workspace = self.workspace_scope.name()?;
        let provider = &self.provider;
        if !["", workspace].contains(&provider.profile_workspace.as_str()) {
            return error::unresolved("the provider's profile is of another workspace");
        }
        Ok(Request::Provider {
            provider: self.workspace_scope.provider(&provider.metadata.name)?,
            profile: profile_name(&provider.profile_workspace, &provider.r#type)?,
        })
    }
}

// Provider profiles

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct ImportProfiles {
    workspace_scope: WorkspaceScope,
    profiles: Vec<ProfileItem>,
    _request_id: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct UpdateProfile {
    workspace_scope: WorkspaceScope,
    profile: ProfileItem,
    /// The profile to replace. The gateway refuses one that is not that of `profile`.
    id: String,
    _expected_resource_version: IgnoredAny,
    _request_id: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct ProfileItem {
    profile: Profile,
    _source: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Profile {
    id: String,
    endpoints: Vec<EndpointField>,
    annotations: BTreeMap<String, String>,
    _credentials: Vec<ProfileCredential>,
    _display_name: IgnoredAny,
    _description: IgnoredAny,
    _category: IgnoredAny,
    _binaries: IgnoredAny,
    _inference_capable: IgnoredAny,
    _discovery: IgnoredAny,
    _resource_version: IgnoredAny,
    _source: IgnoredAny,
    _scope: IgnoredAny,
    _files: IgnoredAny,
}

/// A credential may also have a `tokenGrant`. It is refused, since it has the sandbox's
/// supervisor call a service that no endpoint names.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct ProfileCredential {
    _name: IgnoredAny,
    _description: IgnoredAny,
    _env_vars: IgnoredAny,
    _required: IgnoredAny,
    _auth_style: IgnoredAny,
    _header_name: IgnoredAny,
    _query_param: IgnoredAny,
    _refresh: IgnoredAny,
    _path_template: IgnoredAny,
    _stable_placeholder: IgnoredAny,
}

/// A profile is recorded before the gateway checks how large it is.
const MAX_PROFILE_PLACES: usize = 1_000;

impl Profile {
    fn recorded_endpoints(self) -> Result<Vec<RecordedEndpoint>> {
        let endpoints = read_endpoints(self.endpoints)?;
        if endpoints.iter().any(|endpoint| endpoint.sets_allowed_ips) {
            return error::unresolved(
                "a provider profile sets allowed_ips, which lets a name be any address",
            );
        }
        let places: usize = endpoints.iter().map(|endpoint| endpoint.ports.len()).sum();
        if places > MAX_PROFILE_PLACES {
            return error::unresolved(format!(
                "a provider profile names more than {MAX_PROFILE_PLACES} places"
            ));
        }
        Ok(recorded_endpoints(&Policy::from_endpoints(endpoints)))
    }
}

/// The annotation that names the profile on every import. See `import_annotations`.
pub(super) const PROFILE_ANNOTATION: &str = "piecemeal/profile";

impl ImportProfiles {
    fn request(self) -> Result<Request> {
        let mut profiles = Vec::new();
        for item in self.profiles {
            let name = profile_name(&self.workspace_scope.workspace, &item.profile.id)?;
            // Without it the gateway's report would not say which profile it is about.
            if item.profile.annotations.get(PROFILE_ANNOTATION) != Some(&name) {
                return error::unresolved(format!(
                    "the import of {name} lacks its annotation, which this interceptor adds in \
                     the modify_operation phase. Give the gateway the registration that serve \
                     prints"
                ));
            }
            profiles.push((name, item.profile.recorded_endpoints()?));
        }
        Ok(Request::Profiles(profiles))
    }
}

impl UpdateProfile {
    fn request(self) -> Result<Request> {
        let profile = self.profile.profile;
        let workspace = &self.workspace_scope.workspace;
        let name = profile_name(workspace, &profile.id)?;
        if !self.id.is_empty() && profile_name(workspace, &self.id)? != name {
            return error::unresolved("the profile has another id than the one it is to replace");
        }
        Ok(Request::Profiles(vec![(
            name,
            profile.recorded_endpoints()?,
        )]))
    }
}

/// The annotations each profile of an import is to have: its own, and one with its full name.
/// The gateway keeps annotations and includes them in its report, which does not name the
/// workspace otherwise. None for an import that cannot be read, which is refused later.
pub fn import_annotations(operation: &Value) -> Option<Vec<Value>> {
    let import: ImportProfiles = parse(operation).ok()?;
    let annotations = import.profiles.into_iter().map(|item| {
        let name = profile_name(&import.workspace_scope.workspace, &item.profile.id).ok()?;
        let mut annotations = item.profile.annotations;
        annotations.insert(PROFILE_ANNOTATION.to_string(), name);
        serde_json::to_value(annotations).ok()
    });
    annotations.collect()
}

#[cfg(test)]
mod tests;
