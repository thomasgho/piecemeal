//! Every field of an OpenShell request is named here, as the schema of each release in
//! third_party/openshell has it; an unknown one is an error. Fields with a leading underscore
//! cannot widen what a sandbox reaches, and those of type `Refused` are refused when present.

use super::events::{RecordedEndpoint, recorded_endpoints};
use super::{Endpoint, Policy};
use crate::error::{self, Error, Result};
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Access {
        sandbox_name: String,
        creating: bool,
        policy: Policy,
    },
    Profiles(Vec<(String, Vec<RecordedEndpoint>)>),
    Provider {
        provider: String,
        profile: String,
    },
    NothingNew,
}

pub fn read(method: &str, operation: &Value) -> Result<Request> {
    let request = match method {
        "CreateSandbox" => parse(operation).and_then(CreateSandbox::request),
        "UpdateConfig" => parse(operation).and_then(UpdateConfig::request),
        "AttachSandboxProvider" => parse(operation).and_then(AttachProvider::request),
        "ImportProviderProfiles" => parse(operation).and_then(ImportProfiles::request),
        "UpdateProviderProfiles" => parse(operation).and_then(UpdateProfile::request),
        "CreateProvider" => parse(operation).and_then(CreateProvider::request),
        "SubmitPolicyAnalysis" => parse(operation).and_then(PolicyAnalysis::request),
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

type Refused = Option<IgnoredAny>;

fn refuse(fields: &[(&Refused, &str)]) -> Result<()> {
    match fields.iter().find(|(field, _)| field.is_some()) {
        Some((_, reason)) => error::unresolved(*reason),
        None => Ok(()),
    }
}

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
    all_workspaces: Refused,
}

impl WorkspaceScope {
    /// The workspace named, or "" for the platform's, as profiles may be.
    fn named(&self) -> Result<&str> {
        let every = "the operation is for every workspace, so it names no sandbox's own";
        refuse(&[(&self.all_workspaces, every)])?;
        Ok(&self.workspace)
    }

    fn name(&self) -> Result<&str> {
        match self.named()? {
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

    fn provider(&self, name: &str) -> Result<String> {
        if name.is_empty() {
            return error::unresolved(
                "the operation names no provider, so the gateway would choose one",
            );
        }
        if name.len() <= 253
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            Ok(format!("{}/{name}", self.name()?))
        } else {
            error::unresolved(format!(
                "{name:?} is not a provider's name this version reads"
            ))
        }
    }
}

fn dns_label(name: &str) -> Result<&str> {
    let is_plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let inner = name.bytes().all(|c| is_plain(c) || c == b'-');
    let ends = [name.bytes().next(), name.bytes().last()];
    let ends = ends.into_iter().all(|c| c.is_some_and(is_plain));
    if name.len() <= 63 && inner && ends {
        Ok(name)
    } else {
        error::unresolved(format!("{name:?} is not a name a gateway gives out"))
    }
}

pub(super) fn profile_name(workspace: &str, id: &str) -> Result<String> {
    let id = id.trim().to_ascii_lowercase();
    let id = dns_label(&id)?;
    Ok(match workspace {
        "" => id.to_string(),
        workspace => format!("{}/{id}", dns_label(workspace)?),
    })
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct SandboxPolicy {
    network_policies: BTreeMap<String, Rule>,
    cedar_policy: Refused,
    endpoint_settings: Refused,
    network_middlewares: Refused,
    provider_credential_rules: Refused,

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
    _binaries: IgnoredAny,
}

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
    _forward_request_id: IgnoredAny,
    _forward_trace_context: IgnoredAny,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(try_from = "f64")]
struct Port(u16);

impl TryFrom<f64> for Port {
    type Error = String;

    fn try_from(number: f64) -> std::result::Result<Self, String> {
        let is_port = number.fract() == 0.0 && (0.0..=f64::from(u16::MAX)).contains(&number);
        if is_port {
            Ok(Self(number as u16))
        } else {
            Err(format!("{number} is not a port"))
        }
    }
}

fn read_endpoints(fields: Vec<EndpointField>) -> Result<Vec<Endpoint>> {
    fields
        .into_iter()
        .map(|field| {
            let ports = [field.port].into_iter().chain(field.ports);
            let sets_allowed_ips = !field.allowed_ips.is_empty();
            Endpoint::new(field.host, ports.map(|Port(port)| port), sets_allowed_ips)
        })
        .collect()
}

impl SandboxPolicy {
    fn endpoints(self) -> Result<Vec<Endpoint>> {
        refuse(&[
            (
                &self.cedar_policy,
                "a Cedar policy decides access, and this version does not read one",
            ),
            (
                &self.endpoint_settings,
                "endpoint settings go with a Cedar policy, which this version does not read",
            ),
            (
                &self.network_middlewares,
                "a network middleware can send traffic where no rule names",
            ),
            (
                &self.provider_credential_rules,
                "provider credential rules are the gateway's own, not a request's",
            ),
        ])?;
        let rules = self.network_policies.into_values();
        read_endpoints(rules.flat_map(|rule| rule.endpoints).collect())
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct CreateSandbox {
    workspace_scope: WorkspaceScope,
    name: String,
    spec: SandboxSpec,
    workload_template: Value,
    service_exposures: Value,
    parent: Refused,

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
    template: SandboxTemplate,
    _log_level: IgnoredAny,
    _environment: IgnoredAny,
    _resource_requirements: IgnoredAny,
    _command: IgnoredAny,
    _tty: IgnoredAny,
    _provider_attachment_epoch: IgnoredAny,
    _restart_policy: IgnoredAny,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct SandboxTemplate {
    runtime_class_name: Refused,
    agent_socket: Refused,
    labels: Refused,
    annotations: Refused,
    environment: Refused,
    driver_config: Refused,

    _image: IgnoredAny,
    _resources: IgnoredAny,
    _user_namespaces: IgnoredAny,
}

impl SandboxTemplate {
    fn check(&self) -> Result<()> {
        let reason = "a template may set an image, resources and user namespaces, and nothing \
                      else this version reads: the rest can change how the sandbox runs";
        let fields = [
            &self.runtime_class_name,
            &self.agent_socket,
            &self.labels,
            &self.annotations,
            &self.environment,
            &self.driver_config,
        ];
        refuse(&fields.map(|field| (field, reason)))
    }
}

impl CreateSandbox {
    fn request(self) -> Result<Request> {
        let sandbox_name = self.workspace_scope.sandbox(&self.name)?;
        refuse(&[(
            &self.parent,
            "a child sandbox follows its parent's policy and runs what its parent asks, which \
             this version does not track",
        )])?;
        self.spec.template.check()?;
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
        policy.providers = self
            .spec
            .providers
            .iter()
            .map(|name| self.workspace_scope.provider(name))
            .collect::<Result<_>>()?;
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
        if endpoints.is_empty() {
            Ok(Request::NothingNew)
        } else {
            Ok(Request::Access {
                sandbox_name,
                creating: false,
                policy: Policy::from_endpoints(endpoints),
            })
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct PolicyAnalysis {
    proposed_chunks: Refused,

    _workspace_scope: IgnoredAny,
    _summaries: IgnoredAny,
    _analysis_mode: IgnoredAny,
    _name: IgnoredAny,
    _network_activity_summaries: IgnoredAny,
}

impl PolicyAnalysis {
    /// What a sandbox saw is recorded; only a proposed rule can be put in force.
    fn request(self) -> Result<Request> {
        let proposed = "the gateway can put a proposed rule in force without another call";
        refuse(&[(&self.proposed_chunks, proposed)])?;
        Ok(Request::NothingNew)
    }
}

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
    r#type: String,
    profile_workspace: String,
    credential_handles: Refused,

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
        let handles = "credential handles are the gateway's own, not a request's";
        refuse(&[(&provider.credential_handles, handles)])?;
        if !["", workspace].contains(&provider.profile_workspace.as_str()) {
            return error::unresolved("the provider's profile is of another workspace");
        }
        Ok(Request::Provider {
            provider: self.workspace_scope.provider(&provider.metadata.name)?,
            profile: profile_name(&provider.profile_workspace, &provider.r#type)?,
        })
    }
}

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
    credentials: Vec<ProfileCredential>,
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

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct ProfileCredential {
    token_grant: Refused,
    token_grant_owners: Refused,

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

const MAX_PROFILE_PLACES: usize = 1_000;

impl Profile {
    fn recorded_endpoints(self) -> Result<Vec<RecordedEndpoint>> {
        let grant =
            "a token grant sends a credential to a token endpoint the profile does not list";
        for credential in &self.credentials {
            refuse(&[
                (&credential.token_grant, grant),
                (&credential.token_grant_owners, grant),
            ])?;
        }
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

pub(super) const PROFILE_ANNOTATION: &str = "piecemeal/profile";

impl ImportProfiles {
    fn request(self) -> Result<Request> {
        let mut profiles = Vec::new();
        let workspace = self.workspace_scope.named()?;
        for item in self.profiles {
            let name = profile_name(workspace, &item.profile.id)?;
            if item.profile.annotations.get(PROFILE_ANNOTATION) != Some(&name) {
                return error::unresolved(format!(
                    "the import of {name} lacks its annotation, which this interceptor adds in \
                     the modify_operation phase. Give the gateway the gateway.toml that piecemeal \
                     serve writes"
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
        let workspace = self.workspace_scope.named()?;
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

pub fn import_annotations(operation: &Value) -> Option<Vec<Value>> {
    let import: ImportProfiles = parse(operation).ok()?;
    let annotations = import.profiles.into_iter().map(|item| {
        let workspace = import.workspace_scope.named().ok()?;
        let name = profile_name(workspace, &item.profile.id).ok()?;
        let mut annotations = item.profile.annotations;
        annotations.insert(PROFILE_ANNOTATION.to_string(), name);
        serde_json::to_value(annotations).ok()
    });
    annotations.collect()
}

/// Marks an import that only an interceptor answers: a gateway refuses the id itself. It proves
/// which gateway was asked, since the wrong one would list no sandboxes at all.
pub(super) const PROBE_PREFIX: &str = "piecemeal:";

/// The id of a probe: one profile, whose id has the prefix.
pub fn probe(operation: &Value) -> Option<&str> {
    let [item] = operation.get("profiles")?.as_array()?.as_slice() else {
        return None;
    };
    let id = item.pointer("/profile/id")?.as_str()?;
    id.starts_with(PROBE_PREFIX).then_some(id)
}

#[cfg(test)]
mod tests;
