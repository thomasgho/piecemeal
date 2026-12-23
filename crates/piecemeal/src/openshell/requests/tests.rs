use super::{PROFILE_ANNOTATION, Request, import_annotations, read};
use crate::error::{ErrorKind, Result};
use crate::openshell::events::RecordedEndpoint;
use serde_json::{Value, json};

const RECORDED: [&str; 7] = [
    "create-without-policy",
    "create-with-policy",
    "update-bootstrap",
    "update-add-rule",
    "update-remove-endpoint",
    "update-policy",
    "update-from-sandbox",
];

fn recorded(name: &str) -> (String, Value) {
    let text = match name {
        "create-without-policy" => {
            include_str!("../../../tests/fixtures/openshell/create-without-policy.json")
        }
        "update-bootstrap" => {
            include_str!("../../../tests/fixtures/openshell/update-bootstrap.json")
        }
        "update-add-rule" => include_str!("../../../tests/fixtures/openshell/update-add-rule.json"),
        "update-remove-endpoint" => {
            include_str!("../../../tests/fixtures/openshell/update-remove-endpoint.json")
        }
        "update-policy" => include_str!("../../../tests/fixtures/openshell/update-policy.json"),
        "create-with-policy" => {
            include_str!("../../../tests/fixtures/openshell/create-with-policy.json")
        }
        "update-from-sandbox" => {
            include_str!("../../../tests/fixtures/openshell/update-from-sandbox.json")
        }
        _ => panic!("{name}"),
    };
    let call: Value = serde_json::from_str(text).unwrap();
    let method = call["method"].as_str().unwrap().to_string();
    (method, call["operation"].clone())
}

type Endpoint = (String, Vec<u16>, bool);

fn granted(proposal: Request) -> (String, bool, Vec<Endpoint>) {
    let Request::Access {
        sandbox_name: sandbox,
        creating,
        policy,
    } = proposal
    else {
        panic!("expected a grant");
    };
    (
        sandbox,
        creating,
        policy
            .endpoints
            .into_iter()
            .map(|endpoint| (endpoint.host, endpoint.ports, endpoint.sets_allowed_ips))
            .collect(),
    )
}

fn reason(result: Result<Request>) -> String {
    match result {
        Err(error) if error.kind() == ErrorKind::Unresolved => error.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn reads_recorded_requests() {
    let host = |name: &str| (name.to_string(), vec![443], false);

    let (method, operation) = recorded("update-add-rule");
    assert_eq!(
        granted(read(&method, &operation).unwrap()),
        ("default/spike-n".into(), false, vec![host("example.com")])
    );

    let (method, operation) = recorded("update-policy");
    let (sandbox, _, mut reached) = granted(read(&method, &operation).unwrap());
    reached.sort();
    let expected = [
        "example.com",
        "five.example.org",
        "one.example.org",
        "three.example.org",
    ];
    assert_eq!(sandbox, "default/spike-n");
    assert_eq!(reached, expected.map(host));

    for name in ["update-bootstrap", "update-remove-endpoint"] {
        let (method, operation) = recorded(name);
        assert!(
            matches!(read(&method, &operation), Ok(Request::NothingNew)),
            "{name}"
        );
    }

    let (method, operation) = recorded("create-with-policy");
    let (sandbox, creating, mut reached) = granted(read(&method, &operation).unwrap());
    reached.sort();
    let expected = [
        "customers.internal.test",
        "docs.internal.test",
        "inference.internal.test",
    ];
    assert_eq!((sandbox.as_str(), creating), ("default/writer", true));
    assert_eq!(reached, expected.map(host));

    let (method, operation) = recorded("update-from-sandbox");
    let (sandbox, creating, reached) = granted(read(&method, &operation).unwrap());
    assert_eq!((sandbox.as_str(), creating), ("default/reader", false));
    assert_eq!(reached, [host("docs.internal.test")]);

    let (method, operation) = recorded("create-without-policy");
    assert!(reason(read(&method, &operation)).contains("name a policy with --policy"));
}

fn objects(value: &Value, at: String, found: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            for (name, field) in fields {
                objects(field, format!("{at}/{name}"), found);
            }
            found.push(at);
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                objects(item, format!("{at}/{index}"), found);
            }
        }
        _ => {}
    }
}

#[test]
fn rejects_unknown_fields_everywhere() {
    let mut passed = std::collections::BTreeSet::new();
    let mut tried = 0;
    for name in RECORDED {
        let (method, operation) = recorded(name);
        let mut places = Vec::new();
        objects(&operation, String::new(), &mut places);
        for place in places {
            let mut changed = operation.clone();
            let object = changed.pointer_mut(&place).unwrap();
            object["newField"] = json!({"any": 1.0});
            tried += 1;
            if read(&method, &changed).is_ok() {
                passed.insert(place);
            }
        }
    }
    assert!(tried >= 60, "{tried}");
    let ignored = |place: &String| {
        let parts = [
            "filesystem",
            "landlock",
            "process",
            "binaries",
            "rules",
            "labels",
        ];
        let merges = ["removeEndpoint", "removeRule", "removeBinary"];
        place
            .split('/')
            .any(|part| parts.contains(&part) || merges.contains(&part))
    };
    let unexpected: Vec<_> = passed.iter().filter(|place| !ignored(place)).collect();
    assert_eq!(unexpected, Vec::<&String>::new());
}

fn create(spec: Value) -> Value {
    json!({"name": "writer", "workspaceScope": {"workspace": "team"}, "spec": spec})
}

fn rules(endpoint: Value) -> Value {
    json!({"version": 1.0, "networkPolicies": {"r": {"name": "r", "endpoints": [endpoint]}}})
}

#[test]
fn reads_new_sandbox() {
    let endpoint = json!({"host": "docs.internal.test", "port": 443.0, "ports": [443.0, 8443.0],
        "allowedIps": ["10.0.0.0/8"], "protocol": "rest", "access": "read-only"});
    let created = read("CreateSandbox", &create(json!({"policy": rules(endpoint)})));
    assert_eq!(
        granted(created.unwrap()),
        (
            "team/writer".into(),
            true,
            vec![("docs.internal.test".into(), vec![443, 8443], true)]
        )
    );
    let idle = read(
        "CreateSandbox",
        &create(json!({"policy": {"version": 1.0}})),
    );
    assert_eq!(granted(idle.unwrap()).2, vec![]);
}

#[test]
fn rejects_unsupported_requests() {
    let policy = rules(json!({"host": "a.test", "port": 443.0}));
    let with = |change: fn(&mut Value)| {
        let mut operation = create(json!({"policy": policy.clone()}));
        change(&mut operation);
        operation
    };
    for (operation, expected) in [
        (with(|o| o["name"] = json!("")), "names no sandbox"),
        (
            with(|o| o["workspaceScope"] = json!({})),
            "names no workspace",
        ),
        (
            with(|o| o["workspaceScope"] = json!({"id": "w"})),
            "unknown field `id`",
        ),
        (
            with(|o| o["workloadTemplate"] = json!("t")),
            "workload template",
        ),
        (
            with(|o| o["serviceExposures"] = json!([{"port": 80.0}])),
            "exposed service",
        ),
        (
            with(|o| o["spec"]["providers"] = json!([""])),
            "names no provider",
        ),
        (
            with(|o| o["spec"]["providers"] = json!(["a/b"])),
            "\"a/b\" is not a provider's name",
        ),
        (
            with(|o| o["spec"]["gpu"] = json!(true)),
            "unknown field `gpu`",
        ),
        (with(|o| o["later"] = json!(1.0)), "unknown field `later`"),
        (
            with(|o| o["spec"]["policy"]["networkMiddlewares"] = json!({"m": {}})),
            "a network middleware",
        ),
        (
            with(|o| o["spec"]["policy"]["providerCredentialRules"] = json!({})),
            "provider credential rules are the gateway's own",
        ),
        (
            with(|o| o["spec"]["policy"]["networkPolicies"] = json!([])),
            "expected a map",
        ),
        (
            with(|o| o["spec"]["policy"]["networkPolicies"]["r"]["egress"] = json!(1.0)),
            "unknown field `egress`",
        ),
        (
            with(|o| {
                o["spec"]["policy"]["networkPolicies"]["r"]["endpoints"][0]["via"] = json!("x")
            }),
            "unknown field `via`",
        ),
        (
            with(|o| {
                o["spec"]["policy"]["networkPolicies"]["r"]["endpoints"][0]["host"] = json!(7.0)
            }),
            "expected a string",
        ),
        (
            with(|o| {
                o["spec"]["policy"]["networkPolicies"]["r"]["endpoints"][0]["port"] = json!(0.0)
            }),
            "names no port",
        ),
        (
            with(|o| {
                o["spec"]["policy"]["networkPolicies"]["r"]["endpoints"][0]["port"] = json!(443.5)
            }),
            "is not a port",
        ),
        (
            with(|o| {
                o["spec"]["policy"]["networkPolicies"]["r"]["endpoints"][0]["ports"] =
                    json!([70000.0])
            }),
            "is not a port",
        ),
        (with(|o| o["spec"] = json!("x")), "expected struct"),
        (json!([]), "names no sandbox"),
    ] {
        let found = reason(read("CreateSandbox", &operation));
        assert!(found.contains(expected), "{expected}: {found}");
    }

    let update = |fields: Value| {
        let mut operation = json!({"sandbox": "writer", "workspaceScope": {"workspace": "team"}});
        operation
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        operation
    };
    for (fields, expected) in [
        (json!({"global": true, "policy": policy}), "global policy"),
        (json!({"settingKey": "proposal_approval_mode"}), "a setting"),
        (json!({"deleteSetting": true}), "a setting"),
        (json!({"sandbox": "", "policy": policy}), "names no sandbox"),
        (
            json!({"mergeOperations": [{"replaceAll": {}}]}),
            "unknown variant `replaceAll`",
        ),
        (
            json!({"mergeOperations": [{"addRule": {}, "removeRule": {}}]}),
            "expected map with a single key",
        ),
        (
            json!({"mergeOperations": [{"addRule": {"rule": {"hosts": []}}}]}),
            "unknown field `hosts`",
        ),
        (json!({"mergeOperations": {}}), "expected a sequence"),
        (json!({"dryRun": true}), "unknown field `dryRun`"),
    ] {
        let found = reason(read("UpdateConfig", &update(fields)));
        assert!(found.contains(expected), "{expected}: {found}");
    }
    let narrowed = update(json!({"mergeOperations": [
        {"removeRule": {"ruleName": "r"}}, {"removeBinary": {}}, {"addDenyRules": {}}, {"addAllowRules": {}}
    ]}));
    assert!(matches!(
        read("UpdateConfig", &narrowed),
        Ok(Request::NothingNew)
    ));
    assert!(matches!(
        read("UpdateConfig", &update(json!({}))),
        Ok(Request::NothingNew)
    ));
    for method in ["ExposeService", "DeleteSandbox", ""] {
        assert!(reason(read(method, &json!({}))).contains("not an operation this version decides"));
    }
}

#[test]
fn rejects_access_outside_policy() {
    let policy = rules(json!({"host": "a.test", "port": 443.0}));
    let created = |change: fn(&mut Value)| {
        let mut operation = create(json!({"policy": policy.clone()}));
        change(&mut operation);
        reason(read("CreateSandbox", &operation))
    };
    for (found, expected) in [
        (
            created(|o| o["workspaceScope"] = json!({"allWorkspaces": {}})),
            "for every workspace",
        ),
        (
            created(|o| o["spec"]["template"] = json!({"driverConfig": {"podman": {}}})),
            "a template may set an image",
        ),
        (
            created(|o| o["spec"]["template"] = json!({"agentSocket": "/run/agent.sock"})),
            "a template may set an image",
        ),
        (
            created(|o| o["spec"]["policy"]["cedarPolicy"] = json!({"text": "permit"})),
            "a Cedar policy decides access",
        ),
        (
            created(|o| o["spec"]["policy"]["endpointSettings"] = json!([])),
            "endpoint settings go with a Cedar policy",
        ),
        (
            created(|o| o["serviceExposures"] = json!([{}])),
            "exposed service",
        ),
        (
            created(|o| o["workloadTemplate"] = json!(7.0)),
            "workload template",
        ),
    ] {
        assert!(found.contains(expected), "{expected}: {found}");
    }
    let plain = json!({"policy": {"version": 1.0}, "template": {"image": "fedora:43"}});
    assert!(read("CreateSandbox", &create(plain)).is_ok());

    let updated = |fields: Value| {
        let mut operation = json!({"sandbox": "writer", "workspaceScope": {"workspace": "team"}});
        let fields = fields.as_object().unwrap().clone();
        operation.as_object_mut().unwrap().extend(fields);
        read("UpdateConfig", &operation)
    };
    let setting = updated(json!({"settingValue": {"stringValue": "auto"}}));
    assert!(reason(setting).contains("a setting"));
    let global = updated(json!({"global": 1.0, "policy": policy}));
    assert!(reason(global).contains("global policy"));

    let named = |workspace: &str, name: &str| {
        let operation = json!({"sandbox": name, "workspaceScope": {"workspace": workspace},
            "policy": policy});
        read("UpdateConfig", &operation)
    };
    assert_eq!(
        granted(named("team", "writer-2").unwrap()).0,
        "team/writer-2"
    );
    for (workspace, name) in [
        ("a/b", "c"),
        ("a", "b/c"),
        ("a", "x:2"),
        ("a", "Old"),
        ("a", "-x"),
        ("a", "x-"),
        ("a", "x.y"),
        ("a", &"x".repeat(64)),
    ] {
        let refused = reason(named(workspace, name));
        assert!(
            refused.contains("is not a name a gateway gives out"),
            "{refused}"
        );
    }
}

fn github(fields: Value) -> Value {
    let mut profile = json!({
        "id": "github",
        "displayName": "GitHub",
        "category": "PROVIDER_PROFILE_CATEGORY_OTHER",
        "credentials": [{"name": "token", "envVars": ["TOKEN"], "authStyle": "bearer"}],
        "endpoints": [{"host": "API.github.test.", "port": 443.0, "access": "x"}],
        "binaries": [{"path": "/usr/bin/gh"}],
    });
    let fields = fields.as_object().unwrap().clone();
    profile.as_object_mut().unwrap().extend(fields);
    profile
}

fn reached(host: &str) -> RecordedEndpoint {
    RecordedEndpoint {
        host: host.into(),
        ports: vec![443],
    }
}

#[test]
fn reads_provider_requests() {
    let team = json!({"workspace": "team"});
    let item = json!({"profile": github(json!({"id": " GitHub "})), "source": "g.yaml"});
    let import = |fields: Value| {
        let mut operation = json!({"profiles": [item.clone()]});
        let fields = fields.as_object().unwrap().clone();
        operation.as_object_mut().unwrap().extend(fields);
        for (index, annotations) in import_annotations(&operation)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            operation["profiles"][index]["profile"]["annotations"] = annotations.clone();
        }
        read("ImportProviderProfiles", &operation)
    };
    let expected =
        |name: &str| Request::Profiles(vec![(name.into(), vec![reached("api.github.test")])]);
    assert_eq!(import(json!({})), Ok(expected("github")));
    let scoped = import(json!({"workspaceScope": team}));
    assert_eq!(scoped, Ok(expected("team/github")));
    let replaced = json!({"workspaceScope": team, "id": "github", "profile": item,
        "expectedResourceVersion": "3"});
    let replaced = read("UpdateProviderProfiles", &replaced);
    assert_eq!(replaced, Ok(expected("team/github")));
    let other = json!({"workspaceScope": team, "id": "gitlab", "profile": item});
    assert!(reason(read("UpdateProviderProfiles", &other)).contains("another id than the one"));

    for label in [
        json!({}),
        json!({PROFILE_ANNOTATION: "github"}),
        json!({PROFILE_ANNOTATION: "other/github"}),
    ] {
        let item = json!({"profile": github(json!({"annotations": label}))});
        let operation = json!({"profiles": [item], "workspaceScope": team});
        let found = reason(read("ImportProviderProfiles", &operation));
        assert!(
            found.contains("import of team/github lacks its annotation"),
            "{found}"
        );
        let expected = json!([{PROFILE_ANNOTATION: "team/github"}]);
        assert_eq!(json!(import_annotations(&operation).unwrap()), expected);
    }
    let kept = json!({"profiles": [{"profile": github(json!({"annotations": {"own": "1"}}))}]});
    assert_eq!(
        json!(import_annotations(&kept).unwrap()),
        json!([{"own": "1", PROFILE_ANNOTATION: "github"}])
    );

    let provider = |fields: Value| {
        let mut provider = json!({"metadata": {"name": "Mine_1"}, "type": "GitHub"});
        let fields = fields.as_object().unwrap().clone();
        provider.as_object_mut().unwrap().extend(fields);
        let operation = json!({"workspaceScope": team, "provider": provider});
        read("CreateProvider", &operation)
    };
    let expected = |kind: &str| Request::Provider {
        provider: "team/Mine_1".into(),
        profile: kind.into(),
    };
    assert_eq!(provider(json!({})), Ok(expected("github")));
    let scoped = provider(json!({"profileWorkspace": "team"}));
    assert_eq!(scoped, Ok(expected("team/github")));

    let attached = json!({"workspaceScope": team, "sandbox": "box", "provider": "Mine_1"});
    let attached = read("AttachSandboxProvider", &attached).unwrap();
    let Request::Access {
        sandbox_name: sandbox,
        creating: false,
        policy,
    } = attached
    else {
        panic!("{attached:?}");
    };
    assert_eq!((sandbox.as_str(), policy.endpoints), ("team/box", vec![]));
    assert_eq!(policy.providers, ["team/Mine_1"]);

    for (found, expected) in [
        (
            import(json!({"workspaceScope": {"allWorkspaces": {}}})),
            "for every workspace",
        ),
        (import(json!({"profiles": {}})), "expected a sequence"),
        (
            provider(json!({"metadata": {}})),
            "names no provider, so the gateway would choose one",
        ),
        (
            provider(json!({"profileWorkspace": "other"})),
            "of another workspace",
        ),
        (provider(json!({"type": ""})), "\"\" is not a name"),
        (provider(json!({"via": 1.0})), "unknown field `via`"),
    ] {
        let found = reason(found);
        assert!(found.contains(expected), "{expected}: {found}");
    }
    for (fields, expected) in [
        (
            json!({"credentials": [{"tokenGrant": {"tokenEndpoint": "https://sts.test"}}]}),
            "a token grant sends a credential",
        ),
        (
            json!({"endpoints": [{"host": "a.test", "port": 1.0, "allowedIps": ["10.0.0.1"]}]}),
            "sets allowed_ips",
        ),
        (json!({"middlewares": []}), "unknown field `middlewares`"),
        (
            json!({"endpoints": [{"host": "a.test", "ports": (1..1002).collect::<Vec<_>>()}]}),
            "more than 1000 places",
        ),
        (
            json!({"endpoints": [{"host": "a".repeat(254), "port": 1.0}]}),
            "longer than 253 bytes",
        ),
        (json!({"id": "a/b"}), "\"a/b\" is not a name"),
    ] {
        let found = reason(import(json!({"profiles": [{"profile": github(fields)}]})));
        assert!(found.contains(expected), "{expected}: {found}");
    }
    let most = json!({"endpoints": [{"host": "a.test", "ports": (1..1001).collect::<Vec<_>>()}]});
    assert!(import(json!({"profiles": [{"profile": github(most)}]})).is_ok());
}

#[test]
fn recognizes_probes() {
    let import = |ids: &[&str]| json!({"profiles": ids.iter().map(|id| json!({"profile": {"id": id}})).collect::<Vec<_>>()});
    assert_eq!(super::probed_revision(&import(&["piecemeal:12"])), Some(12));
    for ids in [&["git"][..], &["piecemeal:"], &["piecemeal:x"], &[]] {
        assert_eq!(super::probed_revision(&import(ids)), None, "{ids:?}");
    }
    assert_eq!(
        super::probed_revision(&import(&["piecemeal:12", "git"])),
        None
    );
    assert_eq!(super::probed_revision(&json!({})), None);
}

#[test]
fn takes_policy_analyses_that_propose_nothing() {
    let analysis = |fields: Value| {
        let mut operation = json!({
            "workspaceScope": {"workspace": "default"},
            "name": "agent",
            "analysisMode": "activity",
            "networkActivitySummaries": [{"networkActivityCount": "4"}],
        });
        let fields = fields.as_object().unwrap().clone();
        operation.as_object_mut().unwrap().extend(fields);
        read("SubmitPolicyAnalysis", &operation)
    };
    assert_eq!(analysis(json!({})).unwrap(), Request::NothingNew);
    let denied = json!({"analysisMode": "mechanistic", "summaries": [{"host": "a.test"}]});
    assert_eq!(analysis(denied).unwrap(), Request::NothingNew);
    let proposed = json!({"proposedChunks": [{"ruleName": "a"}]});
    let found = reason(analysis(proposed));
    assert!(found.contains("put a proposed rule in force"), "{found}");
}
