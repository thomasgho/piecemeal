import Piecemeal.History
import Piecemeal.Proofs.Invariant

namespace Piecemeal

theorem changes_justified {sources : List Node} {timeline : Timeline} (sinks : List Node)
    (changes : List Change) (history : History)
    (tracked : Tracks sources sinks history.1 timeline) :
    ∃ decisions, (changes.foldl (advance sinks) history).2 = decisions.reverse ++ history.2 ∧
      Justified sources sinks timeline changes decisions ∧
      Tracks sources sinks (changes.foldl (advance sinks) history).1
        (timeline.replay changes decisions) := by
  induction changes generalizing history timeline with
  | nil => exact ⟨[], rfl, tracked_secure tracked, tracked⟩
  | cons change rest next =>
    have recorded :
        (advance sinks history change).2 = (step history.1 sinks change).2 :: history.2 := rfl
    obtain ⟨decisions, later, justified, final⟩ :=
      next (advance sinks history change) (step_tracks change tracked)
    refine ⟨(step history.1 sinks change).2 :: decisions, ?_, ?_, final⟩
    · rw [List.foldl_cons, later, recorded, List.reverse_cons, List.append_assoc,
        List.singleton_append]
    · exact ⟨tracked_secure tracked, step_explains change tracked, justified⟩

theorem history_replayed (sources sinks : List Node) (changes : List Change)
    (separate : ∀ node ∈ sinks, node ∉ sources) :
    Justified sources sinks [] changes (runHistory sources sinks changes).2 ∧
      Tracks sources sinks (runHistory sources sinks changes).1
        (Timeline.replay [] changes (runHistory sources sinks changes).2) := by
  obtain ⟨decisions, reported, justified, final⟩ :=
    changes_justified sinks changes (initialFleet sources, []) (initial_tracks separate)
  have same : (runHistory sources sinks changes).2 = decisions := by
    change (changes.foldl (advance sinks) (initialFleet sources, [])).2.reverse = decisions
    rw [reported, List.append_nil, List.reverse_reverse]
  rw [same]
  exact ⟨justified, final⟩

theorem Plan.run_justified (plan : Plan) :
    Justified plan.sources plan.sinks [] plan.changes plan.run.2 :=
  (history_replayed plan.sources plan.sinks plan.changes plan.separate).1

theorem Plan.run_state (plan : Plan) :
    (∀ edge, edge ∈ plan.run.1.edges ↔
        (Timeline.replay [] plan.changes plan.run.2).current edge) ∧
      ∀ node, exposed plan.run.1.paths node = true ↔
        MayHold plan.sources (Timeline.replay [] plan.changes plan.run.2) node := by
  have tracked := (history_replayed plan.sources plan.sinks plan.changes plan.separate).2
  exact ⟨fun edge ↦ (tracked.grants edge).symm, fun node ↦ (tracked_exposure tracked node).symm⟩

theorem advance_decisions (sinks : List Node) (changes : List Change) (history : History) :
    (changes.foldl (advance sinks) history).2 =
        (changes.foldl (advance sinks) (history.1, [])).2 ++ history.2 ∧
      (changes.foldl (advance sinks) (history.1, [])).2.length = changes.length := by
  induction changes generalizing history with
  | nil => exact ⟨rfl, rfl⟩
  | cons change rest next =>
    have here := next (advance sinks history change)
    have fresh := next (advance sinks (history.1, []) change)
    have recorded : (advance sinks history change).2 =
        (step history.1 sinks change).2 :: history.2 := rfl
    have alone : (advance sinks (history.1, []) change).2 =
        [(step history.1 sinks change).2] := rfl
    have state : (advance sinks (history.1, []) change).1 =
        (advance sinks history change).1 := rfl
    rw [List.foldl_cons, List.foldl_cons]
    constructor
    · rw [here.1, fresh.1, state, recorded, alone, List.append_assoc, List.singleton_append]
    · rw [fresh.1, state, List.length_append, here.2, alone, List.length_singleton,
        List.length_cons]

theorem runHistory_prefix (sources sinks : List Node) (first second : List Change) :
    (runHistory sources sinks (first ++ second)).2.take first.length =
      (runHistory sources sinks first).2 := by
  have split := advance_decisions sinks second
    (first.foldl (advance sinks) (initialFleet sources, []))
  have counted := (advance_decisions sinks first (initialFleet sources, [])).2
  change ((first ++ second).foldl (advance sinks) (initialFleet sources, [])).2.reverse.take _ =
    (first.foldl (advance sinks) (initialFleet sources, [])).2.reverse
  rw [List.foldl_append, split.1, List.reverse_append]
  have length : (first.foldl (advance sinks) (initialFleet sources, [])).2.reverse.length =
      first.length := by
    rw [List.length_reverse]
    exact counted
  rw [← length, List.take_left]

end Piecemeal
