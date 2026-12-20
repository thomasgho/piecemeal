import Piecemeal.Fast
import Piecemeal.Proofs.History

namespace Piecemeal

def Mirrors (known : Std.HashSet Node) (paths : Trails) : Prop :=
  ∀ node, known.contains node = exposed paths node

theorem enabledFast_eq {known : Std.HashSet Node} {paths : Trails}
    (mirror : Mirrors known paths) : enabledFast known = enabled paths := by
  funext edge
  unfold enabledFast enabled
  rw [mirror, mirror]

theorem mirrors_extend {known : Std.HashSet Node} {paths : Trails}
    (mirror : Mirrors known paths) (edge : Edge) :
    Mirrors (known.insert edge.2) (extend paths edge) := by
  intro node
  rw [Std.HashSet.contains_insert, mirror]
  rfl

theorem closureFast_eq (known : Std.HashSet Node) (paths : Trails) (edges : List Edge)
    (mirror : Mirrors known paths) :
    (closureFast known paths edges).1 = closure paths edges ∧
      Mirrors (closureFast known paths edges).2 (closure paths edges) := by
  induction paths, edges using closure.induct generalizing known with
  | case1 paths edges done =>
    rw [closureFast, enabledFast_eq mirror, closure, done]
    exact ⟨rfl, mirror⟩
  | case2 paths edges edge found next =>
    rw [closureFast, enabledFast_eq mirror, closure, found]
    exact next (known.insert edge.2) (mirrors_extend mirror edge)

def Held (granted : Std.HashSet Edge) (edges : List Edge) : Prop :=
  ∀ edge, granted.contains edge = edges.contains edge

theorem freshFast_eq {granted : Std.HashSet Edge} {fleet : Fleet}
    (held : Held granted fleet.edges) (added : List Edge) :
    freshFast granted added = freshEdges fleet added := by
  unfold freshFast freshEdges
  congr 1
  apply List.filter_congr
  intro edge _
  rw [held edge]

theorem contains_insertFast (granted : Std.HashSet Edge) (edges : List Edge) (edge : Edge) :
    (insertFast granted edges).contains edge = (edges.contains edge || granted.contains edge) := by
  induction edges generalizing granted with
  | nil => simp [insertFast]
  | cons first rest next =>
    have step : insertFast granted (first :: rest) = insertFast (granted.insert first) rest := rfl
    rw [step, next, Std.HashSet.contains_insert, List.contains_cons]
    by_cases same : first = edge
    · simp [same]
    · have differs : (first == edge) = false := beq_eq_false_iff_ne.mpr same
      have differs' : (edge == first) = false :=
        beq_eq_false_iff_ne.mpr fun equal ↦ same equal.symm
      simp [differs, differs']

theorem contains_eraseFast (granted : Std.HashSet Edge) (edges : List Edge) (edge : Edge) :
    (eraseFast granted edges).contains edge = (granted.contains edge && !edges.contains edge) := by
  induction edges generalizing granted with
  | nil => simp [eraseFast]
  | cons first rest next =>
    have step : eraseFast granted (first :: rest) = eraseFast (granted.erase first) rest := rfl
    rw [step, next, Std.HashSet.contains_erase, List.contains_cons]
    by_cases same : first = edge
    · simp [same]
    · have differs : (first == edge) = false := beq_eq_false_iff_ne.mpr same
      have differs' : (edge == first) = false :=
        beq_eq_false_iff_ne.mpr fun equal ↦ same equal.symm
      simp [differs, differs']

theorem held_add {granted : Std.HashSet Edge} {edges : List Edge} (held : Held granted edges)
    (fresh : List Edge) : Held (insertFast granted fresh) (fresh ++ edges) := by
  intro edge
  rw [contains_insertFast, held edge]
  apply Bool.eq_iff_iff.mpr
  simp

theorem held_remove {granted : Std.HashSet Edge} {edges : List Edge} (held : Held granted edges)
    (removed : List Edge) :
    Held (eraseFast granted removed) (edges.filter (fun edge ↦ !removed.contains edge)) := by
  intro edge
  rw [contains_eraseFast, held edge]
  apply Bool.eq_iff_iff.mpr
  simp [List.mem_filter]

theorem closeFast_eq (indexed : Indexed) (sinks : List Node) (change : Change)
    (fresh : List Edge) (mirror : Mirrors indexed.known indexed.fleet.paths)
    (held : Held indexed.granted indexed.fleet.edges)
    (next : Held (insertFast indexed.granted fresh) (candidateEdges indexed.fleet change)) :
    ((closeFast indexed sinks (candidateEdges indexed.fleet change) fresh).1.fleet,
        (closeFast indexed sinks (candidateEdges indexed.fleet change) fresh).2) =
        step indexed.fleet sinks change ∧
      Mirrors (closeFast indexed sinks (candidateEdges indexed.fleet change) fresh).1.known
        (closeFast indexed sinks (candidateEdges indexed.fleet change) fresh).1.fleet.paths ∧
      Held (closeFast indexed sinks (candidateEdges indexed.fleet change) fresh).1.granted
        (closeFast indexed sinks (candidateEdges indexed.fleet change) fresh).1.fleet.edges := by
  obtain ⟨same, mirrored⟩ := closureFast_eq indexed.known indexed.fleet.paths
    (candidateEdges indexed.fleet change) mirror
  unfold closeFast
  dsimp only
  rw [same]
  cases hit : findSink (closure indexed.fleet.paths (candidateEdges indexed.fleet change))
      sinks with
  | some path =>
    rw [step_rejects indexed.fleet sinks change path hit]
    exact ⟨rfl, mirror, held⟩
  | none =>
    rw [step_approves indexed.fleet sinks change hit]
    exact ⟨rfl, mirrored, next⟩

theorem stepFast_eq (indexed : Indexed) (sinks : List Node) (change : Change)
    (mirror : Mirrors indexed.known indexed.fleet.paths)
    (held : Held indexed.granted indexed.fleet.edges) (closed : Closed indexed.fleet)
    (safe : Safe indexed.fleet sinks) :
    ((stepFast indexed sinks change).1.fleet, (stepFast indexed sinks change).2) =
        step indexed.fleet sinks change ∧
      Mirrors (stepFast indexed sinks change).1.known
        (stepFast indexed sinks change).1.fleet.paths ∧
      Held (stepFast indexed sinks change).1.granted
        (stepFast indexed sinks change).1.fleet.edges := by
  cases change with
  | remove removed =>
    have idle : ∀ edge ∈ candidateEdges indexed.fleet (.remove removed),
        ¬ enabled indexed.fleet.paths edge = true := by
      intro edge member
      exact closed_idle closed edge (List.mem_filter.mp member).1
    rw [step_idle safe idle]
    exact ⟨rfl, mirror, held_remove held removed⟩
  | add added =>
    have grown : Held (insertFast indexed.granted (freshEdges indexed.fleet added))
        (candidateEdges indexed.fleet (.add added)) :=
      held_add held (freshEdges indexed.fleet added)
    cases busy : (freshEdges indexed.fleet added).any (enabledFast indexed.known) with
    | false =>
      have idle : ∀ edge ∈ candidateEdges indexed.fleet (.add added),
          ¬ enabled indexed.fleet.paths edge = true := by
        intro edge member
        rcases List.mem_append.mp member with new | old
        · rw [← enabledFast_eq mirror]
          exact List.any_eq_false.mp busy edge new
        · exact closed_idle closed edge old
      have quiet : stepFast indexed sinks (.add added) =
          (⟨⟨indexed.fleet.paths, candidateEdges indexed.fleet (.add added)⟩, indexed.known,
              insertFast indexed.granted (freshEdges indexed.fleet added)⟩,
            .approve []) := by
        unfold stepFast
        simp only [freshFast_eq held, busy, Bool.false_eq_true, ite_false]
        rfl
      rw [step_idle safe idle, quiet]
      exact ⟨rfl, mirror, grown⟩
    | true =>
      have active : stepFast indexed sinks (.add added) =
          closeFast indexed sinks (candidateEdges indexed.fleet (.add added))
            (freshEdges indexed.fleet added) := by
        unfold stepFast
        simp only [freshFast_eq held, busy, ite_true]
        rfl
      rw [active]
      exact closeFast_eq indexed sinks (.add added) _ mirror held grown

theorem foldFast_eq (sinks : List Node) (changes : List Change) (indexed : Indexed)
    (decisions : List Decision) (mirror : Mirrors indexed.known indexed.fleet.paths)
    (held : Held indexed.granted indexed.fleet.edges)
    (closed : Closed indexed.fleet) (safe : Safe indexed.fleet sinks) :
    ((changes.foldl (advanceFast sinks) (indexed, decisions)).1.fleet,
        (changes.foldl (advanceFast sinks) (indexed, decisions)).2) =
      changes.foldl (advance sinks) (indexed.fleet, decisions) := by
  induction changes generalizing indexed decisions with
  | nil => rfl
  | cons change rest next =>
    obtain ⟨same, mirrored, kept⟩ := stepFast_eq indexed sinks change mirror held closed safe
    have state : (stepFast indexed sinks change).1.fleet = (step indexed.fleet sinks change).1 :=
      congrArg Prod.fst same
    have decision : (stepFast indexed sinks change).2 = (step indexed.fleet sinks change).2 :=
      congrArg Prod.snd same
    have fastStep : advanceFast sinks (indexed, decisions) change =
        ((stepFast indexed sinks change).1, (stepFast indexed sinks change).2 :: decisions) :=
      rfl
    have slowStep : advance sinks (indexed.fleet, decisions) change =
        ((stepFast indexed sinks change).1.fleet,
          (stepFast indexed sinks change).2 :: decisions) := by
      rw [state, decision]
      rfl
    rw [List.foldl_cons, List.foldl_cons, fastStep, slowStep]
    apply next
    · exact mirrored
    · exact kept
    · rw [state]
      exact step_closed indexed.fleet sinks change closed
    · rw [state]
      exact step_preserves_safety indexed.fleet sinks change safe

theorem runHistoryFast_eq (sources sinks : List Node) (changes : List Change)
    (separate : ∀ node ∈ sinks, node ∉ sources) :
    runHistoryFast sources sinks changes = runHistory sources sinks changes := by
  have mirror : Mirrors (Std.HashSet.ofList sources) (initialFleet sources).paths := by
    intro node
    rw [Std.HashSet.contains_ofList]
    apply Bool.eq_iff_iff.mpr
    rw [List.contains_iff_mem]
    exact (exposed_initial sources node).symm
  have held : Held (∅ : Std.HashSet Edge) (initialFleet sources).edges := by
    intro edge
    simp [initialFleet]
  have closed : Closed (initialFleet sources) := (initial_tracks (sinks := sinks) separate).closed
  have same := foldFast_eq sinks changes ⟨initialFleet sources, Std.HashSet.ofList sources, ∅⟩ []
    mirror held closed (initial_safe sources sinks separate)
  have fleet := congrArg Prod.fst same
  have decisions := congrArg Prod.snd same
  unfold runHistoryFast runHistory
  exact Prod.ext fleet (congrArg List.reverse decisions)

theorem Plan.runFast_eq (plan : Plan) : plan.runFast = plan.run :=
  runHistoryFast_eq plan.sources plan.sinks plan.changes plan.separate

theorem foldFast_follow (sinks : List Node) (changes : List Change) (indexed : Indexed)
    (decisions : List Decision) :
    (changes.foldl (advanceFast sinks) (indexed, decisions)).2.reverse =
      decisions.reverse ++ followFast sinks indexed changes := by
  induction changes generalizing indexed decisions with
  | nil => simp [followFast]
  | cons change rest next =>
    have step : advanceFast sinks (indexed, decisions) change =
        ((stepFast indexed sinks change).1, (stepFast indexed sinks change).2 :: decisions) :=
      rfl
    rw [List.foldl_cons, step, next]
    simp [followFast]

/-- A worker that answers each change as it arrives decides as the plan run in one go. -/
theorem Plan.followFast_eq (plan : Plan) :
    followFast plan.sinks (Indexed.start plan.sources) plan.changes = plan.run.2 := by
  have folded := foldFast_follow plan.sinks plan.changes (Indexed.start plan.sources) []
  rw [← Plan.runFast_eq]
  simpa [Plan.runFast, runHistoryFast, Indexed.start] using folded.symm

/-- Edges that are all in force need no decision. Deciding them would approve, expose
nothing and leave the kernel as it is. -/
theorem stepFast_holds (indexed : Indexed) (sinks : List Node) (edges : List Edge)
    (holds : indexed.holds edges = true) :
    stepFast indexed sinks (.add edges) = (indexed, .approve []) := by
  have fresh : freshFast indexed.granted edges = [] := by
    have none : edges.filter (fun edge ↦ !indexed.granted.contains edge) = [] := by
      apply List.filter_eq_nil_iff.mpr
      intro edge member
      simp [List.all_eq_true.mp holds edge member]
    simp [freshFast, none]
  simp [stepFast, fresh, insertFast]

/-- A change that is rejected leaves the kernel as it was, so the rejection stands until
a change is approved. -/
theorem stepFast_reject (indexed : Indexed) (sinks : List Node) (change : Change)
    (route : List Node) (rejected : (stepFast indexed sinks change).2 = .reject route) :
    (stepFast indexed sinks change).1 = indexed := by
  cases change with
  | remove removed => simp [stepFast] at rejected
  | add added =>
    simp only [stepFast] at rejected ⊢
    by_cases enabled : (freshFast indexed.granted added).any (enabledFast indexed.known) = true
    · simp only [enabled, ↓reduceIte] at rejected ⊢
      cases found : findSink (closureFast indexed.known indexed.fleet.paths
          (freshFast indexed.granted added ++ indexed.fleet.edges)).1 sinks with
      | none => simp [closeFast, found] at rejected
      | some path => simp [closeFast, found]
    · simp [enabled] at rejected

end Piecemeal
