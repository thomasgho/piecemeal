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
