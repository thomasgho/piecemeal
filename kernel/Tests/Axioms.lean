import Lean
import Piecemeal

open Lean

run_cmd do
  let env ← getEnv
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for (name, info) in env.constants do
    unless info.isTheorem || info.isAxiom do continue
    let some index := env.getModuleIdxFor? name | continue
    unless (`Piecemeal).isPrefixOf env.header.moduleNames[index.toNat]! do continue
    for axiomName in ← collectAxioms name do
      unless allowed.contains axiomName do
        throwError "{name} depends on unexpected axiom {axiomName}"
