use crate::support::Scratch;
use crate::support::command::installed;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const AGENTS: &str = r#"[{"id": "main", "workspace": "/w", "model": "local/m"}]"#;
const SAFE: &str = r#"{"sandbox": {"mode": "all", "backend": "openshell",
    "tools": {"allow": ["exec", "read", "session_status", "github_read"],
    "deny": ["browser", "github_read"]}},
    "elevated": {"allowedByConfig": false, "alwaysAllowedByConfig": false}}"#;
const PROVIDERS: &str = r#"{"local": {"baseUrl": "https://inference.internal.test/v1"}}"#;
const PLUGIN: &str = r#"{"policy": "writer.yaml", "mode": "remote"}"#;

const UNSET: &str = r#"{"error": {"message": "Config path is valid but unset: it"}}"#;

/// Runs the check with an openclaw that answers so.
fn check(agents: &str, explained: &str, providers: &str, plugin: &str) -> (Option<i32>, String) {
    let scratch = Scratch::new("openclaw");
    for (name, answer) in [
        ("agents", agents),
        ("sandbox", explained),
        ("models.providers", providers),
        ("plugins.entries.openshell.config", plugin),
    ] {
        fs::write(scratch.file(name), answer).unwrap();
    }
    let script = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\n[ \"$1\" = config ] && shift 2\n\
                  cat \"$1\"\n[ -s \"$1\" ] && ! grep -q '\"error\"' \"$1\"\n";
    let openclaw = scratch.file("openclaw");
    fs::write(&openclaw, script).unwrap();
    fs::set_permissions(&openclaw, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", scratch.file("").display());
    let output = Command::new(installed())
        .args(["openclaw-check", "--catalog", "examples/piecemeal.yaml"])
        .env("PATH", path)
        .output()
        .unwrap();
    let said = [output.stderr, output.stdout].concat();
    (output.status.code(), String::from_utf8(said).unwrap())
}

#[test]
fn finds_nothing_in_a_safe_setup() {
    let (code, said) = check(AGENTS, SAFE, PROVIDERS, PLUGIN);
    assert_eq!(code, Some(0), "{said}");
}

#[test]
fn warns_of_what_passes_the_gateway() {
    let explained = |old: &str, new: &str| {
        assert!(SAFE.contains(old), "{old}");
        check(AGENTS, &SAFE.replacen(old, new, 1), PROVIDERS, PLUGIN)
    };
    let two = r#"[{"id": "a", "workspace": "/w", "model": "local/m"},
        {"id": "b", "workspace": "/w", "model": "local/m"}]"#;
    for ((code, said), expected) in [
        (
            explained(r#""mode": "all""#, r#""mode": "non-main""#),
            "run on the host",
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
            explained(r#"["exec", "read", "session_status", "github_read"]"#, "[]"),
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
            check(two, SAFE, PROVIDERS, PLUGIN),
            "a and b share the workspace /w",
        ),
        (
            check(AGENTS, SAFE, UNSET, PLUGIN),
            "goes to the model provider local",
        ),
        (
            check(
                AGENTS,
                SAFE,
                r#"{"local": {"baseUrl": "https://elsewhere.test"}}"#,
                PLUGIN,
            ),
            "https://elsewhere.test, which the catalog does not list as trusted",
        ),
        (
            check(AGENTS, SAFE, PROVIDERS, UNSET),
            "the openshell plugin has no policy",
        ),
    ] {
        assert_eq!(code, Some(1), "{said}");
        assert!(said.contains(expected), "{said}");
        assert_eq!(said.matches("\n\n").count(), 0, "{said}");
    }
}

#[test]
fn needs_an_answer_it_reads() {
    let busy = r#"{"error": {"message": "the state is in use"}}"#;
    for (agents, explained, providers, plugin) in [
        ("", SAFE, PROVIDERS, PLUGIN),
        ("[{}]", SAFE, PROVIDERS, PLUGIN),
        (AGENTS, "", PROVIDERS, PLUGIN),
        (AGENTS, "{}", PROVIDERS, PLUGIN),
        (AGENTS, SAFE, busy, PLUGIN),
        (AGENTS, SAFE, PROVIDERS, busy),
        (AGENTS, SAFE, PROVIDERS, ""),
    ] {
        let (code, said) = check(agents, explained, providers, plugin);
        assert_eq!(code, Some(2), "{said}");
    }
}
