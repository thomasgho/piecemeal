use super::kernel;
use crate::support::command::run;
use std::path::Path;
use std::process::Command;

const HEADER: [&str; 3] = ["piecemeal/1", "sources data", "sinks out"];

fn follow(kernel: &Path, lines: &[&str], end: &str) -> (bool, Vec<String>) {
    let output = run(
        Command::new(kernel).arg("follow"),
        &(lines.join("\n") + end),
    );
    assert_eq!(output.status.success(), output.stderr.is_empty());
    let answer = String::from_utf8(output.stdout).unwrap();
    (
        output.status.success(),
        answer.lines().map(String::from).collect(),
    )
}

fn after_header(lines: &[&str]) -> Vec<String> {
    HEADER
        .iter()
        .chain(lines)
        .map(|line| line.to_string())
        .collect()
}

fn with_header<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    HEADER.iter().chain(lines).copied().collect()
}

fn answers_in_order(kernel: &Path) {
    let dialogue = [
        ("add", "approve"),
        ("add data a", "approve a"),
        ("granted data a", "yes"),
        ("granted a out", "no"),
        ("granted data a a out", "no"),
        ("add a out", "reject data a out"),
        ("add a b b c", "approve b c"),
        ("remove data a", "approve"),
        ("granted data a", "no"),
    ];
    let mut asked: Vec<&str> = dialogue.iter().map(|(line, _)| *line).collect();
    asked.push("state");
    let mut answers: Vec<&str> = dialogue
        .iter()
        .flat_map(|(line, answer)| [*line, *answer])
        .collect();
    answers.extend(["grants a b b c", "exposed data a b c"]);
    let found = follow(kernel, &with_header(&asked), "\n");
    assert_eq!(found, (true, after_header(&answers)));
}

fn answers_for_several_edges(kernel: &Path) {
    let edges: Vec<String> = (0..100).map(|index| format!("a{index} b{index}")).collect();
    let mut asked: Vec<String> = edges.iter().map(|edge| format!("add {edge}")).collect();
    let last = edges[90..].join(" ");
    asked.push(format!("granted {last}"));
    asked.push(format!("granted {last} a1 b2"));
    asked.push("remove a99 b99".into());
    asked.push(format!("granted {last}"));
    asked.push("state".into());
    let asked: Vec<&str> = asked.iter().map(String::as_str).collect();
    let (succeeded, answers) = follow(kernel, &with_header(&asked), "\n");
    assert!(succeeded);
    let answers = &answers[HEADER.len() + 2 * edges.len()..];
    let decisions: Vec<&str> = answers
        .iter()
        .skip(1)
        .step_by(2)
        .take(4)
        .map(String::as_str)
        .collect();
    assert_eq!(decisions, ["yes", "no", "approve", "no"]);
    let grants = &answers[answers.len() - 2];
    assert_eq!(grants.split(' ').count(), 1 + 2 * 99);
}

fn stops_at_malformed_lines(kernel: &Path) {
    let long = "x".repeat(161);
    let long = [format!("add data {long}"), format!("granted data {long}")];
    let malformed = [
        "add ",
        "remove",
        "add data",
        "add data a b",
        "remove data a b",
        "add data a,b",
        "add data a;b",
        "add  data a",
        "add data a ",
        " add data a",
        "granted data a,b",
        "granted data",
        "granted  data a",
        "granted",
        "state ",
        "State",
        "ADD data a",
        "approve a",
        "",
        &long[0],
        &long[1],
    ];
    for line in malformed {
        let found = follow(kernel, &with_header(&["add data a", line, "add a b"]), "\n");
        assert_eq!(
            found,
            (false, after_header(&["add data a", "approve a"])),
            "{line}"
        );
    }
}

fn rejects_malformed_headers(kernel: &Path) {
    let long = format!("sinks {}", "x".repeat(161));
    let headers = [
        ["piecemeal/2", "sources data", "sinks out"],
        ["piecemeal/1 ", "sources data", "sinks out"],
        ["piecemeal/1", "sources", "sinks out"],
        ["piecemeal/1", "sources data", "sinks"],
        ["piecemeal/1", "sinks out", "sources data"],
        ["piecemeal/1", "sources da,ta", "sinks out"],
        ["piecemeal/1", "sources data", &long],
        ["piecemeal/1", "sources data data", "sinks out"],
        ["piecemeal/1", "sources data", "sinks out out"],
        ["piecemeal/1", "sources data", "sinks data"],
        ["piecemeal/1", "sources  data", "sinks out"],
    ];
    for header in headers {
        let lines: Vec<&str> = header.into_iter().chain(["add data a"]).collect();
        assert_eq!(follow(kernel, &lines, "\n"), (false, vec![]), "{header:?}");
    }
    assert_eq!(follow(kernel, &HEADER[..2], "\n"), (false, vec![]));
}

fn ignores_unfinished_lines(kernel: &Path) {
    let found = follow(kernel, &with_header(&["add data a", "add a b"]), "");
    assert_eq!(found, (true, after_header(&["add data a", "approve a"])));
    assert_eq!(follow(kernel, &HEADER, ""), (false, vec![]));
}

pub fn check(kernel: &Path) {
    answers_in_order(kernel);
    answers_for_several_edges(kernel);
    stops_at_malformed_lines(kernel);
    rejects_malformed_headers(kernel);
    ignores_unfinished_lines(kernel);
}

#[test]
fn session_protocol() {
    check(Path::new(kernel().get_program()));
}
