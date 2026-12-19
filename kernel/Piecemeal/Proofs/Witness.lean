import Piecemeal.Proofs.Closure

namespace Piecemeal

variable {sources : List Node} {timeline : Timeline}

def Grounded (sources : List Node) (timeline : Timeline) (paths : Trails) : Prop :=
  ∀ trail ∈ paths, Flow sources timeline trail.node trail.previous

def Simple (paths : Trails) : Prop :=
  ∀ trail ∈ paths, trail.reversedNodes.Nodup ∧
    ∀ node ∈ trail.reversedNodes, exposed paths node = true

def Ordered : Trails → Prop
  | [] => True
  | trail :: older => (∀ node ∈ trail.previous, exposed older node = true) ∧ Ordered older

theorem ordered_split {newer older : Trails} {trail : Trail}
    (ordered : Ordered (newer ++ trail :: older)) :
    ∀ node ∈ trail.previous, exposed older node = true := by
  induction newer with
  | nil => exact ordered.1
  | cons _ rest next => exact next ordered.2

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
    (active : enabled paths edge = true) : Simple (extend paths edge) := by
  obtain ⟨source, present, origin, extended⟩ := extend_source active
  obtain ⟨distinct, visited⟩ := simple source present
  intro trail member
  rw [extended] at member
  rcases List.mem_cons.mp member with new | old
  · rw [new]
    constructor
    · apply List.nodup_cons.mpr
      exact ⟨fun inside ↦ enabled_target active (visited edge.2 inside), distinct⟩
    · intro node inside
      rcases List.mem_cons.mp inside with target | earlier
      · exact (exposed_extend paths edge node).mpr (.inl target)
      · exact (exposed_extend paths edge node).mpr (.inr (visited node earlier))
  · obtain ⟨unique, known⟩ := simple trail old
    refine ⟨unique, ?_⟩
    intro node inside
    exact (exposed_extend paths edge node).mpr (.inr (known node inside))

theorem closure_simple (paths : Trails) (edges : List Edge) (simple : Simple paths) :
    Simple (closure paths edges) := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    exact simple
  | case2 paths edges edge found next =>
    rw [closure, found]
    exact next (extend_simple simple (List.find?_some found))

theorem extend_ordered {paths : Trails} {edge : Edge} (simple : Simple paths)
    (ordered : Ordered paths) (active : enabled paths edge = true) :
    Ordered (extend paths edge) := by
  obtain ⟨source, present, _, extended⟩ := extend_source active
  rw [extended]
  exact ⟨(simple source present).2, ordered⟩

theorem closure_ordered (paths : Trails) (edges : List Edge) (simple : Simple paths)
    (ordered : Ordered paths) : Ordered (closure paths edges) := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    exact ordered
  | case2 paths edges edge found next =>
    rw [closure, found]
    have active := List.find?_some found
    exact next (extend_simple simple active) (extend_ordered simple ordered active)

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
