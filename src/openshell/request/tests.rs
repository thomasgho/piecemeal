use super::super::Failure;
use super::{Proposal, read};
use serde_json::{Value, json};

/// Evaluations a v0.1.12 gateway sent, as its interceptor logged them.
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

/// A host, its ports and whether `allowed_ips` is set.
type Reached = (String, Vec<u16>, bool);

/// The sandbox, whether it is being created, and what its policy reaches.
fn granted(proposal: Proposal) -> (String, bool, Vec<Reached>) {
    let Proposal::Grant {
        sandbox,
        creating,
        policy,
    } = proposal
    else {
        panic!("expected a grant");
    };
    let endpoints = policy.endpoints.into_iter();
    let reached = endpoints.map(|endpoint| (endpoint.host, endpoint.ports, endpoint.addresses));
    (sandbox, creating, reached.collect())
}

fn reason(result: Result<Proposal, Failure>) -> String {
    match result {
        Err(Failure::Unresolved(reason)) => reason,
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_a_gateway_sent_is_read() {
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

    // A sandbox's own first policy, and a removal, grant nothing on the network.
    for name in ["update-bootstrap", "update-remove-endpoint"] {
        let (method, operation) = recorded(name);
        assert!(
            matches!(read(&method, &operation), Ok(Proposal::Unaffected)),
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

    // A running sandbox sends its own policy back, with the defaults it was given.
    let (method, operation) = recorded("update-from-sandbox");
    let (sandbox, creating, reached) = granted(read(&method, &operation).unwrap());
    assert_eq!((sandbox.as_str(), creating), ("default/reader", false));
    assert_eq!(reached, [host("docs.internal.test")]);

    let (method, operation) = recorded("create-without-policy");
    assert!(reason(read(&method, &operation)).contains("created without a policy"));
}

fn create(spec: Value) -> Value {
    json!({"name": "writer", "workspaceScope": {"workspace": "team"}, "spec": spec})
}

fn rules(endpoint: Value) -> Value {
    json!({"version": 1.0, "networkPolicies": {"r": {"name": "r", "endpoints": [endpoint]}}})
}

#[test]
fn a_new_sandbox_is_granted_what_its_policy_reaches() {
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
fn an_operation_that_means_more_than_is_read_is_never_passed_over() {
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
            "the field id",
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
            with(|o| o["spec"]["providers"] = json!(["github"])),
            "a provider adds",
        ),
        (with(|o| o["spec"]["gpu"] = json!(true)), "the field gpu"),
        (with(|o| o["later"] = json!(1.0)), "the field later"),
        (
            with(|o| o["spec"]["policy"]["networkMiddlewares"] = json!({"m": {}})),
            "the field networkMiddlewares",
        ),
        (
            with(|o| o["spec"]["policy"]["providerCredentialRules"] = json!({})),
            "the field providerCredentialRules",
        ),
        (
            with(|o| o["spec"]["policy"]["networkPolicies"] = json!([])),
            "not a map of rules",
        ),
        (
            with(|o| o["spec"]["policy"]["networkPolicies"]["r"]["egress"] = json!(1.0)),
            "the field egress",
        ),
        (
            with(|o| {
                o["spec"]["policy"]["networkPolicies"]["r"]["endpoints"][0]["via"] = json!("x")
            }),
            "the field via",
        ),
        (
            with(|o| {
                o["spec"]["policy"]["networkPolicies"]["r"]["endpoints"][0]["host"] = json!(7.0)
            }),
            "not a string",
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
        (with(|o| o["spec"] = json!("x")), "not an object"),
        (json!([]), "not an object"),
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
            "a kind that is not known",
        ),
        (
            json!({"mergeOperations": [{"addRule": {}, "removeRule": {}}]}),
            "a kind that is not known",
        ),
        (
            json!({"mergeOperations": [{"addRule": {"rule": {"hosts": []}}}]}),
            "the field hosts",
        ),
        (json!({"mergeOperations": {}}), "not a list"),
        (json!({"dryRun": true}), "the field dryRun"),
    ] {
        let found = reason(read("UpdateConfig", &update(fields)));
        assert!(found.contains(expected), "{expected}: {found}");
    }
    let narrowed = update(json!({"mergeOperations": [
        {"removeRule": {"ruleName": "r"}}, {"removeBinary": {}}, {"addDenyRules": {}}, {"addAllowRules": {}}
    ]}));
    assert!(matches!(
        read("UpdateConfig", &narrowed),
        Ok(Proposal::Unaffected)
    ));
    assert!(matches!(
        read("UpdateConfig", &update(json!({}))),
        Ok(Proposal::Unaffected)
    ));
    for method in [
        "AttachSandboxProvider",
        "ExposeService",
        "DeleteSandbox",
        "",
    ] {
        assert!(reason(read(method, &json!({}))).contains("not an operation this version decides"));
    }
}

#[test]
fn what_could_bring_reach_from_outside_the_policy_is_unresolved() {
    let policy = rules(json!({"host": "a.test", "port": 443.0}));
    let created = |change: fn(&mut Value)| {
        let mut operation = create(json!({"policy": policy.clone()}));
        change(&mut operation);
        reason(read("CreateSandbox", &operation))
    };
    for (found, expected) in [
        (
            created(|o| o["workspaceScope"] = json!({"allWorkspaces": {}})),
            "the field allWorkspaces",
        ),
        // A driver's settings can mount a volume that other sandboxes share.
        (
            created(|o| o["spec"]["template"] = json!({"driverConfig": {"podman": {}}})),
            "the field driverConfig",
        ),
        (
            created(|o| o["spec"]["template"] = json!({"agentSocket": "/run/agent.sock"})),
            "the field agentSocket",
        ),
        (
            created(|o| o["spec"]["policy"]["cedarPolicy"] = json!({"text": "permit"})),
            "the field cedarPolicy",
        ),
        (
            created(|o| o["spec"]["policy"]["endpointSettings"] = json!([])),
            "the field endpointSettings",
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

    // Names are the labels a gateway gives out, so that two sandboxes are never one node.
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
