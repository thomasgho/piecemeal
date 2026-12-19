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
    ("added grants are dropped", "Step.lean",
     "(retained ++ change.add).eraseDups", "retained.eraseDups"),
    ("removals are ignored", "Step.lean",
     "fleet.edges.filter (fun edge ↦ !change.remove.contains edge)", "fleet.edges"),
    ("approval invents a grant", "Step.lean",
     "(⟨paths, edges⟩, .approve", "(⟨paths, edges.map Prod.swap ++ edges⟩, .approve"),
    ("approval keeps stale exposure", "Step.lean",
     "(⟨paths, edges⟩, .approve", "(⟨fleet.paths, edges⟩, .approve"),
    ("approval hides new exposure", "Step.lean",
     "after.length - before.length", "after.length - before.length - 1"),
    ("approval lists nodes twice", "Step.lean",
     "added.reverse.map Trail.node", "(added ++ added).reverse.map Trail.node"),
    ("witness is reversed", "Step.lean",
     ".reject path.reversedNodes.reverse", ".reject path.reversedNodes"),
    ("history starts with a decision", "History.lean",
     "(initialFleet sources, [])", "(initialFleet sources, [.approve []])"),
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
