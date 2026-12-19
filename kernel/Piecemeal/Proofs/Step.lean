import Piecemeal.Step
import Piecemeal.Proofs.Closure

namespace Piecemeal

theorem initial_safe (sources sinks : List Node)
    (separate : ∀ node ∈ sinks, node ∉ sources) :
    Safe (initialFleet sources) sinks := by
  intro node sink known
  obtain ⟨path, member, same⟩ := List.any_eq_true.mp known
  obtain ⟨source, isSource, origin⟩ := List.mem_map.mp member
  subst path
  have equal : source = node := eq_of_beq same
  rw [equal] at isSource
  exact separate node sink isSource

theorem rejection_preserves_fleet (fleet : Fleet) (sinks : List Node) (change : Change)
    (witness : List Node) (denied : (step fleet sinks change).2 = .reject witness) :
    (step fleet sinks change).1 = fleet := by
  dsimp only [step] at denied ⊢
  split at denied
  · rfl
  · contradiction

theorem findSink_iff_exposed (paths : Trails) (sinks : List Node) :
    (findSink paths sinks).isSome = true ↔
      ∃ node ∈ sinks, exposed paths node = true := by
  rw [findSink, List.find?_isSome]
  constructor
  · rintro ⟨path, member, sink⟩
    refine ⟨path.node, List.contains_iff_mem.mp sink, ?_⟩
    exact List.any_eq_true.mpr ⟨path, member, beq_self_eq_true _⟩
  · rintro ⟨node, sink, known⟩
    obtain ⟨path, member, same⟩ := List.any_eq_true.mp known
    have equal : path.node = node := eq_of_beq same
    rw [← equal] at sink
    exact ⟨path, member, List.contains_iff_mem.mpr sink⟩

theorem reject_iff_reachable (fleet : Fleet) (sinks : List Node) (change : Change) :
    (∃ witness, (step fleet sinks change).2 = .reject witness) ↔
    ∃ sink ∈ sinks, Reachable (exposed fleet.paths) (candidateEdges fleet change) sink := by
  simp only [← closure_exact]
  rw [← findSink_iff_exposed]
  dsimp only [step]
  cases findSink (closure fleet.paths (candidateEdges fleet change)) sinks with
  | none => simp
  | some path => simp

theorem step_preserves_safety (fleet : Fleet) (sinks : List Node) (change : Change)
    (safe : Safe fleet sinks) : Safe (step fleet sinks change).1 sinks := by
  dsimp only [step]
  split
  · exact safe
  · rename_i noHit
    intro node sink known
    have hit := (findSink_iff_exposed _ sinks).mpr ⟨node, sink, known⟩
    rw [noHit] at hit
    contradiction

end Piecemeal
