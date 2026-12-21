import Piecemeal.Fast
import Piecemeal.Proofs.History
import Piecemeal.Proofs.Grow

namespace Piecemeal

def Held (granted : Std.HashSet Edge) (edges : List Edge) : Prop :=
  ∀ edge, granted.contains edge = edges.contains edge

theorem freshFast_eq (granted seen : Std.HashSet Edge) (added : List Edge) :
    freshFast granted seen added =
      (added.filter (fun edge ↦ !granted.contains edge && !seen.contains edge)).eraseDups := by
  induction added generalizing seen with
  | nil => rfl
  | cons first rest next =>
    unfold freshFast
    rw [List.filter_cons]
    by_cases known : (granted.contains first || seen.contains first) = true
    · have dropped : (!granted.contains first && !seen.contains first) = false := by
        rw [← Bool.not_or, known]
        rfl
      simp only [known, dropped, ↓reduceIte, Bool.false_eq_true]
      exact next seen
    · have kept : (!granted.contains first && !seen.contains first) = true := by
        rw [← Bool.not_or]
        simpa using known
      simp only [known, kept, ↓reduceIte, Bool.false_eq_true]
      rw [next, List.eraseDups_cons, List.filter_filter]
      congr 2
      apply List.filter_congr
      intro edge _
      rw [Std.HashSet.contains_insert]
      apply Bool.eq_iff_iff.mpr
      by_cases same : first = edge
      · simp [same]
      · simp [same, Ne.symm same]

theorem freshFast_fresh {granted : Std.HashSet Edge} {fleet : Fleet}
    (held : Held granted fleet.edges) (added : List Edge) :
    freshFast granted ∅ added = freshEdges fleet added := by
  rw [freshFast_eq]
  unfold freshEdges
  congr 1
  apply List.filter_congr
  intro edge _
  rw [held edge]
  simp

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

theorem getElem?_insertTrails (trails : Std.HashMap Node Trail) (new : Trails) (node : Node) :
    (insertTrails trails new)[node]? =
      (new.find? (fun path ↦ path.node == node)).or trails[node]? := by
  induction new with
  | nil => rfl
  | cons first rest next =>
    have step : insertTrails trails (first :: rest) =
        (insertTrails trails rest).insert first.node first := rfl
    rw [step, Std.HashMap.getElem?_insert, List.find?_cons, next]
    cases first.node == node <;> rfl

theorem number_eq (next : Nat) (edges : List Edge) :
    (number next edges).1.map Prod.snd = edges ∧
      (number next edges).2 = next + edges.length ∧ Falling (number next edges).1 ∧
      ∀ edge ∈ (number next edges).1, next ≤ edge.1 ∧ edge.1 < (number next edges).2 := by
  induction edges with
  | nil => exact ⟨rfl, rfl, List.Pairwise.nil, by intro edge member; cases member⟩
  | cons first rest ih =>
    obtain ⟨same, count, falling, within⟩ := ih
    have step : number next (first :: rest) =
        (((number next rest).2, first) :: (number next rest).1, (number next rest).2 + 1) := rfl
    rw [step]
    refine ⟨?_, ?_, ?_, ?_⟩
    · rw [List.map_cons, same]
    · simp only [List.length_cons]
      omega
    · exact List.pairwise_cons.mpr ⟨fun edge member ↦ (within edge member).2, falling⟩
    · intro edge member
      rcases List.mem_cons.mp member with here | there
      · subst here
        simp only
        omega
      · have := within edge there
        simp only
        omega

theorem falling_length {placed : Placed} (falling : Falling placed) {bound : Nat}
    (below : ∀ edge ∈ placed, edge.1 < bound) : placed.length ≤ bound := by
  induction placed generalizing bound with
  | nil => exact Nat.zero_le _
  | cons first rest next =>
    obtain ⟨above, later⟩ := List.pairwise_cons.mp falling
    have := next later above
    have := below first List.mem_cons_self
    rw [List.length_cons]
    omega

/-- What the kernel keeps beside a fleet says what the fleet says. -/
structure Follows (indexed : Indexed) : Prop where
  trailed : ∀ node, indexed.trails[node]? =
    indexed.fleet.paths.find? (fun path ↦ path.node == node)
  held : Held indexed.granted indexed.fleet.edges
  placed : ∃ placed : Placed, placed.map Prod.snd = indexed.fleet.edges ∧ Falling placed ∧
    (∀ edge ∈ placed, edge.1 < indexed.next) ∧
    ∀ node, indexed.leaving.getD node [] = placed.filter (leaves node)

/-- New edges and those in force, with the places they have. -/
theorem falling_append {fresh placed : Placed} {next : Nat} (new : Falling fresh)
    (old : Falling placed) (after : ∀ edge ∈ fresh, next ≤ edge.1)
    (before : ∀ edge ∈ placed, edge.1 < next) : Falling (fresh ++ placed) := by
  refine List.pairwise_append.mpr ⟨new, old, ?_⟩
  intro one member other present
  have := after one member
  have := before other present
  omega

theorem growFresh_eq {indexed : Indexed} (follows : Follows indexed)
    (closed : Closed indexed.fleet) (edges : List Edge) :
    growFresh indexed (number indexed.next edges).1 (number indexed.next edges).2 ++
        indexed.fleet.paths =
      closure indexed.fleet.paths (edges ++ indexed.fleet.edges) := by
  obtain ⟨placed, same, falling, below, listed⟩ := follows.placed
  obtain ⟨sameNew, _, fallingNew, within⟩ := number_eq indexed.next edges
  generalize number indexed.next edges = numbered at *
  have whole : Falling (numbered.1 ++ placed) :=
    falling_append fallingNew falling (fun edge member ↦ (within edge member).1) below
  have bounded : ∀ edge ∈ numbered.1 ++ placed, edge.1 < numbered.2 := by
    intro edge member
    rcases List.mem_append.mp member with new | old
    · exact (within edge new).2
    · have := below edge old
      cases first : numbered.1 with
      | nil =>
        have count := (number_eq indexed.next edges).2.1
        rename_i counted
        omega
      | cons head rest =>
        have := within head (by rw [first]; exact List.mem_cons_self)
        omega
  have known : ∀ node, indexed.trails.contains node = exposed indexed.fleet.paths node := by
    intro node
    rw [Std.HashMap.contains_eq_isSome_getElem?, follows.trailed, isSome_find?_exposed]
  have grown := grow_eq (numbered.1 ++ placed) whole
    (fun node ↦ (enter ∅ numbered.1).getD node [] ++ indexed.leaving.getD node [])
    (by
      intro node
      rw [getD_enter, listed, List.filter_append]
      simp)
    (fun node ↦ indexed.trails[node]?) indexed.fleet.paths numbered.2 ∅ []
    (queue ∅ (numbered.1.filter (fun edge ↦ indexed.trails.contains edge.2.1)))
    (by
      refine ⟨?_, ?_, ?_, ?_⟩
      · intro node
        simp [follows.trailed]
      · intro edge member active
        rw [List.nil_append] at active
        rcases List.mem_append.mp member with new | old
        · apply getElem?_queue
          · left
            exact List.mem_filter.mpr ⟨new, by rw [known]; exact enabled_source active⟩
          · intro other present
            exact falling_unique fallingNew new (List.mem_filter.mp present).1
        · have inForce : edge.2 ∈ indexed.fleet.edges := by
            rw [← same]
            exact List.mem_map_of_mem old
          exact absurd active (closed_idle closed edge.2 inForce)
      · intro place edge found
        rcases getElem?_queue_of _ _ _ _ found with new | none
        · obtain ⟨member, source⟩ := List.mem_filter.mp new
          rw [known] at source
          exact ⟨List.mem_append_left _ member, source⟩
        · simp at none
      · have queued := size_queue ∅ (numbered.1.filter
          (fun edge ↦ indexed.trails.contains edge.2.1))
        have empty : (∅ : Std.TreeMap Nat Edge).size = 0 := Std.TreeMap.size_emptyc
        have length := falling_length whole bounded
        have split : ∀ items : Placed,
            (items.filter (fun edge ↦ indexed.trails.contains edge.2.1)).length +
              items.countP (fun edge ↦ !exposed indexed.fleet.paths edge.2.1) = items.length := by
          intro items
          rw [← List.countP_eq_length_filter, List.length_eq_countP_add_countP
            (fun edge : Nat × Edge ↦ indexed.trails.contains edge.2.1)]
          congr 1
          apply List.countP_congr
          intro edge _
          rw [known]
          simp
        have parted := split numbered.1
        have rest : placed.countP (fun edge ↦ !exposed indexed.fleet.paths edge.2.1) ≤
            placed.length := List.countP_le_length
        rw [List.nil_append, List.countP_append]
        rw [List.length_append] at length
        omega)
  rw [List.nil_append, List.map_append, sameNew, same] at grown
  exact grown

theorem findSink_append {new old : Trails} {sinks : List Node} (safe : findSink old sinks = none) :
    findSink (new ++ old) sinks = findSink new sinks := by
  rw [findSink_reverse, findSink_reverse, List.reverse_append, List.find?_append,
    ← findSink_reverse, safe, Option.none_or]

theorem newlyExposed_append (new old : Trails) :
    newlyExposed old (new ++ old) = new.reverse.map Trail.node := by
  unfold newlyExposed
  simp

theorem stepFast_eq (indexed : Indexed) (sinks : List Node) (change : Change)
    (follows : Follows indexed) (closed : Closed indexed.fleet) (safe : Safe indexed.fleet sinks) :
    ((stepFast indexed sinks change).1.fleet, (stepFast indexed sinks change).2) =
        step indexed.fleet sinks change ∧ Follows (stepFast indexed sinks change).1 := by
  cases change with
  | remove removed =>
    have idle : ∀ edge ∈ candidateEdges indexed.fleet (.remove removed),
        ¬ enabled indexed.fleet.paths edge = true := by
      intro edge member
      exact closed_idle closed edge (List.mem_filter.mp member).1
    have gone : ∀ edge, (Std.HashSet.ofList removed).contains edge = removed.contains edge :=
      fun edge ↦ Std.HashSet.contains_ofList
    have left : indexed.fleet.edges.filter (!(Std.HashSet.ofList removed).contains ·) =
        candidateEdges indexed.fleet (.remove removed) :=
      List.filter_congr fun edge _ ↦ by rw [gone]
    rw [step_idle safe idle]
    unfold stepFast
    dsimp only
    rw [left]
    refine ⟨rfl, follows.trailed, held_remove follows.held removed, ?_⟩
    obtain ⟨placed, same, falling, below, listed⟩ := follows.placed
    refine ⟨placed.filter (fun edge ↦ !removed.contains edge.2), ?_, ?_, ?_, ?_⟩
    · show _ = indexed.fleet.edges.filter _
      rw [← same, List.filter_map]
      rfl
    · exact List.Pairwise.filter _ falling
    · intro edge member
      exact below edge (List.mem_filter.mp member).1
    · intro node
      show (forget indexed.leaving _ removed).getD node [] = _
      rw [getD_forget, listed]
      simp only [gone]
      split
      · rw [List.filter_filter, List.filter_filter]
        apply List.filter_congr
        intro edge _
        exact Bool.and_comm _ _
      · next none =>
        rw [List.filter_filter]
        apply List.filter_congr
        intro edge _
        cases at_node : leaves node edge with
        | false => rfl
        | true =>
          have kept : removed.contains edge.2 = false := by
            apply Bool.eq_false_iff.mpr
            intro member
            apply none
            exact List.any_eq_true.mpr ⟨edge.2, List.contains_iff_mem.mp member, at_node⟩
          rw [kept]
          rfl
  | add added =>
    have fresh := freshFast_fresh follows.held added
    have grown := growFresh_eq follows closed (freshEdges indexed.fleet added)
    unfold stepFast
    simp only [fresh]
    generalize growFresh indexed (number indexed.next (freshEdges indexed.fleet added)).1
      (number indexed.next (freshEdges indexed.fleet added)).2 = new at grown
    have candidates : candidateEdges indexed.fleet (.add added) =
        freshEdges indexed.fleet added ++ indexed.fleet.edges := rfl
    have sink : findSink (closure indexed.fleet.paths
        (candidateEdges indexed.fleet (.add added))) sinks = findSink new sinks := by
      rw [candidates, ← grown]
      exact findSink_append (findSink_safe safe)
    cases hit : findSink new sinks with
    | some path =>
      rw [step_rejects indexed.fleet sinks (.add added) path (sink.trans hit)]
      exact ⟨rfl, follows⟩
    | none =>
      rw [step_approves indexed.fleet sinks (.add added) (sink.trans hit), candidates, ← grown,
        newlyExposed_append]
      refine ⟨rfl, ?_, held_add follows.held _, ?_⟩
      · intro node
        show (insertTrails indexed.trails new)[node]? = _
        rw [getElem?_insertTrails, follows.trailed, List.find?_append]
      · obtain ⟨placed, same, falling, below, listed⟩ := follows.placed
        obtain ⟨sameNew, count, fallingNew, within⟩ :=
          number_eq indexed.next (freshEdges indexed.fleet added)
        refine ⟨(number indexed.next (freshEdges indexed.fleet added)).1 ++ placed, ?_, ?_, ?_, ?_⟩
        · rw [List.map_append, sameNew, same]
        · exact falling_append fallingNew falling (fun edge member ↦ (within edge member).1) below
        · intro edge member
          rcases List.mem_append.mp member with new | old
          · exact (within edge new).2
          · have := below edge old
            show edge.1 < (number indexed.next (freshEdges indexed.fleet added)).2
            omega
        · intro node
          show (enter indexed.leaving _).getD node [] = _
          rw [getD_enter, listed, List.filter_append]

def advanceFast (sinks : List Node) (history : Indexed × List Decision) (change : Change) :
    Indexed × List Decision :=
  match history with
  | (indexed, decisions) =>
    match stepFast indexed sinks change with
    | (next, decision) => (next, decision :: decisions)

theorem foldFast_eq (sinks : List Node) (changes : List Change) (indexed : Indexed)
    (decisions : List Decision) (follows : Follows indexed)
    (closed : Closed indexed.fleet) (safe : Safe indexed.fleet sinks) :
    ((changes.foldl (advanceFast sinks) (indexed, decisions)).1.fleet,
        (changes.foldl (advanceFast sinks) (indexed, decisions)).2) =
      changes.foldl (advance sinks) (indexed.fleet, decisions) := by
  induction changes generalizing indexed decisions with
  | nil => rfl
  | cons change rest next =>
    obtain ⟨same, kept⟩ := stepFast_eq indexed sinks change follows closed safe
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
    · exact kept
    · rw [state]
      exact step_closed indexed.fleet sinks change closed
    · rw [state]
      exact step_preserves_safety indexed.fleet sinks change safe

theorem start_follows (sources : List Node) : Follows (Indexed.start sources) := by
  refine ⟨?_, ?_, [], rfl, List.Pairwise.nil, ?_, ?_⟩
  · intro node
    show (insertTrails ∅ (initialFleet sources).paths)[node]? = _
    rw [getElem?_insertTrails]
    simp [Indexed.start]
  · intro edge
    simp [Indexed.start, initialFleet]
  · intro edge member
    cases member
  · intro node
    simp [Indexed.start]

theorem foldFast_follow (sinks : List Node) (changes : List Change) (indexed : Indexed)
    (decisions : List Decision) :
    changes.foldl (advanceFast sinks) (indexed, decisions) =
      (indexed.after sinks changes, (followFast sinks indexed changes).reverse ++ decisions) := by
  induction changes generalizing indexed decisions with
  | nil => simp [followFast, Indexed.after]
  | cons change rest next =>
    have step : advanceFast sinks (indexed, decisions) change =
        ((stepFast indexed sinks change).1, (stepFast indexed sinks change).2 :: decisions) :=
      rfl
    rw [List.foldl_cons, step, next]
    simp [followFast, Indexed.after]

/-- A worker that answers each change as it arrives decides as the specification's kernel
does for the whole plan, and then holds the same fleet. -/
theorem Plan.followFast_run (plan : Plan) :
    (((Indexed.start plan.sources).after plan.sinks plan.changes).fleet,
      followFast plan.sinks (Indexed.start plan.sources) plan.changes) = plan.run := by
  have separate := plan.separate
  have closed : Closed (initialFleet plan.sources) :=
    (initial_tracks (sinks := plan.sinks) separate).closed
  have same := foldFast_eq plan.sinks plan.changes (Indexed.start plan.sources) []
    (start_follows plan.sources) closed (initial_safe plan.sources plan.sinks separate)
  rw [foldFast_follow] at same
  have fleet := congrArg Prod.fst same
  have decisions := congrArg (List.reverse ∘ Prod.snd) same
  simp only [Function.comp, List.append_nil, List.reverse_reverse] at decisions
  exact Prod.ext fleet decisions

theorem Plan.after_eq (plan : Plan) :
    ((Indexed.start plan.sources).after plan.sinks plan.changes).fleet = plan.run.1 :=
  congrArg Prod.fst plan.followFast_run

theorem Plan.followFast_eq (plan : Plan) :
    followFast plan.sinks (Indexed.start plan.sources) plan.changes = plan.run.2 :=
  congrArg Prod.snd plan.followFast_run

/-- Edges that are all in force need no decision. Deciding them would approve and expose
nothing, and add nothing to the fleet. -/
theorem stepFast_holds {indexed : Indexed} (follows : Follows indexed) (sinks : List Node)
    (closed : Closed indexed.fleet) (safe : Safe indexed.fleet sinks) (edges : List Edge)
    (holds : indexed.holds edges = true) :
    (stepFast indexed sinks (.add edges)).2 = .approve [] ∧
      (stepFast indexed sinks (.add edges)).1.fleet = indexed.fleet := by
  have fresh : freshEdges indexed.fleet edges = [] := by
    rw [← freshFast_fresh follows.held, freshFast_eq, List.filter_eq_nil_iff.mpr]
    · rfl
    · intro edge member
      simp [List.all_eq_true.mp holds edge member]
  have candidates : candidateEdges indexed.fleet (.add edges) = indexed.fleet.edges := by
    show freshEdges indexed.fleet edges ++ indexed.fleet.edges = _
    rw [fresh, List.nil_append]
  obtain ⟨same, _⟩ := stepFast_eq indexed sinks (.add edges) follows closed safe
  rw [step_idle safe (by rw [candidates]; exact closed_idle closed), candidates] at same
  exact ⟨congrArg Prod.snd same, congrArg Prod.fst same⟩

/-- What a session holds, after any changes, says what its fleet says, and the fleet is
closed and safe. So `stepFast_holds` is true of a session whenever it is asked. -/
theorem after_follows {indexed : Indexed} (follows : Follows indexed) (sinks : List Node)
    (closed : Closed indexed.fleet) (safe : Safe indexed.fleet sinks) (changes : List Change) :
    Follows (indexed.after sinks changes) ∧ Closed (indexed.after sinks changes).fleet ∧
      Safe (indexed.after sinks changes).fleet sinks := by
  induction changes generalizing indexed with
  | nil => exact ⟨follows, closed, safe⟩
  | cons change rest next =>
    obtain ⟨same, kept⟩ := stepFast_eq indexed sinks change follows closed safe
    have state : (stepFast indexed sinks change).1.fleet = (step indexed.fleet sinks change).1 :=
      congrArg Prod.fst same
    exact next kept (by rw [state]; exact step_closed indexed.fleet sinks change closed)
      (by rw [state]; exact step_preserves_safety indexed.fleet sinks change safe)

/-- At any point of a session, edges that are all in force need no decision. -/
theorem Plan.holds_after (plan : Plan) (changes : List Change) (edges : List Edge)
    (holds : ((Indexed.start plan.sources).after plan.sinks changes).holds edges = true) :
    let session := (Indexed.start plan.sources).after plan.sinks changes
    (stepFast session plan.sinks (.add edges)).2 = .approve [] ∧
      (stepFast session plan.sinks (.add edges)).1.fleet = session.fleet := by
  obtain ⟨follows, closed, safe⟩ := after_follows (start_follows plan.sources) plan.sinks
    (initial_tracks (sinks := plan.sinks) plan.separate).closed
    (initial_safe plan.sources plan.sinks plan.separate) changes
  exact stepFast_holds follows plan.sinks closed safe edges holds

/-- A change that is rejected leaves the kernel as it was, so the rejection stands until
a change is approved. -/
theorem stepFast_reject (indexed : Indexed) (sinks : List Node) (change : Change)
    (route : List Node) (rejected : (stepFast indexed sinks change).2 = .reject route) :
    (stepFast indexed sinks change).1 = indexed := by
  cases change with
  | remove removed => simp [stepFast] at rejected
  | add added =>
    unfold stepFast at rejected ⊢
    dsimp only at rejected ⊢
    split
    · rfl
    · next clear =>
      rw [clear] at rejected
      cases rejected

end Piecemeal
