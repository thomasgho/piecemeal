"""Each mutant is a plausible kernel bug that must not pass the proofs.

A mutant that builds shows that no proof depends on the mutated code. A mutant that fails
may only have broken a proof script, so this test cannot show that the theorems are tight.
"""

import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KERNEL = Path(sys.argv[1] if len(sys.argv) > 1 else "kernel")
SOURCES = ("Piecemeal", "Piecemeal.lean", "lakefile.toml", "lake-manifest.json", "lean-toolchain")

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
    ("fast kernel trusts a stale set", "Fast.lean",
     "closureFast (known.insert edge.2) (extend paths edge)",
     "closureFast known (extend paths edge)"),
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


if __name__ == "__main__":
    unchanged = ("the unchanged kernel", None, None, None)
    with ThreadPoolExecutor(max_workers=4) as pool:
        failures = [failure for failure in pool.map(build, [unchanged, *MUTANTS]) if failure]
    if failures:
        sys.exit("\n".join(failures))
    print(f"Rejected {len(MUTANTS)} kernel mutants")
