import Piecemeal.History
import Piecemeal.Proofs.Invariant

namespace Piecemeal

theorem changes_justified {sources : List Node} {timeline : Timeline} (sinks : List Node)
    (changes : List Change) (history : History)
    (tracked : Tracks sources sinks history.1 timeline) :
    ∃ decisions, (changes.foldl (advance sinks) history).2 = decisions.reverse ++ history.2 ∧
      Justified sources sinks timeline changes decisions := by
  induction changes generalizing history timeline with
  | nil => exact ⟨[], rfl, tracked_secure tracked⟩
  | cons change rest next =>
    have recorded :
        (advance sinks history change).2 = (step history.1 sinks change).2 :: history.2 := rfl
    obtain ⟨decisions, later, justified⟩ :=
      next (advance sinks history change) (step_tracks change tracked)
    refine ⟨(step history.1 sinks change).2 :: decisions, ?_, ?_⟩
    · rw [List.foldl_cons, later, recorded, List.reverse_cons, List.append_assoc,
        List.singleton_append]
    · exact ⟨tracked_secure tracked, step_explains change tracked, justified⟩

theorem history_justified (sources sinks : List Node) (changes : List Change)
    (separate : ∀ node ∈ sinks, node ∉ sources) :
    Justified sources sinks [] changes (runHistory sources sinks changes).2 := by
  obtain ⟨decisions, reported, justified⟩ :=
    changes_justified sinks changes (initialFleet sources, []) (initial_tracks separate)
  have same : (runHistory sources sinks changes).2 = decisions := by
    change (changes.foldl (advance sinks) (initialFleet sources, [])).2.reverse = decisions
    rw [reported, List.append_nil, List.reverse_reverse]
  rw [same]
  exact justified

theorem Plan.run_justified (plan : Plan) :
    Justified plan.sources plan.sinks [] plan.changes plan.run.2 :=
  history_justified plan.sources plan.sinks plan.changes plan.separate

end Piecemeal
