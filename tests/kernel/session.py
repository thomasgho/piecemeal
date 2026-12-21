"""The kernel as a session: what it answers line by line, and what it refuses.

A line the kernel cannot read ends the session. It has answered every line before it and
answers none after it, so whoever asks cannot take a later answer for an earlier line.
"""

import subprocess
import sys

KERNEL = sys.argv[1] if len(sys.argv) > 1 else "dist/libexec/piecemeal/kernel"
HEADER = ["piecemeal/1", "sources data", "sinks out"]


def follow(lines, end="\n"):
    text = "\n".join(lines) + end
    run = subprocess.run([KERNEL, "follow"], input=text, capture_output=True, text=True, timeout=5)
    return run.returncode, run.stdout.splitlines(), run.stderr.strip()


def check_answers():
    asked = [
        "add",
        "add data a",
        "granted data a",
        "granted a out",
        "granted data a a out",
        "add a out",
        "add a b b c",
        "remove data a",
        "granted data a",
        "state",
    ]
    answers = [
        "add", "approve",
        "add data a", "approve a",
        "granted data a", "yes",
        "granted a out", "no",
        "granted data a a out", "no",
        "add a out", "reject data a out",
        "add a b b c", "approve b c",
        "remove data a", "approve",
        "granted data a", "no",
        "grants a b b c", "exposed data a b c",
    ]
    code, said, error = follow(HEADER + asked)
    assert (code, error) == (0, ""), (code, error)
    assert said == HEADER + answers, said


def check_many():
    # More grants than a glance would show, asked about in one question of several edges.
    edges = [f"a{index} b{index}" for index in range(100)]
    asked = [f"add {edge}" for edge in edges]
    held = " ".join(edges[90:])
    asked += [f"granted {held}", f"granted {held} a1 b2", "remove a99 b99", f"granted {held}", "state"]
    code, said, error = follow(HEADER + asked)
    assert (code, error) == (0, ""), (code, error)
    answers = said[len(HEADER) + 2 * len(edges):]
    assert answers[1::2][:4] == ["yes", "no", "approve", "no"], answers
    assert sorted(answers[-2].split()[1::2]) == sorted(f"a{index}" for index in range(99))


def check_refused_lines():
    long = "x" * 161
    refused = [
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
        f"add data {long}",
        "granted data a,b",
        f"granted data {long}",
        "granted data",
        "granted  data a",
        "granted",
        "state ",
        "State",
        "ADD data a",
        "approve a",
        "",
    ]
    before = ["add data a", "approve a"]
    for line in refused:
        code, said, error = follow(HEADER + ["add data a", line, "add a b"])
        assert code != 0 and error, (line, code, error)
        assert said == HEADER + before, (line, said)


def check_refused_headers():
    long = "x" * 161
    headers = [
        ["piecemeal/2", "sources data", "sinks out"],
        ["piecemeal/1 ", "sources data", "sinks out"],
        ["piecemeal/1", "sources", "sinks out"],
        ["piecemeal/1", "sources data", "sinks"],
        ["piecemeal/1", "sinks out", "sources data"],
        ["piecemeal/1", "sources da,ta", "sinks out"],
        ["piecemeal/1", "sources data", f"sinks {long}"],
        ["piecemeal/1", "sources data data", "sinks out"],
        ["piecemeal/1", "sources data", "sinks out out"],
        ["piecemeal/1", "sources data", "sinks data"],
        ["piecemeal/1", "sources  data", "sinks out"],
        ["piecemeal/1", "sources data"],
    ]
    for header in headers:
        code, said, error = follow(header + ["add data a"] * (len(header) == 3))
        assert code != 0 and error and said == [], (header, code, said, error)


def check_cut_short():
    # A line without its end was cut short, as when whoever asks died. It is not a change.
    code, said, error = follow(HEADER + ["add data a", "add a b"], end="")
    assert (code, error) == (0, ""), (code, error)
    assert said == HEADER + ["add data a", "approve a"], said
    code, said, error = follow(HEADER[:2] + ["sinks out"], end="")
    assert code != 0 and said == [], (code, said)


check_answers()
check_many()
check_refused_lines()
check_refused_headers()
check_cut_short()
print("Checked the kernel's session line by line")
