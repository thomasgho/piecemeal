import Piecemeal.Proofs.Step
import Piecemeal.Proofs.Witness

namespace Piecemeal

variable {sources sinks : List Node} {fleet : Fleet} {timeline : Timeline}

structure Tracks (sources sinks : List Node) (fleet : Fleet) (timeline : Timeline) : Prop where
  grants : ∀ edge, timeline.current edge ↔ edge ∈ fleet.edges
  covered : ∀ holds, Possible sources timeline holds →
    ∀ node, holds node = true → exposed fleet.paths node = true
  closed : ClosedUnder fleet.edges (fun node ↦ exposed fleet.paths node = true)
  grounded : Grounded sources timeline fleet.paths
  simple : Simple fleet.paths
  ordered : Ordered fleet.paths
  safe : Safe fleet sinks

theorem tracked_exposure (tracked : Tracks sources sinks fleet timeline) (node : Node) :
    MayHold sources timeline node ↔ exposed fleet.paths node = true := by
  constructor
  · rintro ⟨holds, possible, held⟩
    exact tracked.covered holds possible node held
  · intro known
    obtain ⟨trail, member, same⟩ := List.any_eq_true.mp known
    have equal : trail.node = node := eq_of_beq same
    rw [← equal]
    exact flow_is_possible (tracked.grounded trail member)

theorem tracked_secure (tracked : Tracks sources sinks fleet timeline) :
    Secure sources sinks timeline := by
  intro sink isSink held
  exact tracked.safe sink isSink ((tracked_exposure tracked sink).mp held)

theorem initial_ordered (sources : List Node) : Ordered (initialFleet sources).paths := by
  induction sources with
  | nil => trivial
  | cons source rest next =>
    refine ⟨?_, next⟩
    intro node inside
    cases inside

theorem initial_tracks (separate : ∀ node ∈ sinks, node ∉ sources) :
    Tracks sources sinks (initialFleet sources) [] where
  grants := by
    intro edge
    constructor
    · exact False.elim
    · intro member
      cases member
  covered := by
    intro holds possible node held
    rw [possible] at held
    exact (exposed_initial sources node).mpr (List.contains_iff_mem.mp held)
  closed := by
    intro edge member
    cases member
  grounded := by
    intro trail member
    obtain ⟨node, isSource, origin⟩ := List.mem_map.mp member
    subst trail
    exact .source isSource
  simple := by
    intro trail member
    obtain ⟨source, isSource, origin⟩ := List.mem_map.mp member
    subst trail
    refine ⟨List.nodup_cons.mpr ⟨List.not_mem_nil, List.nodup_nil⟩, ?_⟩
    intro node inside
    rw [List.mem_singleton.mp inside]
    exact (exposed_initial sources source).mpr isSource
  ordered := initial_ordered sources
  safe := initial_safe sources sinks separate

theorem moves_covered {grants : Grants} {before holds : Exposure} (property : Node → Prop)
    (closed : ∀ edge, grants edge → property edge.1 → property edge.2)
    (start : ∀ node, before node = true → property node)
    (moves : Moves grants before holds) : ∀ node, holds node = true → property node := by
  induction moves with
  | stay => exact start
  | move edge live _ covered =>
    intro node held
    unfold transfer at held
    rcases Bool.or_eq_true_iff.mp held with old | moved
    · exact covered node old
    · have parts := (Bool.and_eq_true _ _).mp moved
      have arrived : node = edge.2 := eq_of_beq parts.1
      rw [arrived]
      exact closed edge live (covered edge.1 parts.2)

theorem candidate_grants (tracked : Tracks sources sinks fleet timeline) (change : Change)
    (edge : Edge) :
    change.apply timeline.current edge ↔ edge ∈ candidateEdges fleet change := by
  rw [mem_candidateEdges]
  cases change with
  | add edges => exact or_congr_left (tracked.grants edge)
  | remove edges => exact and_congr_left' (tracked.grants edge)

theorem candidate_grounded (tracked : Tracks sources sinks fleet timeline) (change : Change) :
    Grounded sources (change.apply timeline.current :: timeline)
      (closure fleet.paths (candidateEdges fleet change)) := by
  apply closure_grounded
  · intro trail old
    exact .wait (tracked.grounded trail old)
  · intro edge live
    exact (candidate_grants tracked change edge).mpr live

theorem rejection_tracks (tracked : Tracks sources sinks fleet timeline) :
    Tracks sources sinks fleet (timeline.current :: timeline) where
  grants := tracked.grants
  covered := by
    rintro holds ⟨before, earlier, moves⟩
    apply moves_covered _ _ (tracked.covered before earlier) moves
    intro edge live
    exact tracked.closed edge ((tracked.grants edge).mp live)
  closed := tracked.closed
  grounded := by
    intro trail old
    exact .wait (tracked.grounded trail old)
  simple := tracked.simple
  ordered := tracked.ordered
  safe := tracked.safe

theorem approval_tracks (tracked : Tracks sources sinks fleet timeline) (change : Change)
    (clear : findSink (closure fleet.paths (candidateEdges fleet change)) sinks = none) :
    Tracks sources sinks
      ⟨closure fleet.paths (candidateEdges fleet change), candidateEdges fleet change⟩
      (change.apply timeline.current :: timeline) where
  grants := candidate_grants tracked change
  covered := by
    rintro holds ⟨before, earlier, moves⟩
    let reached (node : Node) : Prop :=
      exposed (closure fleet.paths (candidateEdges fleet change)) node = true
    apply moves_covered reached _ _ moves
    · intro edge live
      exact closure_is_closed _ _ edge ((candidate_grants tracked change edge).mp live)
    · intro node held
      exact closure_retains _ _ node (tracked.covered before earlier node held)
  closed := closure_is_closed _ _
  grounded := candidate_grounded tracked change
  simple := closure_simple _ _ tracked.simple
  ordered := closure_ordered _ _ tracked.simple tracked.ordered
  safe := by
    have safe := step_preserves_safety fleet sinks change tracked.safe
    rw [step_approves fleet sinks change clear] at safe
    exact safe

theorem step_tracks (change : Change) (tracked : Tracks sources sinks fleet timeline) :
    Tracks sources sinks (step fleet sinks change).1
      (timeline.record change (step fleet sinks change).2) := by
  cases hit : findSink (closure fleet.paths (candidateEdges fleet change)) sinks with
  | some path =>
    rw [step_rejects fleet sinks change path hit]
    exact rejection_tracks tracked
  | none =>
    rw [step_approves fleet sinks change hit]
    exact approval_tracks tracked change hit

theorem step_explains (change : Change) (tracked : Tracks sources sinks fleet timeline) :
    Explains sources sinks timeline change (step fleet sinks change).2 := by
  cases hit : findSink (closure fleet.paths (candidateEdges fleet change)) sinks with
  | some path =>
    rw [step_rejects fleet sinks change path hit]
    obtain ⟨member, isSink⟩ := findSink_some hit
    obtain ⟨newer, older, split, clear⟩ := findSink_oldest hit
    have distinct := (closure_simple _ _ tracked.simple path member).1
    have ordered := closure_ordered _ (candidateEdges fleet change) tracked.simple tracked.ordered
    rw [split] at ordered
    have apart : ∀ node ∈ path.previous, node ∉ sinks := by
      intro node inside reached
      obtain ⟨trail, present, same⟩ := List.any_eq_true.mp (ordered_split ordered node inside)
      have equal : trail.node = node := eq_of_beq same
      rw [← equal] at reached
      exact clear trail present reached
    exact ⟨path.node, path.previous, rfl, isSink, distinct, apart,
      candidate_grounded tracked change path member⟩
  | none =>
    rw [step_approves fleet sinks change hit]
    obtain ⟨distinct, listed⟩ := newlyExposed_exact fleet.paths (candidateEdges fleet change)
    refine ⟨distinct, ?_⟩
    intro node
    rw [tracked_exposure (approval_tracks tracked change hit) node, tracked_exposure tracked node]
    exact listed node

end Piecemeal
