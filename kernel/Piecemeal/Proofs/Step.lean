import Piecemeal.Step
import Piecemeal.Proofs.Closure

namespace Piecemeal

def Safe (fleet : Fleet) (sinks : List Node) : Prop :=
  ∀ node ∈ sinks, exposed fleet.paths node ≠ true

theorem exposed_initial (sources : List Node) (node : Node) :
    exposed (initialFleet sources).paths node = true ↔ node ∈ sources := by
  constructor
  · intro known
    obtain ⟨path, member, same⟩ := List.any_eq_true.mp known
    obtain ⟨source, isSource, origin⟩ := List.mem_map.mp member
    subst path
    have equal : source = node := eq_of_beq same
    rw [← equal]
    exact isSource
  · intro isSource
    have member : (⟨node, []⟩ : Trail) ∈ (initialFleet sources).paths :=
      List.mem_map.mpr ⟨node, isSource, rfl⟩
    exact List.any_eq_true.mpr ⟨⟨node, []⟩, member, beq_self_eq_true _⟩

theorem initial_safe (sources sinks : List Node)
    (separate : ∀ node ∈ sinks, node ∉ sources) :
    Safe (initialFleet sources) sinks := by
  intro node sink known
  exact separate node sink ((exposed_initial sources node).mp known)

theorem not_contains (edges : List Edge) (edge : Edge) :
    (!edges.contains edge) = true ↔ edge ∉ edges := by
  rw [Bool.not_eq_true', ← Bool.not_eq_true, List.contains_iff_mem]

theorem mem_candidateEdges (fleet : Fleet) (change : Change) (edge : Edge) :
    edge ∈ candidateEdges fleet change ↔
      change.apply (fun granted ↦ granted ∈ fleet.edges) edge := by
  cases change with
  | add edges =>
    unfold candidateEdges freshEdges
    rw [List.mem_append, List.mem_eraseDups, List.mem_filter, not_contains]
    constructor
    · rintro (granted | ⟨added, _⟩)
      · exact .inl granted
      · exact .inr added
    · rintro (granted | added)
      · exact .inl granted
      · by_cases granted : edge ∈ fleet.edges
        · exact .inl granted
        · exact .inr ⟨added, granted⟩
  | remove edges =>
    unfold candidateEdges
    rw [List.mem_filter, not_contains]
    rfl

theorem step_rejects (fleet : Fleet) (sinks : List Node) (change : Change) (path : Trail)
    (hit : findSink (closure fleet.paths (candidateEdges fleet change)) sinks = some path) :
    step fleet sinks change = (fleet, .reject path.reversedNodes.reverse) := by
  unfold step
  simp only [hit]

theorem step_approves (fleet : Fleet) (sinks : List Node) (change : Change)
    (clear : findSink (closure fleet.paths (candidateEdges fleet change)) sinks = none) :
    step fleet sinks change =
      (⟨closure fleet.paths (candidateEdges fleet change), candidateEdges fleet change⟩,
        .approve
          (newlyExposed fleet.paths (closure fleet.paths (candidateEdges fleet change)))) := by
  unfold step
  simp only [clear]

theorem foldl_oldest (sinks : List Node) (paths : Trails) (oldest : Option Trail) :
    paths.foldl (fun oldest path ↦ if sinks.contains path.node then some path else oldest)
        oldest =
      (paths.reverse.find? (fun path ↦ sinks.contains path.node)).or oldest := by
  induction paths generalizing oldest with
  | nil => rfl
  | cons path rest next =>
    rw [List.foldl_cons, next, List.reverse_cons, List.find?_append]
    cases rest.reverse.find? (fun path ↦ sinks.contains path.node) with
    | some found => rfl
    | none =>
      rw [List.find?_cons, List.find?_nil]
      cases sinks.contains path.node with
      | true => rfl
      | false => rfl

theorem findSink_reverse (paths : Trails) (sinks : List Node) :
    findSink paths sinks = paths.reverse.find? (fun path ↦ sinks.contains path.node) := by
  unfold findSink
  rw [foldl_oldest, Option.or_none]

theorem findSink_some {paths : Trails} {sinks : List Node} {path : Trail}
    (hit : findSink paths sinks = some path) : path ∈ paths ∧ path.node ∈ sinks := by
  rw [findSink_reverse] at hit
  have isSink : sinks.contains path.node = true :=
    List.find?_some (p := fun (path : Trail) ↦ sinks.contains path.node) hit
  exact ⟨List.mem_reverse.mp (List.mem_of_find?_eq_some hit), List.contains_iff_mem.mp isSink⟩

theorem findSink_oldest {paths : Trails} {sinks : List Node} {path : Trail}
    (hit : findSink paths sinks = some path) :
    ∃ newer older, paths = newer ++ path :: older ∧ ∀ trail ∈ older, trail.node ∉ sinks := by
  rw [findSink_reverse] at hit
  obtain ⟨_, later, earlier, split, clear⟩ := List.find?_eq_some_iff_append.mp hit
  refine ⟨earlier.reverse, later.reverse, ?_, ?_⟩
  · have turned := congrArg List.reverse split
    rw [List.reverse_reverse, List.reverse_append, List.reverse_cons, List.append_assoc,
      List.singleton_append] at turned
    exact turned
  · intro trail member isSink
    have unmatched := clear trail (List.mem_reverse.mp member)
    rw [List.contains_iff_mem.mpr isSink] at unmatched
    exact Bool.false_ne_true unmatched

theorem newlyExposed_exact (paths : Trails) (edges : List Edge) :
    (newlyExposed paths (closure paths edges)).Nodup ∧
      ∀ node, node ∈ newlyExposed paths (closure paths edges) ↔
        exposed (closure paths edges) node = true ∧ exposed paths node ≠ true := by
  obtain ⟨added, grown, distinct, fresh⟩ := closure_prepends paths edges
  have listed : newlyExposed paths (closure paths edges) = (added.map Trail.node).reverse := by
    rw [grown, newlyExposed, List.length_append, Nat.add_sub_cancel, List.take_left,
      List.map_reverse]
  rw [listed, grown]
  refine ⟨(List.reverse_perm _).symm.nodup distinct, ?_⟩
  intro node
  rw [List.mem_reverse]
  constructor
  · intro member
    obtain ⟨trail, recent, origin⟩ := List.mem_map.mp member
    rw [← origin]
    refine ⟨?_, fresh trail recent⟩
    exact List.any_eq_true.mpr ⟨trail, List.mem_append_left _ recent, beq_self_eq_true _⟩
  · rintro ⟨known, unknown⟩
    obtain ⟨trail, member, same⟩ := List.any_eq_true.mp known
    rcases List.mem_append.mp member with recent | old
    · exact List.mem_map.mpr ⟨trail, recent, eq_of_beq same⟩
    · exact absurd (List.any_eq_true.mpr ⟨trail, old, same⟩) unknown

theorem findSink_iff_exposed (paths : Trails) (sinks : List Node) :
    (findSink paths sinks).isSome = true ↔
      ∃ node ∈ sinks, exposed paths node = true := by
  rw [findSink_reverse, List.find?_isSome]
  constructor
  · rintro ⟨path, member, sink⟩
    refine ⟨path.node, List.contains_iff_mem.mp sink, ?_⟩
    exact List.any_eq_true.mpr ⟨path, List.mem_reverse.mp member, beq_self_eq_true _⟩
  · rintro ⟨node, sink, known⟩
    obtain ⟨path, member, same⟩ := List.any_eq_true.mp known
    have equal : path.node = node := eq_of_beq same
    rw [← equal] at sink
    exact ⟨path, List.mem_reverse.mpr member, List.contains_iff_mem.mpr sink⟩

theorem step_preserves_safety (fleet : Fleet) (sinks : List Node) (change : Change)
    (safe : Safe fleet sinks) : Safe (step fleet sinks change).1 sinks := by
  cases hit : findSink (closure fleet.paths (candidateEdges fleet change)) sinks with
  | some path =>
    rw [step_rejects fleet sinks change path hit]
    exact safe
  | none =>
    rw [step_approves fleet sinks change hit]
    intro node sink known
    have found := (findSink_iff_exposed _ sinks).mpr ⟨node, sink, known⟩
    rw [hit] at found
    contradiction

def Closed (fleet : Fleet) : Prop :=
  ClosedUnder fleet.edges (fun node ↦ exposed fleet.paths node = true)

theorem step_closed (fleet : Fleet) (sinks : List Node) (change : Change)
    (closed : Closed fleet) : Closed (step fleet sinks change).1 := by
  cases hit : findSink (closure fleet.paths (candidateEdges fleet change)) sinks with
  | some path =>
    rw [step_rejects fleet sinks change path hit]
    exact closed
  | none =>
    rw [step_approves fleet sinks change hit]
    exact closure_is_closed _ _

theorem findSink_safe {fleet : Fleet} {sinks : List Node} (safe : Safe fleet sinks) :
    findSink fleet.paths sinks = none := by
  cases hit : findSink fleet.paths sinks with
  | none => rfl
  | some path =>
    obtain ⟨member, isSink⟩ := findSink_some hit
    have known : exposed fleet.paths path.node = true :=
      List.any_eq_true.mpr ⟨path, member, beq_self_eq_true _⟩
    exact (safe path.node isSink known).elim

theorem newlyExposed_same (paths : Trails) : newlyExposed paths paths = [] := by
  unfold newlyExposed
  rw [Nat.sub_self, List.take_zero]
  rfl

theorem step_idle {fleet : Fleet} {sinks : List Node} {change : Change}
    (safe : Safe fleet sinks)
    (idle : ∀ edge ∈ candidateEdges fleet change, ¬ enabled fleet.paths edge = true) :
    step fleet sinks change = (⟨fleet.paths, candidateEdges fleet change⟩, .approve []) := by
  have clear : findSink (closure fleet.paths (candidateEdges fleet change)) sinks = none := by
    rw [closure_idle idle]
    exact findSink_safe safe
  rw [step_approves fleet sinks change clear, closure_idle idle, newlyExposed_same]

end Piecemeal
