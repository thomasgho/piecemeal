import Piecemeal.Closure
import Piecemeal.Proofs.Exposure

namespace Piecemeal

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

theorem extend_prepends (paths : Trails) (edge : Edge) :
    ∃ trail, extend paths edge = trail :: paths ∧ trail.node = edge.2 :=
  ⟨_, rfl, rfl⟩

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
        simp [enabled, source, known]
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

theorem closure_preserves (paths : Trails) (edges : List Edge) (property : Node → Prop)
    (initial : ∀ node, exposed paths node = true → property node)
    (closed : ClosedUnder edges property) :
    ∀ node, exposed (closure paths edges) node = true → property node := by
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, done]
    exact initial
  | case2 paths edges edge found next =>
    have member := List.mem_of_find?_eq_some found
    have source := enabled_source (List.find?_some found)
    rw [closure, found]
    apply next
    · intro node known
      rcases (exposed_extend paths edge node).mp known with added | old
      · rw [added]
        exact closed edge member (initial edge.1 source)
      · exact initial node old
    · intro remaining present
      exact closed remaining (List.mem_of_mem_erase present)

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
    obtain ⟨new, extended, target⟩ := extend_prepends paths edge
    have arrived : exposed (extend paths edge) new.node = true := by
      rw [target]
      exact (exposed_extend paths edge edge.2).mpr (.inl rfl)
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
      · rw [List.mem_singleton.mp last, target]
        exact enabled_target (List.find?_some found)

theorem closure_exact (paths : Trails) (edges : List Edge) (node : Node) :
    exposed (closure paths edges) node = true ↔ Reachable (exposed paths) edges node := by
  constructor
  · apply closure_preserves paths edges (Reachable (exposed paths) edges)
    · intro seed known
      exact .seed known
    · intro edge member reachable
      exact .follow member reachable
  · intro reachable
    induction reachable with
    | seed known => exact closure_retains paths edges _ known
    | follow member _ source => exact closure_is_closed paths edges _ member source

theorem closure_idle {paths : Trails} {edges : List Edge}
    (idle : ∀ edge ∈ edges, ¬ enabled paths edge = true) : closure paths edges = paths := by
  rw [closure, List.find?_eq_none.mpr idle]

theorem closed_idle {paths : Trails} {edges : List Edge}
    (closed : ClosedUnder edges (fun node ↦ exposed paths node = true)) :
    ∀ edge ∈ edges, ¬ enabled paths edge = true := by
  intro edge member active
  exact enabled_target active (closed edge member (enabled_source active))

end Piecemeal
