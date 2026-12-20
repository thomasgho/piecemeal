import itertools
import json
import random
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

SOURCES = frozenset({0, 1})
SINKS = frozenset({4, 5})
EDGES = list(itertools.product(range(6), repeat=2))


def possible_states(initial, edges):
    states = set(initial)
    pending = list(initial)
    while pending:
        state = pending.pop()
        for source, target in edges:
            if source in state and target not in state:
                successor = state | {target}
                if successor not in states:
                    states.add(successor)
                    pending.append(successor)
    return states


def check_witness(path, revisions):
    assert path[0] in SOURCES and path[-1] in SINKS
    assert len(set(path)) == len(path) and not SINKS.intersection(path[:-1]), path
    revision = 0
    for edge in itertools.pairwise(path):
        while revision < len(revisions) and edge not in revisions[revision]:
            revision += 1
        assert revision < len(revisions), f"no chronological path for {path}"


def named(steps, labels):
    return [{op: [[labels[a], labels[b]] for a, b in edges]} for op, edges in steps]


def check_worker(steps, labels):
    lines = [
        "piecemeal/1",
        " ".join(["sources", *(labels[n] for n in sorted(SOURCES))]),
        " ".join(["sinks", *(labels[n] for n in sorted(SINKS))]),
        *(" ".join([op, *(labels[n] for edge in edges for n in edge)]) for op, edges in steps),
    ]
    request = "\n".join(lines) + "\n"
    result = subprocess.run(
        ["dist/libexec/piecemeal/kernel", "check"],
        input=request,
        capture_output=True,
        text=True,
        timeout=5,
        check=True,
    )
    understood, answer = result.stdout.split("\n\n")
    assert understood + "\n" == request
    answered = answer.splitlines()
    check_session(lines, answered)
    decided = [line.split(" ") for line in answered[: len(steps)]]
    return [{verdict: nodes} for verdict, *nodes in decided]


def check_session(lines, answered):
    """The kernel answers the same when the changes arrive one at a time."""
    result = subprocess.run(
        ["dist/libexec/piecemeal/kernel", "follow"],
        input="\n".join([*lines, "state"]) + "\n",
        capture_output=True,
        text=True,
        timeout=5,
        check=True,
    )
    said = result.stdout.splitlines()
    header, changes = lines[:3], lines[3:]
    assert said[:3] == header, said[:3]
    echoed, decided, state = said[3:-2:2], said[4:-2:2], said[-2:]
    assert echoed == changes, echoed
    assert decided + state == answered, (decided + state, answered)


def check_cli(steps, decisions, labels):
    plan = {
        "version": 1,
        "sources": [labels[n] for n in sorted(SOURCES)],
        "sinks": [labels[n] for n in sorted(SINKS)],
        "nodes": [labels[n] for n in range(6) if n not in SOURCES | SINKS],
        "steps": named(steps, labels),
    }
    result = subprocess.run(
        ["dist/bin/piecemeal", "check", "-", "--json"],
        input=json.dumps(plan),
        capture_output=True,
        text=True,
        timeout=10,
    )
    rejected = any("reject" in decision for decision in decisions)
    assert result.returncode == int(rejected), result.stderr
    report = json.loads(result.stdout)
    assert report["protocol"] == "piecemeal/1"
    for decision, actual in zip(decisions, report["steps"], strict=True):
        if "reject" in decision:
            path = decision["reject"]
            assert actual == {"decision": "reject", "code": "PM001", "witness": path}
        else:
            new = decision["approve"]
            assert actual == {"decision": "approve", "newly_exposed": new}


def cli(*args, plan=None):
    result = subprocess.run(
        ["dist/bin/piecemeal", *args],
        input=json.dumps(plan) if plan else None,
        capture_output=True,
        text=True,
        timeout=10,
    )
    assert result.returncode in (0, 1), result.stderr
    return result


def check_ledger(rng, steps, decisions, labels, exposed, grants):
    """Recording a history in pieces must match deciding it whole."""
    plan = {
        "version": 1,
        "sources": [labels[n] for n in sorted(SOURCES)],
        "sinks": [labels[n] for n in sorted(SINKS)],
        "nodes": [labels[n] for n in range(6) if n not in SOURCES | SINKS],
    }
    with tempfile.TemporaryDirectory() as tmp:
        ledger = ["--ledger", str(Path(tmp) / "fleet.sqlite")]
        recorded = []
        guard = ["--create"]
        while len(recorded) < len(steps):
            piece = steps[len(recorded) : len(recorded) + rng.randint(1, 8)]
            plan["steps"] = named(piece, labels)
            report = json.loads(cli("record", "-", "--json", *ledger, *guard, plan=plan).stdout)
            guard = ["--expected-head", report["head"]]
            assert report["baseline"] == len(recorded)
            recorded += report["steps"]
        for decision, actual in zip(decisions, recorded, strict=True):
            verdict, nodes = next(iter(decision.items()))
            assert actual["decision"] == verdict
            assert actual.get("witness", actual.get("newly_exposed")) == nodes
        status = json.loads(cli("status", "--json", *ledger).stdout)
        assert status["revision"] == len(steps) and status["head"] == report["head"]
        assert sorted(status["exposed"]) == sorted(labels[n] for n in exposed)
        assert sorted(map(tuple, status["grants"])) == sorted(
            (labels[a], labels[b]) for a, b in grants
        )
        bundle = str(Path(tmp) / "fleet.pma")
        cli("audit", "export", *ledger, "--out", bundle)
        replay = cli("audit", "replay", bundle, "--expected-head", status["head"])
        assert replay.returncode == 0, replay.stderr


def check_history(seed):
    rng = random.Random(seed)
    steps = [
        (rng.choice(("add", "remove")), rng.sample(EDGES, rng.randint(1, 5)))
        for _ in range(30)
    ]
    labels = ["a", "Z", "docs:v1", "git:/repo", "node-10", "node-2"]
    rng.shuffle(labels)
    decisions = check_worker(steps, labels)
    check_cli(steps, decisions, labels)
    states = {SOURCES}
    revisions = [set()]
    for (op, changed), decision in zip(steps, decisions, strict=True):
        decision = {
            verdict: [labels.index(name) for name in nodes]
            for verdict, nodes in decision.items()
        }
        edges = revisions[-1] | set(changed) if op == "add" else revisions[-1] - set(changed)
        candidates = possible_states(states, edges)
        if any(state & SINKS for state in candidates):
            check_witness(decision["reject"], revisions + [edges])
        else:
            new = set().union(*candidates) - set().union(*states)
            assert sorted(decision["approve"]) == sorted(new), f"history {seed}: {op} {changed}"
            states = candidates
            revisions.append(edges)
    if seed % 4 == 0:
        check_ledger(rng, steps, decisions, labels, set().union(*states), revisions[-1])
    return len(steps)


if __name__ == "__main__":
    with ThreadPoolExecutor(max_workers=4) as pool:
        count = sum(pool.map(check_history, range(128)))
    print(f"Checked {count} decisions against possible transfers, named plans and ledgers")
