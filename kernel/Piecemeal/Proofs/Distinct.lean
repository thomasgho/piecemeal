import Piecemeal.Proofs.Fast

namespace Piecemeal

theorem nodup_eraseDups : ∀ edges : List Edge, edges.eraseDups.Nodup
  | [] => List.nodup_nil
  | edge :: rest => by
    rw [List.eraseDups_cons]
    refine List.nodup_cons.mpr ⟨?_, nodup_eraseDups _⟩
    intro member
    have kept := (List.mem_filter.mp (List.mem_eraseDups.mp member)).2
    rw [beq_self_eq_true] at kept
    exact Bool.false_ne_true kept
termination_by edges => edges.length
decreasing_by exact Nat.lt_succ_of_le (List.length_filter_le _ rest)

theorem candidateEdges_nodup (fleet : Fleet) (change : Change) (distinct : fleet.edges.Nodup) :
    (candidateEdges fleet change).Nodup := by
  cases change with
  | add edges =>
    unfold candidateEdges freshEdges
    rw [List.nodup_append]
    refine ⟨nodup_eraseDups _, distinct, ?_⟩
    intro new added old granted same
    have fresh := (List.mem_filter.mp (List.mem_eraseDups.mp added)).2
    rw [not_contains] at fresh
    rw [← same] at granted
    exact fresh granted
  | remove edges => exact List.Pairwise.filter _ distinct

theorem closure_nodup (paths : Trails) (edges : List Edge)
    (distinct : (paths.map Trail.node).Nodup) :
    ((closure paths edges).map Trail.node).Nodup := by
  obtain ⟨added, grown, fresh, unseen⟩ := closure_prepends paths edges
  rw [grown, List.map_append, List.nodup_append]
  refine ⟨fresh, distinct, ?_⟩
  intro new recent old present same
  obtain ⟨trail, member, origin⟩ := List.mem_map.mp recent
  obtain ⟨earlier, inside, name⟩ := List.mem_map.mp present
  apply unseen trail member
  apply List.any_eq_true.mpr
  refine ⟨earlier, inside, ?_⟩
  rw [name, origin, same]
  exact beq_self_eq_true _

theorem changes_edges_nodup (sinks : List Node) (changes : List Change) (history : History)
    (distinct : history.1.edges.Nodup) :
    (changes.foldl (advance sinks) history).1.edges.Nodup := by
  induction changes generalizing history with
  | nil => exact distinct
  | cons change rest next =>
    apply next (advance sinks history change)
    change (step history.1 sinks change).1.edges.Nodup
    cases hit : findSink (closure history.1.paths (candidateEdges history.1 change)) sinks with
    | some path =>
      rw [step_rejects history.1 sinks change path hit]
      exact distinct
    | none =>
      rw [step_approves history.1 sinks change hit]
      exact candidateEdges_nodup history.1 change distinct

theorem changes_nodes_nodup (sinks : List Node) (changes : List Change) (history : History)
    (distinct : (history.1.paths.map Trail.node).Nodup) :
    ((changes.foldl (advance sinks) history).1.paths.map Trail.node).Nodup := by
  induction changes generalizing history with
  | nil => exact distinct
  | cons change rest next =>
    apply next (advance sinks history change)
    change ((step history.1 sinks change).1.paths.map Trail.node).Nodup
    cases hit : findSink (closure history.1.paths (candidateEdges history.1 change)) sinks with
    | some path =>
      rw [step_rejects history.1 sinks change path hit]
      exact distinct
    | none =>
      rw [step_approves history.1 sinks change hit]
      exact closure_nodup _ _ distinct

theorem insertMany_full (known : Std.HashSet Node) (nodes : List Node)
    (full : (known.insertMany nodes).size = known.size + nodes.length) :
    nodes.Nodup ∧ ∀ node ∈ nodes, node ∉ known := by
  induction nodes generalizing known with
  | nil =>
    refine ⟨List.nodup_nil, ?_⟩
    intro node member
    cases member
  | cons node rest next =>
    rw [Std.HashSet.insertMany_cons, List.length_cons] at full
    have bound := Std.HashSet.size_insertMany_list_le (m := known.insert node) (l := rest)
    have grown := Std.HashSet.size_insert (m := known) (k := node)
    have fresh : node ∉ known := by
      intro member
      rw [ite_eq_left member] at grown
      omega
    rw [ite_eq_right fresh] at grown
    obtain ⟨distinct, apart⟩ := next (known.insert node) (by omega)
    refine ⟨List.nodup_cons.mpr ⟨?_, distinct⟩, ?_⟩
    · intro inside
      exact apart node inside (Std.HashSet.mem_insert.mpr (.inl (beq_self_eq_true node)))
    · intro other member
      rcases List.mem_cons.mp member with same | later
      · rw [same]
        exact fresh
      · intro held
        exact apart other later (Std.HashSet.mem_insert.mpr (.inr held))

theorem distinct_nodup {nodes : List Node} (unique : distinct nodes = true) : nodes.Nodup := by
  have counted : (Std.HashSet.ofList nodes).size = nodes.length := Nat.eq_of_beq_eq_true unique
  have same : Std.HashSet.ofList nodes = (∅ : Std.HashSet Node).insertMany nodes := by
    cases nodes with
    | nil => rw [Std.HashSet.ofList_nil, Std.HashSet.insertMany_nil]
    | cons node rest => rw [Std.HashSet.ofList_cons, Std.HashSet.insertMany_cons]
  rw [same] at counted
  have full : ((∅ : Std.HashSet Node).insertMany nodes).size =
      (∅ : Std.HashSet Node).size + nodes.length := by
    rw [counted, Std.HashSet.size_empty, Nat.zero_add]
  exact (insertMany_full ∅ nodes full).1

theorem Plan.after_distinct (plan : Plan) :
    let fleet := ((Indexed.start plan.sources).after plan.sinks plan.changes).fleet
    fleet.edges.Nodup ∧
      (distinct plan.sources = true →
        (fleet.paths.reverse.map Trail.node).Nodup) := by
  rw [plan.after_eq]
  constructor
  · exact changes_edges_nodup plan.sinks plan.changes (initialFleet plan.sources, [])
      List.nodup_nil
  · intro unique
    have start : ((initialFleet plan.sources).paths.map Trail.node).Nodup := by
      have same : (initialFleet plan.sources).paths.map Trail.node = plan.sources := by
        unfold initialFleet
        rw [List.map_map]
        exact List.map_id _
      rw [same]
      exact distinct_nodup unique
    rw [List.map_reverse]
    exact (List.reverse_perm _).symm.nodup
      (changes_nodes_nodup plan.sinks plan.changes (initialFleet plan.sources, []) start)

end Piecemeal
