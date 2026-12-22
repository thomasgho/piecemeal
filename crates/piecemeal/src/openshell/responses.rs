use super::requests::{PROFILE_ANNOTATION, profile_name};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub enum Report {
    SandboxCreated { name: String, id: String },
    SandboxDeleted { id: String },
    ProfilesImported(Vec<(String, bool)>),
    ProviderCreated { provider: String },
    Other,
}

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

/// The id of a sandbox whose deletion was only accepted: nothing reports when it is done.
pub fn accepted_deletion(method: &str, response: &Value) -> Option<String> {
    let deleted: SandboxDeleted = parse(response).filter(|_| method == "DeleteSandbox")?;
    let is_accepted = deleted.outcome == "DELETION_OUTCOME_ACCEPTED";
    (is_accepted && !deleted.sandbox_id.is_empty()).then_some(deleted.sandbox_id)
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
        let hides = |id: &String| {
            self.diagnostics
                .iter()
                .any(|found| profile_name("", &found.profile_id).map_or(true, |found| found == *id))
        };
        let profiles = self
            .profiles
            .iter()
            .filter_map(|profile| {
                let name = profile.annotations.get(PROFILE_ANNOTATION)?;
                let id = profile_name("", &profile.id).ok()?;
                let is_same = name.rsplit('/').next() == Some(&id);
                is_same.then(|| (name.clone(), hides(&id)))
            })
            .collect();
        self.imported.then_some(Report::ProfilesImported(profiles))
    }
}

#[cfg(test)]
mod tests {
    use super::super::requests::PROFILE_ANNOTATION;
    use super::{Report, read};
    use serde_json::{Value, json};

    #[test]
    fn reads_import_reports() {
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
    fn ignores_incomplete_reports() {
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

        let accepted = |method: &str, outcome: &str| {
            let response = json!({"sandboxId": "id-1", "outcome": outcome});
            super::accepted_deletion(method, &response)
        };
        let id = Some("id-1".to_string());
        assert_eq!(accepted("DeleteSandbox", "DELETION_OUTCOME_ACCEPTED"), id);
        assert_eq!(
            accepted("DeleteSandbox", "DELETION_OUTCOME_COMPLETED"),
            None
        );
        assert_eq!(accepted("StopSandbox", "DELETION_OUTCOME_ACCEPTED"), None);
    }
}
