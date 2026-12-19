import Lean
import Piecemeal

open Lean

run_cmd do
  let env ← getEnv
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for (name, info) in env.constants do
    let some index := env.getModuleIdxFor? name | continue
    unless (`Piecemeal).isPrefixOf env.header.moduleNames[index.toNat]! do continue
    -- Compiled code must be the definitions the proofs are about. Lean itself overrides
    -- the constructor index of every inductive type.
    let generated := match name with
      | .str _ "ctorIdx" => true
      | _ => false
    if !generated && ((Compiler.getImplementedBy? env name).isSome || isExtern env name) then
      throwError "{name} runs code other than its definition"
    unless info.isTheorem || info.isAxiom do continue
    for axiomName in ← collectAxioms name do
      unless allowed.contains axiomName do
        throwError "{name} depends on unexpected axiom {axiomName}"
