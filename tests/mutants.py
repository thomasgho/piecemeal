"""Each mutant is a plausible kernel bug that must not pass the proofs.

A mutant that builds shows that no proof depends on the mutated code. A mutant that fails
may only have broken a proof script, so this test cannot show that the theorems are tight.

The kernel's reader is tested and not proved. Its mutants must not pass the session test.
"""

import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KERNEL = Path(sys.argv[1] if len(sys.argv) > 1 else "kernel")
SOURCES = ("Piecemeal", "Piecemeal.lean", "lakefile.toml", "lake-manifest.json", "lean-toolchain")
READER = (*SOURCES, "Worker", "Main.lean")
SESSION = Path(__file__).with_name("session.py")

# (name, definition file, original, mutation)
MUTANTS = [
    ("closure ignores grants", "Closure.lean",
     "closure (extend paths edge) (edges.erase edge)", "closure paths (edges.erase edge)"),
    ("trail skips its predecessor", "Closure.lean",
     "source.map Trail.reversedNodes", "source.map Trail.previous"),
    ("an added grant is dropped", "Step.lean",
     "(edges.filter", "((edges.drop 1).filter"),
    ("a removal is ignored", "Step.lean",
     "!edges.contains edge", "!(edges.drop 1).contains edge"),
    ("approval invents a grant", "Step.lean",
     "(⟨paths, edges⟩, .approve", "(⟨paths, edges.map Prod.swap ++ edges⟩, .approve"),
    ("approval keeps stale exposure", "Step.lean",
     "(⟨paths, edges⟩, .approve", "(⟨fleet.paths, edges⟩, .approve"),
    ("approval hides new exposure", "Step.lean",
     "after.length - before.length", "after.length - before.length - 1"),
    ("approval lists nodes twice", "Step.lean",
     "added.reverse.map Trail.node", "(added ++ added).reverse.map Trail.node"),
    ("witness runs through a sink", "Step.lean",
     "if sinks.contains path.node then some path else oldest",
     "if sinks.contains path.node && oldest.isNone then some path else oldest"),
    ("witness is reversed", "Step.lean",
     ".reject path.reversedNodes.reverse", ".reject path.reversedNodes"),
    ("fast closure forgets the edges a newly exposed node enables", "Queued.lean",
     "((ready.erase place).insertMany (out.getD edge.2 []))", "(ready.erase place)"),
    ("fast closure starts without the edges that are enabled", "Queued.lean",
     "((∅ : Std.TreeSet Nat).insertMany (readyPlaces known edges))", "(∅ : Std.TreeSet Nat)"),
    ("fast closure lists edges under their targets", "Queued.lean",
     "found.insert edge.1 (place :: found.getD edge.1 [])",
     "found.insert edge.2 (place :: found.getD edge.2 [])"),
    ("fast closure readies the edges into exposed nodes", "Queued.lean",
     "known.contains placed.1.1", "known.contains placed.1.2"),
    ("fast closure extends the trail of an edge's target", "Queued.lean",
     "((trails[edge.1]?).map Trail.reversedNodes)", "((trails[edge.2]?).map Trail.reversedNodes)"),
    ("fast closure finds a node's oldest trail", "Queued.lean",
     "paths.foldr (fun path found ↦ found.insert path.node path) ∅",
     "paths.foldl (fun found path ↦ found.insert path.node path) ∅"),
    ("fast kernel keeps a removed grant", "Fast.lean",
     "candidateEdges indexed.fleet (.remove removed)",
     "candidateEdges indexed.fleet (.remove (removed.drop 1))"),
    ("fast kernel skips enabled grants", "Fast.lean",
     "if fresh.any (enabledFast indexed.known) then",
     "if fresh.all (enabledFast indexed.known) then"),
    ("history starts with a decision", "History.lean",
     "(initialFleet sources, [])", "(initialFleet sources, [.approve []])"),
    ("fast kernel forgets a grant in its index", "Fast.lean",
     "(fun kept edge ↦ kept.insert edge) granted", "(fun kept edge ↦ kept.erase edge) granted"),
    ("fast kernel keeps a removed grant in its index", "Fast.lean",
     "(fun kept edge ↦ kept.erase edge) granted", "(fun kept edge ↦ kept.insert edge) granted"),
    ("a session forgets a change", "Fast.lean",
     "followFast sinks (stepFast indexed sinks change).1 rest", "followFast sinks indexed rest"),
    ("changes are decided backwards", "History.lean",
     "changes.foldl (advance sinks) start", "changes.reverse.foldl (advance sinks) start"),
    ("an edge is taken to be in force", "Fast.lean",
     "edges.all indexed.granted.contains", "edges.any indexed.granted.contains"),
    ("a rejected change is kept", "Fast.lean",
     "| some path => (indexed, .reject path.reversedNodes.reverse)",
     "| some path => (⟨indexed.fleet, indexed.known, insertFast indexed.granted fresh⟩,\n"
     "      .reject path.reversedNodes.reverse)"),
]

# (name, file, original, mutation)
READERS = [
    ("a session goes on after a line it cannot read", "Main.lean",
     "  | .error message => refuse message\n\ndef main",
     "  | .error _ => follow input output session\n\ndef main"),
    ("a line that was cut short is answered", "Main.lean",
     'if next.endsWith "\\n" then some', "if !next.isEmpty then some"),
    ("a session starts with any names", "Worker/Protocol.lean",
     '  unless (sources ++ sinks).all validName do throw "invalid node name"\n', ""),
    ("a change may name anything", "Worker/Protocol.lean",
     '  unless (names (change, none)).all validName do throw "invalid node name"\n', ""),
    ("a question may name anything", "Worker/Protocol.lean",
     '  unless (flat edges).all validName do throw "invalid node name"\n', ""),
    ("a name may hold a comma", "Worker/Protocol.lean",
     '"_-.:/".toList.contains char', '"_-.:/,".toList.contains char'),
    ("a session takes any edge in force for all of them", "Worker/Protocol.lean",
     "if indexed.holds edges then", "if edges.any indexed.granted.contains then"),
    ("sources and sinks may overlap", "Worker/Protocol.lean",
     '  unless sinks.all (!sources.contains ·) do throw "sources and sinks overlap"\n', ""),
]


def build(mutant):
    name, file, original, mutation = mutant
    with tempfile.TemporaryDirectory() as tmp:
        for source in SOURCES:
            path = KERNEL / source
            copy = shutil.copytree if path.is_dir() else shutil.copy
            copy(path, Path(tmp) / source)
        if file:
            target = Path(tmp) / "Piecemeal" / file
            text = target.read_text()
            if text.count(original) != 1:
                return f"{name}: expected exactly one {original!r} in {file}"
            target.write_text(text.replace(original, mutation))
        result = subprocess.run(
            ["lake", "build", "Piecemeal"], cwd=tmp, capture_output=True, text=True, timeout=300
        )
    if not file:
        return None if result.returncode == 0 else f"{name}: {result.stdout}{result.stderr}"
    if result.returncode == 0:
        return f"{name}: every proof still holds"
    if "error: Piecemeal/Proofs/" not in result.stdout:
        return f"{name}: expected a proof to fail\n{result.stdout}"
    return None


def read(mutant):
    name, file, original, mutation = mutant
    with tempfile.TemporaryDirectory() as tmp:
        for source in READER:
            path = KERNEL / source
            copy = shutil.copytree if path.is_dir() else shutil.copy
            copy(path, Path(tmp) / source)
        target = Path(tmp) / file
        text = target.read_text()
        if text.count(original) != 1:
            return f"{name}: expected exactly one {original!r} in {file}"
        target.write_text(text.replace(original, mutation))
        built = subprocess.run(
            ["lake", "build", "kernel"], cwd=tmp, capture_output=True, text=True, timeout=600
        )
        if built.returncode != 0:
            return f"{name}: the mutant does not build\n{built.stdout}"
        kernel = Path(tmp) / ".lake/build/bin/kernel"
        tested = subprocess.run(
            [sys.executable, "-B", str(SESSION), str(kernel)], capture_output=True, text=True
        )
    return None if tested.returncode != 0 else f"{name}: the session test still passes"


if __name__ == "__main__":
    unchanged = ("the unchanged kernel", None, None, None)
    with ThreadPoolExecutor(max_workers=4) as pool:
        failures = [failure for failure in pool.map(build, [unchanged, *MUTANTS]) if failure]
        failures += [failure for failure in pool.map(read, READERS) if failure]
    if failures:
        sys.exit("\n".join(failures))
    print(f"Rejected {len(MUTANTS)} kernel mutants and {len(READERS)} of its reader")
