import Piecemeal.Proofs.Closure

namespace Piecemeal

variable {sources : List Node} {timeline : Timeline}

def Grounded (sources : List Node) (timeline : Timeline) (paths : Trails) : Prop :=
  ∀ trail ∈ paths, Flow sources timeline trail.node trail.previous

def Simple (paths : Trails) : Prop :=
  ∀ trail ∈ paths, trail.reversedNodes.Nodup

def Ordered : Trails → Prop
  | [] => True
  | trail :: older => (∀ node ∈ trail.previous, exposed older node = true) ∧ Ordered older

theorem ordered_split {newer older : Trails} {trail : Trail}
    (ordered : Ordered (newer ++ trail :: older)) :
    ∀ node ∈ trail.previous, exposed older node = true := by
  induction newer with
  | nil => exact ordered.1
  | cons _ rest next => exact next ordered.2

theorem ordered_visits {paths : Trails} {trail : Trail} (ordered : Ordered paths)
    (member : trail ∈ paths) : ∀ node ∈ trail.reversedNodes, exposed paths node = true := by
  obtain ⟨newer, older, split⟩ := List.append_of_mem member
  subst split
  intro node inside
  rcases List.mem_cons.mp inside with same | earlier
  · rw [same]
    exact List.any_eq_true.mpr ⟨trail, member, beq_self_eq_true _⟩
  · obtain ⟨recorded, present, named⟩ :=
      List.any_eq_true.mp (ordered_split ordered node earlier)
    have later : recorded ∈ newer ++ trail :: older :=
      List.mem_append_right _ (List.mem_cons_of_mem _ present)
    exact List.any_eq_true.mpr ⟨recorded, later, named⟩

theorem extend_grounded {grants : Grants} {paths : Trails} {edge : Edge}
    (grounded : Grounded sources (grants :: timeline) paths)
    (live : grants edge) (active : enabled paths edge = true) :
    Grounded sources (grants :: timeline) (extend paths edge) := by
  obtain ⟨source, present, origin, extended⟩ := extend_source active
  rw [extended]
  intro trail member
  rcases List.mem_cons.mp member with new | old
  · rw [new]
    apply Flow.hop _ (grounded source present)
    rw [origin]
    exact live
  · exact grounded trail old

theorem closure_grounded {grants : Grants} (paths : Trails) (edges : List Edge)
    (grounded : Grounded sources (grants :: timeline) paths)
    (live : ∀ edge ∈ edges, grants edge) :
    Grounded sources (grants :: timeline) (closure paths edges) := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    exact grounded
  | case2 paths edges edge found next =>
    rw [closure, found]
    apply next
    · exact extend_grounded grounded (live edge (List.mem_of_find?_eq_some found))
        (List.find?_some found)
    · intro remaining present
      exact live remaining (List.mem_of_mem_erase present)

theorem extend_simple {paths : Trails} {edge : Edge} (simple : Simple paths)
    (ordered : Ordered paths) (active : enabled paths edge = true) :
    Simple (extend paths edge) := by
  obtain ⟨source, present, _, extended⟩ := extend_source active
  intro trail member
  rw [extended] at member
  rcases List.mem_cons.mp member with new | old
  · rw [new]
    apply List.nodup_cons.mpr
    refine ⟨?_, simple source present⟩
    intro inside
    exact enabled_target active (ordered_visits ordered present edge.2 inside)
  · exact simple trail old

theorem extend_ordered {paths : Trails} {edge : Edge} (ordered : Ordered paths)
    (active : enabled paths edge = true) : Ordered (extend paths edge) := by
  obtain ⟨source, present, _, extended⟩ := extend_source active
  rw [extended]
  exact ⟨ordered_visits ordered present, ordered⟩

theorem closure_ordered (paths : Trails) (edges : List Edge) (ordered : Ordered paths) :
    Ordered (closure paths edges) := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    exact ordered
  | case2 paths edges edge found next =>
    rw [closure, found]
    exact next (extend_ordered ordered (List.find?_some found))

theorem closure_simple (paths : Trails) (edges : List Edge) (simple : Simple paths)
    (ordered : Ordered paths) : Simple (closure paths edges) := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    exact simple
  | case2 paths edges edge found next =>
    rw [closure, found]
    have active := List.find?_some found
    exact next (extend_simple simple ordered active) (extend_ordered ordered active)

theorem flow_is_possible {node : Node} {previous : List Node}
    (flow : Flow sources timeline node previous) : MayHold sources timeline node := by
  induction flow with
  | source isSource => exact ⟨_, rfl, List.contains_iff_mem.mpr isSource⟩
  | wait _ earlier =>
    obtain ⟨holds, possible, held⟩ := earlier
    exact ⟨holds, ⟨holds, possible, .stay⟩, held⟩
  | hop live _ earlier =>
    obtain ⟨holds, ⟨before, possible, moves⟩, held⟩ := earlier
    exact ⟨_, ⟨before, possible, .move _ live moves⟩,
      transfer_exposes_destination holds _ _ held⟩

theorem flow_starts_at_source {node : Node} {previous : List Node}
    (flow : Flow sources timeline node previous) :
    ∃ source ∈ sources, (node :: previous).getLast? = some source := by
  induction flow with
  | source isSource => exact ⟨_, isSource, rfl⟩
  | wait _ earlier => exact earlier
  | hop _ _ earlier =>
    obtain ⟨source, isSource, last⟩ := earlier
    refine ⟨source, isSource, ?_⟩
    rw [List.getLast?_cons_cons]
    exact last

theorem mayHold_iff_flow {sources : List Node} {timeline : Timeline} {node : Node} :
    MayHold sources timeline node ↔ ∃ previous, Flow sources timeline node previous := by
  constructor
  · rintro ⟨holds, possible, held⟩
    induction timeline generalizing holds node with
    | nil =>
      rw [possible] at held
      exact ⟨[], .source (List.contains_iff_mem.mp held)⟩
    | cons grants rest earlier =>
      obtain ⟨before, origin, moves⟩ := possible
      induction moves generalizing node with
      | stay =>
        obtain ⟨previous, flow⟩ := earlier before origin held
        exact ⟨previous, .wait flow⟩
      | move edge live _ reached =>
        unfold transfer at held
        rcases Bool.or_eq_true_iff.mp held with old | moved
        · exact reached old
        · have parts := (Bool.and_eq_true _ _).mp moved
          obtain ⟨previous, flow⟩ := reached parts.2
          rw [eq_of_beq parts.1]
          exact ⟨edge.1 :: previous, .hop live flow⟩
  · rintro ⟨previous, flow⟩
    exact flow_is_possible flow

end Piecemeal
