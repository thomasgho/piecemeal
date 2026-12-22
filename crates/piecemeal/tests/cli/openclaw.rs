use crate::support::command::{installed, write_script};
use crate::support::{CATALOG_PATH, Scratch};
use std::fs;
use std::process::Command;

const AGENTS: &str = r#"[{"id": "main"}]"#;
const SAFE: &str = r#"{"sandbox": {"mode": "all", "backend": "openshell",
    "sessionIsSandboxed": true, "effectiveHostWorkspaceRoot": "/w",
    "tools": {"allow": ["exec", "read", "session_status", "skills_read", "tool_search", "tool_describe", "dispatch_action", "github_read"],
    "deny": ["browser", "github_read"]}},
    "elevated": {"allowedByConfig": false, "alwaysAllowedByConfig": false}}"#;
const MODELS: &str = r#"{"resolvedDefault": "local/m", "imageModel": null,
    "fallbacks": [], "imageFallbacks": [], "allowed": ["local/m"]}"#;
const PROVIDERS: &str = r#"{"local": {"baseUrl": "https://inference.internal.test/v1"}}"#;
const PLUGIN: &str = r#"{"policy": "writer.yaml", "mode": "remote"}"#;

const UNSET: &str = r#"{"error": {"message": "Config path is valid but unset: it"}}"#;

/// Runs the check with an openclaw that answers so.
fn check(
    agents: &str,
    explained: &str,
    models: &str,
    providers: &str,
    plugin: &str,
) -> (Option<i32>, String) {
    let scratch = Scratch::new("openclaw");
    for (name, answer) in [
        ("agents", agents),
        ("sandbox", explained),
        ("models", models),
        ("models.providers", providers),
        ("plugins.entries.openshell.config", plugin),
    ] {
        fs::write(scratch.file(name), answer).unwrap();
    }
    let script = "cd \"$(dirname \"$0\")\"\n[ \"$1\" = config ] && shift 2\n\
                  cat \"$1\"\n[ -s \"$1\" ] && ! grep -q '\"error\"' \"$1\"\n";
    let openclaw = scratch.file("openclaw");
    write_script(&openclaw, script);
    let path = format!("{}:/usr/bin:/bin", scratch.file("").display());
    let output = Command::new(installed())
        .args(["openclaw-check", "--catalog", CATALOG_PATH])
        .env("PATH", path)
        .output()
        .unwrap();
    let said = [output.stderr, output.stdout].concat();
    (output.status.code(), String::from_utf8(said).unwrap())
}

#[test]
fn finds_nothing_in_a_safe_setup() {
    let (code, said) = check(AGENTS, SAFE, MODELS, PROVIDERS, PLUGIN);
    assert_eq!(code, Some(0), "{said}");
}

#[test]
fn warns_of_what_passes_the_gateway() {
    let explained = |old: &str, new: &str| {
        assert!(SAFE.contains(old), "{old}");
        let explained = SAFE.replacen(old, new, 1);
        check(AGENTS, &explained, MODELS, PROVIDERS, PLUGIN)
    };
    let models = |old: &str, new: &str| {
        assert!(MODELS.contains(old), "{old}");
        let models = MODELS.replacen(old, new, 1);
        check(AGENTS, SAFE, &models, PROVIDERS, PLUGIN)
    };
    let served_at = |url: &str| {
        let providers = format!(r#"{{"local": {{"baseUrl": "{url}"}}}}"#);
        check(AGENTS, SAFE, MODELS, &providers, PLUGIN)
    };
    let with_plugin = |plugin: &str| check(AGENTS, SAFE, MODELS, PROVIDERS, plugin);
    let two = r#"[{"id": "a"}, {"id": "b"}]"#;
    let not_trusted = "elsewhere.test:443, which the catalog does not list as trusted";
    for ((code, said), expected) in [
        (
            explained(r#""mode": "all""#, r#""mode": "non-main""#),
            "run on the host",
        ),
        (
            explained(
                r#""sessionIsSandboxed": true"#,
                r#""sessionIsSandboxed": false"#,
            ),
            "its main session has no sandbox",
        ),
        (
            explained(r#""openshell""#, r#""docker""#),
            "its sandbox is docker",
        ),
        (
            explained(r#""read""#, r#""read", "github_search", "brand_new""#),
            "may carry data past it: github_search, brand_new",
        ),
        (
            explained(
                r#"["exec", "read", "session_status", "skills_read", "tool_search", "tool_describe", "dispatch_action", "github_read"]"#,
                "[]",
            ),
            "allows every tool",
        ),
        (
            explained(r#""read""#, r#""*""#),
            "may carry data past it: *",
        ),
        (
            explained(r#""allowedByConfig": false"#, r#""allowedByConfig": true"#),
            "outside its sandbox",
        ),
        (
            explained(
                r#""alwaysAllowedByConfig": false"#,
                r#""alwaysAllowedByConfig": true"#,
            ),
            "outside its sandbox",
        ),
        (
            check(two, SAFE, MODELS, PROVIDERS, PLUGIN),
            "a and b share the workspace /w",
        ),
        (
            models(r#"Default": "local/m""#, r#"Default": "far/m""#),
            "to the model provider far.",
        ),
        (
            models(r#""fallbacks": []"#, r#""fallbacks": ["far/m"]"#),
            "to the model provider far.",
        ),
        (
            models(r#"["local/m"]"#, r#"["local/m", "far/m", "far/n"]"#),
            "to the model provider far.",
        ),
        (
            models("null", r#""far/eyes""#),
            "to the model provider far.",
        ),
        (
            models(
                r#""imageFallbacks": []"#,
                r#""imageFallbacks": ["far/eyes"]"#,
            ),
            "to the model provider far.",
        ),
        (
            check(AGENTS, SAFE, MODELS, UNSET, PLUGIN),
            "to the model provider local.",
        ),
        (
            served_at("https://elsewhere.test/v1?key=hunter2"),
            not_trusted,
        ),
        (
            served_at("https://me:hunter2@elsewhere.test/v1"),
            "an address that names no plain host",
        ),
        (with_plugin(r#"{"mode": "remote"}"#), "names no policy"),
        (
            with_plugin(r#"{"policy": "writer.yaml"}"#),
            "copied to the workspace on the host",
        ),
    ] {
        assert_eq!(code, Some(1), "{said}");
        assert!(said.contains(expected), "{said}");
        assert!(!said.contains("hunter2"), "{said}");
        assert_eq!(said.matches("\n\n").count(), 0, "{said}");
    }
}

#[test]
fn denying_every_tool_is_safe() {
    let denied = SAFE.replacen(r#""browser""#, r#""*""#, 1);
    let denied = denied.replacen(r#""read""#, r#""github_search""#, 1);
    let (code, said) = check(AGENTS, &denied, MODELS, PROVIDERS, PLUGIN);
    assert_eq!(code, Some(0), "{said}");
}

#[test]
fn needs_an_answer_it_reads() {
    let busy = r#"{"error": {"message": "the state is in use"}}"#;
    for (agents, explained, models, providers, plugin) in [
        ("", SAFE, MODELS, PROVIDERS, PLUGIN),
        ("[{}]", SAFE, MODELS, PROVIDERS, PLUGIN),
        (AGENTS, "", MODELS, PROVIDERS, PLUGIN),
        (AGENTS, "{}", MODELS, PROVIDERS, PLUGIN),
        (AGENTS, SAFE, "{}", PROVIDERS, PLUGIN),
        (AGENTS, SAFE, busy, PROVIDERS, PLUGIN),
        (AGENTS, SAFE, MODELS, busy, PLUGIN),
        (AGENTS, SAFE, MODELS, PROVIDERS, busy),
        (AGENTS, SAFE, MODELS, PROVIDERS, ""),
    ] {
        let (code, said) = check(agents, explained, models, providers, plugin);
        assert_eq!(code, Some(2), "{said}");
    }
}
