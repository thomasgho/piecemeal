import itertools
import json
import random
import subprocess
from concurrent.futures import ThreadPoolExecutor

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
    revision = 0
    for edge in itertools.pairwise(path):
        while revision < len(revisions) and edge not in revisions[revision]:
            revision += 1
        assert revision < len(revisions), f"no chronological path for {path}"


def check_worker(steps):
    request = {
        "protocol": "piecemeal/1",
        "sources": sorted(SOURCES),
        "sinks": sorted(SINKS),
        "steps": steps,
    }
    result = subprocess.run(
        ["dist/libexec/piecemeal/kernel", "check"],
        input=json.dumps(request) + "\n",
        capture_output=True,
        text=True,
        timeout=5,
        check=True,
    )
    return json.loads(result.stdout)["decisions"]


def check_cli(steps, decisions, labels):
    plan = {
        "version": 1,
        "sources": [labels[n] for n in sorted(SOURCES)],
        "sinks": [labels[n] for n in sorted(SINKS)],
        "steps": [
            {op: [[labels[a], labels[b]] for a, b in edges] for op, edges in change.items() if edges}
            for change in steps
        ],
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
            path = [labels[n] for n in decision["reject"]]
            assert actual == {"decision": "reject", "code": "PM001", "witness": path}
        else:
            new = [labels[n] for n in decision["approve"]]
            assert actual == {"decision": "approve", "newly_exposed": new}


def check_history(seed):
    rng = random.Random(seed)
    steps = []
    for _ in range(30):
        change = {"add": [], "remove": []}
        change[rng.choice(("add", "remove"))] = rng.sample(EDGES, rng.randint(1, 5))
        steps.append(change)

    decisions = check_worker(steps)
    labels = ["a", "A", "docs:v1", "git:/repo", "node-10", "node-2"]
    rng.shuffle(labels)
    check_cli(steps, decisions, labels)
    states = {SOURCES}
    revisions = [set()]
    for change, decision in zip(steps, decisions, strict=True):
        edges = (revisions[-1] - set(change["remove"])) | set(change["add"])
        candidates = possible_states(states, edges)
        if any(state & SINKS for state in candidates):
            check_witness(decision["reject"], revisions + [edges])
        else:
            new = set().union(*candidates) - set().union(*states)
            assert sorted(decision["approve"]) == sorted(new), f"history {seed}: {change}"
            states = candidates
            revisions.append(edges)
    return len(steps)


if __name__ == "__main__":
    with ThreadPoolExecutor(max_workers=4) as pool:
        count = sum(pool.map(check_history, range(128)))
    print(f"Checked {count} decisions against possible transfers and named CLI plans")
