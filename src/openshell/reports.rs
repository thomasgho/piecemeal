//! What a gateway reports once it has carried out an operation: its response, in protobuf's
//! JSON form.

use super::requests::{PROFILE_ANNOTATION, profile_name};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub enum Report {
    /// A sandbox, by `WORKSPACE/NAME` and the id the gateway gave it.
    SandboxCreated {
        name: String,
        id: String,
    },
    SandboxDeleted {
        id: String,
    },
    /// The name of each imported profile, and whether it hides one of the platform with the
    /// same id.
    ProfilesImported(Vec<(String, bool)>),
    /// A provider, by `WORKSPACE/NAME`.
    ProviderCreated {
        provider: String,
    },
    /// Nothing that has to be recorded.
    Other,
}

/// Reads the response to an operation. One that lacks something is passed over: what it would
/// have confirmed then stays unconfirmed, which can only lead to more refusals.
pub fn read(method: &str, response: &Value) -> Report {
    let report = match method {
        "CreateSandbox" => parse(response).and_then(SandboxCreated::report),
        "DeleteSandbox" => parse(response).and_then(SandboxDeleted::report),
        "ImportProviderProfiles" => parse(response).and_then(ProfilesImported::report),
        "CreateProvider" => parse(response).and_then(ProviderCreated::report),
        _ => None,
    };
    report.unwrap_or(Report::Other)
}

fn parse<T: DeserializeOwned>(response: &Value) -> Option<T> {
    T::deserialize(response).ok()
}

#[derive(Deserialize)]
struct Metadata {
    workspace: String,
    name: String,
    #[serde(default)]
    id: String,
}

impl Metadata {
    fn full_name(&self) -> Option<String> {
        let is_complete = !self.workspace.is_empty() && !self.name.is_empty();
        is_complete.then(|| format!("{}/{}", self.workspace, self.name))
    }
}

#[derive(Deserialize)]
struct Created {
    metadata: Metadata,
}

#[derive(Deserialize)]
struct SandboxCreated {
    sandbox: Created,
}

impl SandboxCreated {
    fn report(self) -> Option<Report> {
        let metadata = self.sandbox.metadata;
        let name = metadata.full_name()?;
        (!metadata.id.is_empty()).then_some(Report::SandboxCreated {
            name,
            id: metadata.id,
        })
    }
}

#[derive(Deserialize)]
struct ProviderCreated {
    provider: Created,
}

impl ProviderCreated {
    fn report(self) -> Option<Report> {
        let provider = self.provider.metadata.full_name()?;
        Some(Report::ProviderCreated { provider })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SandboxDeleted {
    sandbox_id: String,
    outcome: String,
}

impl SandboxDeleted {
    /// While a deletion is only accepted, the sandbox may still be running.
    fn report(self) -> Option<Report> {
        let is_complete = self.outcome == "DELETION_OUTCOME_COMPLETED";
        let id = self.sandbox_id;
        (is_complete && !id.is_empty()).then_some(Report::SandboxDeleted { id })
    }
}

#[derive(Deserialize)]
struct ProfilesImported {
    imported: bool,
    #[serde(default)]
    profiles: Vec<ImportedProfile>,
    #[serde(default)]
    diagnostics: Vec<Diagnostic>,
}

#[derive(Deserialize)]
struct ImportedProfile {
    id: String,
    #[serde(default)]
    annotations: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Diagnostic {
    #[serde(default)]
    profile_id: String,
}

impl ProfilesImported {
    fn report(self) -> Option<Report> {
        // The gateway has one warning for an import: that the profile hides another. One whose
        // profile cannot be told is taken to be about each.
        let hides = |id: &String| {
            let mut warned = self.diagnostics.iter();
            warned
                .any(|found| profile_name("", &found.profile_id).map_or(true, |found| found == *id))
        };
        // The response does not name the workspace. The annotation does, which this
        // interceptor had the gateway add to the request.
        let imported = |profile: &ImportedProfile| {
            let name = profile.annotations.get(PROFILE_ANNOTATION)?;
            let id = profile_name("", &profile.id).ok()?;
            let is_same = name.rsplit('/').next() == Some(&id);
            is_same.then(|| (name.clone(), hides(&id)))
        };
        let profiles = self.profiles.iter().filter_map(imported).collect();
        self.imported.then_some(Report::ProfilesImported(profiles))
    }
}

#[cfg(test)]
mod tests {
    use super::super::requests::PROFILE_ANNOTATION;
    use super::{Report, read};
    use serde_json::{Value, json};

    #[test]
    fn an_import_is_known_by_its_annotation() {
        let profile = |fields: Value| {
            let mut profile = json!({"id": "GitHub", "displayName": "GitHub"});
            let fields = fields.as_object().unwrap().clone();
            profile.as_object_mut().unwrap().extend(fields);
            profile
        };
        let annotated = |name: &str| profile(json!({"annotations": {PROFILE_ANNOTATION: name}}));
        let import = |fields: Value| {
            let mut response = json!({"imported": true, "profiles": [annotated("team/github")]});
            let fields = fields.as_object().unwrap().clone();
            response.as_object_mut().unwrap().extend(fields);
            read("ImportProviderProfiles", &response)
        };
        let imported = |hides| Report::ProfilesImported(vec![("team/github".into(), hides)]);
        assert_eq!(import(json!({})), imported(false));
        let warning = json!([{"field": "id", "severity": "warning", "profileId": "GitHub"}]);
        assert_eq!(import(json!({"diagnostics": warning})), imported(true));
        for (id, hides) in [("github", true), ("", true), ("other", false)] {
            let warning = json!([{"profileId": id}]);
            assert_eq!(
                import(json!({"diagnostics": warning})),
                imported(hides),
                "{id}"
            );
        }
        for other in [profile(json!({})), annotated("team/other")] {
            let read = import(json!({"profiles": [other]}));
            assert_eq!(read, Report::ProfilesImported(vec![]));
        }
        assert_eq!(import(json!({"imported": false})), Report::Other);
    }

    #[test]
    fn a_report_that_lacks_a_name_or_an_id_is_passed_over() {
        let metadata = json!({"id": "id-1", "name": "mine", "workspace": "team"});
        let sandbox =
            |metadata: &Value| read("CreateSandbox", &json!({"sandbox": {"metadata": metadata}}));
        let created = Report::SandboxCreated {
            name: "team/mine".into(),
            id: "id-1".into(),
        };
        assert_eq!(sandbox(&metadata), created);
        for field in ["id", "name", "workspace"] {
            let mut lacking = metadata.clone();
            lacking[field] = json!("");
            assert_eq!(sandbox(&lacking), Report::Other, "{field}");
        }
        let provider = |metadata: &Value| {
            read(
                "CreateProvider",
                &json!({"provider": {"metadata": metadata}}),
            )
        };
        let created = Report::ProviderCreated {
            provider: "team/mine".into(),
        };
        assert_eq!(provider(&metadata), created);
        assert_eq!(provider(&json!({})), Report::Other);

        let deletion = |outcome: &str| {
            read(
                "DeleteSandbox",
                &json!({"sandboxId": "id-1", "outcome": outcome}),
            )
        };
        let deleted = Report::SandboxDeleted { id: "id-1".into() };
        assert_eq!(deletion("DELETION_OUTCOME_COMPLETED"), deleted);
        assert_eq!(deletion("DELETION_OUTCOME_ACCEPTED"), Report::Other);
        assert_eq!(read("StopSandbox", &json!({})), Report::Other);
    }
}
