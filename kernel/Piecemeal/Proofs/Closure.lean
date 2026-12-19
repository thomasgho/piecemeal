import Piecemeal.Closure
import Piecemeal.Proofs.Exposure

namespace Piecemeal

def ClosedUnder (edges : List Edge) (property : Node → Prop) : Prop :=
  ∀ edge ∈ edges, property edge.1 → property edge.2

theorem exposed_extend (paths : Trails) (edge : Edge) (node : Node) :
    exposed (extend paths edge) node = true ↔
      node = edge.2 ∨ exposed paths node = true := by
  unfold extend exposed
  simp only [List.any_cons, Bool.or_eq_true, beq_iff_eq]
  rw [eq_comm]

theorem enabled_source {paths : Trails} {edge : Edge} (active : enabled paths edge = true) :
    exposed paths edge.1 = true := by
  unfold enabled at active
  exact ((Bool.and_eq_true _ _).mp active).1

theorem enabled_target {paths : Trails} {edge : Edge} (active : enabled paths edge = true) :
    exposed paths edge.2 ≠ true := by
  intro known
  unfold enabled at active
  rw [known] at active
  exact Bool.false_ne_true ((Bool.and_eq_true _ _).mp active).2

theorem extend_source {paths : Trails} {edge : Edge} (active : enabled paths edge = true) :
    ∃ source ∈ paths, source.node = edge.1 ∧
      extend paths edge = ⟨edge.2, source.reversedNodes⟩ :: paths := by
  obtain ⟨origin, present, same⟩ := List.any_eq_true.mp (enabled_source active)
  cases found : paths.find? (fun path ↦ path.node == edge.1) with
  | none => exact absurd same (List.find?_eq_none.mp found origin present)
  | some source =>
    have sameNode : (source.node == edge.1) = true :=
      List.find?_some (p := fun (path : Trail) ↦ path.node == edge.1) found
    refine ⟨source, List.mem_of_find?_eq_some found, eq_of_beq sameNode, ?_⟩
    unfold extend
    rw [found]
    rfl

theorem extend_eq_transfer (paths : Trails) (edge : Edge) (active : enabled paths edge = true) :
    exposed (extend paths edge) = transfer (exposed paths) edge.1 edge.2 := by
  funext node
  rw [transfer, enabled_source active, Bool.and_true, Bool.or_comm, Bool.beq_comm]
  unfold exposed extend
  rw [List.any_cons]

theorem closure_retains (paths : Trails) (edges : List Edge) (node : Node)
    (known : exposed paths node = true) : exposed (closure paths edges) node = true := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    exact known
  | case2 paths edges edge found next =>
    rw [closure, found]
    apply next
    rw [extend_eq_transfer paths edge (List.find?_some found)]
    exact transfer_preserves_exposure _ _ _ node known

theorem closure_is_closed (paths : Trails) (edges : List Edge) :
    ClosedUnder edges (fun node ↦ exposed (closure paths edges) node = true) := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    intro edge member source
    have inactive := List.find?_eq_none.mp done edge member
    change exposed paths edge.1 = true at source
    change exposed paths edge.2 = true
    by_cases known : exposed paths edge.2 = true
    · exact known
    · have active : enabled paths edge = true := by
        unfold enabled
        rw [source, Bool.true_and, Bool.not_eq_true']
        exact Bool.eq_false_iff.mpr known
      exact False.elim (inactive active)
  | case2 paths edges chosen found next =>
    rw [closure, found]
    intro edge member source
    by_cases same : edge = chosen
    · subst edge
      apply closure_retains
      exact (exposed_extend paths chosen chosen.2).mpr (.inl rfl)
    · have remaining := (List.mem_erase_of_ne same).mpr member
      exact next edge remaining source

theorem closure_prepends (paths : Trails) (edges : List Edge) :
    ∃ added, closure paths edges = added ++ paths ∧ (added.map Trail.node).Nodup ∧
      ∀ trail ∈ added, exposed paths trail.node ≠ true := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    refine ⟨[], rfl, List.nodup_nil, ?_⟩
    intro trail member
    cases member
  | case2 paths edges edge found next =>
    have unfolded : closure paths edges = closure (extend paths edge) (edges.erase edge) := by
      rw [closure, found]
    obtain ⟨added, grown, distinct, fresh⟩ := next
    have active := List.find?_some found
    obtain ⟨source, _, _, extended⟩ := extend_source active
    let new : Trail := ⟨edge.2, source.reversedNodes⟩
    have arrived : exposed (extend paths edge) new.node = true :=
      (exposed_extend paths edge edge.2).mpr (.inl rfl)
    refine ⟨added ++ [new], ?_, ?_, ?_⟩
    · rw [unfolded, grown, extended, List.append_assoc]
      rfl
    · rw [List.map_append, List.nodup_append]
      refine ⟨distinct, List.nodup_cons.mpr ⟨List.not_mem_nil, List.nodup_nil⟩, ?_⟩
      intro earlier member later last same
      obtain ⟨trail, present, origin⟩ := List.mem_map.mp member
      rw [List.map_singleton, List.mem_singleton] at last
      have known : exposed (extend paths edge) trail.node = true := by
        rw [origin, same, last]
        exact arrived
      exact fresh trail present known
    · intro trail member
      rcases List.mem_append.mp member with earlier | last
      · intro known
        exact fresh trail earlier ((exposed_extend paths edge trail.node).mpr (.inr known))
      · rw [List.mem_singleton.mp last]
        exact enabled_target active

theorem closure_idle {paths : Trails} {edges : List Edge}
    (idle : ∀ edge ∈ edges, ¬ enabled paths edge = true) : closure paths edges = paths := by
  rw [closure, List.find?_eq_none.mpr idle]

theorem closed_idle {paths : Trails} {edges : List Edge}
    (closed : ClosedUnder edges (fun node ↦ exposed paths node = true)) :
    ∀ edge ∈ edges, ¬ enabled paths edge = true := by
  intro edge member active
  exact enabled_target active (closed edge member (enabled_source active))

end Piecemeal
