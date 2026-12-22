use crate::support::command::write_script;
use crate::support::{CATALOG, Scratch, catalog, strings};
use piecemeal::decider::{Decider, ExpectedNode, Grant, Ruling};
use piecemeal::{Change, Decision, Kernel, Session};
use serde_json::json;
use std::path::Path;
use std::process::Command;

fn start(program: &Path, sources: &[&str], sinks: &[&str]) -> piecemeal::error::Result<Session> {
    Kernel::at_path(program.to_path_buf()).start(&strings(sources), &strings(sinks))
}

fn edge(from: &str, to: &str) -> [String; 2] {
    [from.to_string(), to.to_string()]
}

/// Asks a kernel that says what it is told to.
fn ask<T>(
    answers: &str,
    asked: impl FnOnce(&mut Session) -> piecemeal::error::Result<T>,
) -> Result<T, String> {
    let scratch = Scratch::new("answers");
    let kernel = scratch.file("kernel");
    let opening = "piecemeal/1\\nsources s\\nsinks t u\\n";
    let script = format!("printf '{opening}{answers}'\nexec cat > /dev/null\n");
    write_script(&kernel, &script);
    let answered = start(&kernel, &["s"], &["t", "u"]).and_then(|mut session| asked(&mut session));
    answered.map_err(|error| error.to_string())
}

fn decide(answers: &str) -> Result<Decision, String> {
    let added = Change::Add(vec![edge("s", "a"), edge("a", "t"), edge("t", "u")]);
    ask(answers, |session| session.decide(&added))
}

#[test]
fn rejects_malformed_answers() {
    let sent = "add s a a t t u\\n";
    let rejected = Decision::Reject(strings(&["s", "a", "t"]));
    assert_eq!(decide(&format!("{sent}reject s a t\\n")), Ok(rejected));
    for answer in [
        "allow",
        "approve stranger",
        "approve  a",
        "reject",
        "reject s",
        "reject a t",
        "reject s a",
        "reject s stranger t",
        "reject s a a t",
        "reject s a t u",
    ] {
        let error = decide(&format!("{sent}{answer}\\n")).unwrap_err();
        assert!(error.contains("invalid kernel"), "{answer}: {error}");
    }
    let error = decide(&format!("{sent}approve")).unwrap_err();
    assert!(error.contains("the kernel stopped"), "{error}");
    let error = decide("add s a a t\\napprove\\n").unwrap_err();
    let reason = "understood the request differently";
    assert!(error.contains(reason), "{error}");
}

#[test]
fn rejects_malformed_answers_to_questions() {
    let granted = |answers: &str| ask(answers, |session| session.are_in_force(&[edge("s", "a")]));
    assert_eq!(granted("granted s a\\nyes\\n"), Ok(true));
    assert_eq!(granted("granted s a\\nno\\n"), Ok(false));
    for answer in ["maybe", "yes s", "", "granted s a"] {
        let error = granted(&format!("granted s a\\n{answer}\\n")).unwrap_err();
        assert!(error.contains("invalid kernel"), "{answer}: {error}");
    }
    let error = granted("granted s b\\nyes\\n").unwrap_err();
    assert!(
        error.contains("understood the request differently"),
        "{error}"
    );

    let state = |answers: &str| ask(answers, Session::state);
    let found = (vec![edge("s", "t")], strings(&["s"]));
    assert_eq!(state("grants s t\\nexposed s\\n"), Ok(found));
    for answers in [
        "grants s\\nexposed\\n",
        "grants s stranger\\nexposed\\n",
        "grants\\nexposed stranger\\n",
        "shown s t\\nexposed\\n",
        "grants s t\\nshown\\n",
    ] {
        let error = state(answers).unwrap_err();
        assert!(error.contains("invalid kernel"), "{answers}: {error}");
    }
}

#[test]
fn ends_a_kernel_that_stops_reading() {
    let scratch = Scratch::new("stops reading");
    let kernel = scratch.file("kernel");
    let pid = scratch.file("pid");
    let opening = "piecemeal/1\\nsources s\\nsinks t\\n";
    let script = format!(
        "echo $$ > '{}'\nprintf '{opening}'\nexec sleep 30\n",
        pid.display()
    );
    write_script(&kernel, &script);
    drop(start(&kernel, &["s"], &["t"]).unwrap());
    let pid = std::fs::read_to_string(pid).unwrap();
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .status()
        .unwrap();
    assert!(!alive.success(), "the kernel {pid} still runs");
}

#[test]
fn never_sends_injected_names() {
    let long = "a".repeat(161);
    let echo = Path::new("/bin/cat");
    for name in ["", "a b", "a\nadd a b", "a\tb", "caf\u{e9}", &long] {
        assert!(start(echo, &[name], &["t"]).is_err(), "{name:?}");
        assert!(start(echo, &["s"], &[name]).is_err(), "{name:?}");
        let mut session = start(echo, &["s"], &["t"]).unwrap();
        let change = Change::Add(vec![edge("s", name)]);
        let error = session.decide(&change).unwrap_err().to_string();
        assert!(error.contains("node name"), "{name:?}: {error}");
    }
}

/// A kernel that echoes each request, and answers additions and removals as it is told.
fn kernel_that(scratch: &Scratch, name: &str, [add, remove]: [&str; 2]) -> Kernel {
    let kernel = scratch.file(name);
    let script = format!(
        "while read -r line; do\n  echo \"$line\"\n  set -- $line\n  case $1 in\n    \
         add) {add} ;;\n    remove) {remove} ;;\n  esac\ndone\n"
    );
    write_script(&kernel, &script);
    Kernel::at_path(kernel)
}

#[test]
fn a_wrong_kernel_is_a_fault_not_a_ruling() {
    let scratch = Scratch::new("faults");
    let catalog = catalog(CATALOG);
    let grant = Grant {
        basis: None,
        subject: "default/a".into(),
        expected_node: ExpectedNode::Either,
        typed_by_person: true,
        edges: vec![edge("default/a", "public")],
        always_record: true,
    };
    let stops = kernel_that(&scratch, "stops", ["exit", "exit"]);
    let decided = Decider::preview(&stops, &catalog, None, |ledger| ledger.decide(&grant));
    let error = decided.unwrap_err().to_string();
    assert!(error.contains("the kernel stopped"), "{error}");

    let exposes = kernel_that(&scratch, "exposes", ["echo approve", "echo approve $2"]);
    let ended = Decider::preview(&exposes, &catalog, None, |ledger| {
        let decided = ledger.decide(&grant)?;
        assert!(matches!(decided, Ruling::Approved { .. }), "{decided:?}");
        ledger.end_grants("default/a", json!({}))
    });
    let error = ended.unwrap_err().to_string();
    assert!(error.contains("was not simply approved"), "{error}");
}
