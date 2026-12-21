//! What a gateway reports once it has carried out an operation: its response, in protobuf's
//! JSON form.

use super::requests::{PROFILE_ANNOTATION, profile_name};
use serde_json::Value;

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

pub fn read(method: &str, response: &Value) -> Report {
    let report = match method {
        "CreateSandbox" => sandbox_created(response),
        "DeleteSandbox" => sandbox_deleted(response),
        "ImportProviderProfiles" => profiles_imported(response),
        "CreateProvider" => provider_created(response),
        _ => None,
    };
    report.unwrap_or(Report::Other)
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

/// `WORKSPACE/NAME` of what a response holds the metadata of.
fn full_name(metadata: &Value) -> Option<String> {
    let (workspace, name) = (text(&metadata["workspace"])?, text(&metadata["name"])?);
    Some(format!("{workspace}/{name}"))
}

fn sandbox_created(response: &Value) -> Option<Report> {
    let metadata = &response["sandbox"]["metadata"];
    Some(Report::SandboxCreated {
        name: full_name(metadata)?,
        id: text(&metadata["id"])?.to_string(),
    })
}

/// A deletion counts only once it is complete. While it is only accepted, the sandbox may
/// still be running.
fn sandbox_deleted(response: &Value) -> Option<Report> {
    let is_complete = response["outcome"] == "DELETION_OUTCOME_COMPLETED";
    let id = text(&response["sandboxId"]).filter(|_| is_complete)?;
    Some(Report::SandboxDeleted { id: id.to_string() })
}

fn profiles_imported(response: &Value) -> Option<Report> {
    if response["imported"] != true {
        return None;
    }
    let items = |name: &str| response[name].as_array().into_iter().flatten();
    // The response does not name the workspace. The annotation, which this interceptor had
    // the gateway add to the request, does.
    let imported = |profile: &Value| {
        let name = profile["annotations"][PROFILE_ANNOTATION].as_str()?;
        let id = profile_name("", profile["id"].as_str()?).ok()?;
        if name.rsplit('/').next() != Some(&id) {
            return None;
        }
        // The gateway has one warning for an import: that the profile hides another.
        let hides = items("diagnostics").any(|warning| warning["profileId"] == profile["id"]);
        Some((name.to_string(), hides))
    };
    let imported = items("profiles").filter_map(imported).collect();
    Some(Report::ProfilesImported(imported))
}

fn provider_created(response: &Value) -> Option<Report> {
    let provider = full_name(&response["provider"]["metadata"])?;
    Some(Report::ProviderCreated { provider })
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
