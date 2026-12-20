import Piecemeal.Queued
import Piecemeal.Proofs.Closure

namespace Piecemeal

def Mirrors (known : Std.HashSet Node) (paths : Trails) : Prop :=
  ∀ node, known.contains node = exposed paths node

theorem mirrors_extend {known : Std.HashSet Node} {paths : Trails}
    (mirror : Mirrors known paths) (edge : Edge) :
    Mirrors (known.insert edge.2) (extend paths edge) := by
  intro node
  rw [Std.HashSet.contains_insert, mirror]
  rfl

theorem find?_erase_of_false {chosen : Edge → Bool} (edges : List Edge) {dead : Edge}
    (off : chosen dead = false) : (edges.erase dead).find? chosen = edges.find? chosen := by
  induction edges with
  | nil => rfl
  | cons first rest next =>
    rw [List.erase_cons]
    by_cases same : first == dead
    · have equal : first = dead := eq_of_beq same
      simp [equal, off]
    · simp [same, List.find?_cons, next]

/-- An edge into a node that is already exposed is never enabled again, so it makes no
difference whether the closure still has it. -/
theorem closure_erase_dead (paths : Trails) (edges : List Edge) (dead : Edge)
    (known : exposed paths dead.2 = true) :
    closure paths (edges.erase dead) = closure paths edges := by
  have off : ∀ paths : Trails, exposed paths dead.2 = true → enabled paths dead = false := by
    intro paths known
    simp [enabled, known]
  induction paths, edges using closure.induct with
  | case1 paths edges done =>
    rw [closure, find?_erase_of_false edges (off paths known), done, closure, done]
  | case2 paths edges edge found next =>
    have later : exposed (extend paths edge) dead.2 = true :=
      (exposed_extend paths edge dead.2).mpr (Or.inr known)
    rw [closure, find?_erase_of_false edges (off paths known), found]
    show closure (extend paths edge) ((edges.erase dead).erase edge) = closure paths edges
    rw [List.erase_comm, next later]
    conv => rhs; rw [closure, found]

/-- The closure takes the first enabled edge and goes on with every edge. -/
theorem closure_step {paths : Trails} {edges : List Edge} {edge : Edge}
    (found : edges.find? (enabled paths) = some edge) :
    closure paths edges = closure (extend paths edge) edges := by
  rw [closure, found]
  exact closure_erase_dead _ _ edge ((exposed_extend paths edge edge.2).mpr (Or.inl rfl))

/-- What the queued closure must hold to take the edges `closure` takes and extend the
trails as it does: every node's trail is at hand, every enabled edge is ready, and a ready
edge leaves an exposed node. -/
structure Ready (edges : Array Edge) (known : Std.HashSet Node)
    (trails : Std.HashMap Node Trail) (paths : Trails) (ready : Std.TreeSet Nat) : Prop where
  mirror : Mirrors known paths
  trailed : ∀ node, trails[node]? = paths.find? (fun path ↦ path.node == node)
  holds : ∀ place edge, edges[place]? = some edge → enabled paths edge = true → place ∈ ready
  sourced : ∀ place ∈ ready, ∀ edge, edges[place]? = some edge → exposed paths edge.1 = true

/-- The map of places by source lists every edge under its source and nowhere else. -/
structure Leaving (edges : Array Edge) (out : Std.HashMap Node (List Nat)) : Prop where
  complete : ∀ place edge, edges[place]? = some edge → place ∈ out.getD edge.1 []
  sound : ∀ node, ∀ place ∈ out.getD node [], ∀ edge, edges[place]? = some edge → edge.1 = node

section Unfolding

variable {edges : Array Edge} {out : Std.HashMap Node (List Nat)} {known : Std.HashSet Node}
  {trails : Std.HashMap Node Trail} {paths : Trails} {ready : Std.TreeSet Nat} {place : Nat}
  {edge : Edge}

theorem closureQueued_done (least : ready.min? = none) :
    closureQueued edges out known trails paths ready = (paths, known) := by
  rw [closureQueued]
  split
  · rfl
  · next other found => rw [least] at found; cases found

theorem closureQueued_missing (least : ready.min? = some place) (missing : edges[place]? = none) :
    closureQueued edges out known trails paths ready =
      closureQueued edges out known trails paths (ready.erase place) := by
  rw [closureQueued]
  split
  · next found => rw [least] at found; cases found
  · next other found =>
    obtain rfl : place = other := Option.some.inj (least.symm.trans found)
    split
    · rfl
    · next present => rw [missing] at present; cases present

theorem closureQueued_seen (least : ready.min? = some place) (found : edges[place]? = some edge)
    (seen : known.contains edge.2 = true) :
    closureQueued edges out known trails paths ready =
      closureQueued edges out known trails paths (ready.erase place) := by
  rw [closureQueued]
  split
  · next none => rw [least] at none; cases none
  · next other first =>
    obtain rfl : place = other := Option.some.inj (least.symm.trans first)
    split
    · next missing => cases found.symm.trans missing
    · next present here =>
      obtain rfl : edge = present := Option.some.inj (found.symm.trans here)
      simp [seen]

theorem closureQueued_take (least : ready.min? = some place) (found : edges[place]? = some edge)
    (unseen : ¬known.contains edge.2 = true) :
    closureQueued edges out known trails paths ready =
      closureQueued edges out (known.insert edge.2)
        (trails.insert edge.2 (extendFast trails edge)) (extendFast trails edge :: paths)
        ((ready.erase place).insertMany (out.getD edge.2 [])) := by
  rw [closureQueued]
  split
  · next none => rw [least] at none; cases none
  · next other first =>
    obtain rfl : place = other := Option.some.inj (least.symm.trans first)
    split
    · next missing => cases found.symm.trans missing
    · next present here =>
      obtain rfl : edge = present := Option.some.inj (found.symm.trans here)
      simp [unseen]

end Unfolding

theorem extendFast_eq {trails : Std.HashMap Node Trail} {paths : Trails}
    (trailed : ∀ node, trails[node]? = paths.find? (fun path ↦ path.node == node))
    (edge : Edge) : extendFast trails edge :: paths = extend paths edge := by
  unfold extendFast extend
  rw [trailed]

theorem trailed_extend {trails : Std.HashMap Node Trail} {paths : Trails}
    (trailed : ∀ node, trails[node]? = paths.find? (fun path ↦ path.node == node))
    (edge : Edge) (node : Node) :
    (trails.insert edge.2 (extendFast trails edge))[node]? =
      (extendFast trails edge :: paths).find? (fun path ↦ path.node == node) := by
  rw [Std.HashMap.getElem?_insert, List.find?_cons, trailed]
  have named : (extendFast trails edge).node = edge.2 := rfl
  rw [named]
  cases edge.2 == node <;> rfl

theorem closureQueued_eq (edges : Array Edge) (out : Std.HashMap Node (List Nat))
    (listed : Leaving edges out) (known : Std.HashSet Node) (trails : Std.HashMap Node Trail)
    (paths : Trails) (ready : Std.TreeSet Nat) (kept : Ready edges known trails paths ready) :
    (closureQueued edges out known trails paths ready).1 = closure paths edges.toList ∧
      Mirrors (closureQueued edges out known trails paths ready).2
        (closure paths edges.toList) := by
  induction known, trails, paths, ready using closureQueued.induct (edges := edges) (out := out)
    with
  | case1 known trails paths ready least =>
    have empty : ready.isEmpty = true := Std.TreeSet.min?_eq_none_iff.mp least
    have done : edges.toList.find? (enabled paths) = none := by
      apply List.find?_eq_none.mpr
      intro edge member active
      obtain ⟨place, found⟩ := List.getElem?_of_mem member
      have present : place ∈ ready := kept.holds place edge (by simpa using found) active
      have some : ready.isEmpty = false :=
        Std.TreeSet.isEmpty_eq_false_iff_exists_mem.mpr ⟨place, present⟩
      rw [empty] at some
      cases some
    rw [closureQueued_done least, closure, done]
    exact ⟨rfl, kept.mirror⟩
  | case2 known trails paths ready place least missing next =>
    rw [closureQueued_missing least missing]
    apply next
    refine ⟨kept.mirror, kept.trailed, ?_, ?_⟩
    · intro other edge found active
      have differs : place ≠ other := fun same ↦ by rw [same, found] at missing; cases missing
      exact Std.TreeSet.mem_erase.mpr ⟨by simpa using differs, kept.holds other edge found active⟩
    · intro other present
      exact kept.sourced other (Std.TreeSet.mem_erase.mp present).2
  | case3 known trails paths ready place least edge found seen next =>
    rw [closureQueued_seen least found seen]
    apply next
    have dead : enabled paths edge = false := by
      have exposedTarget : exposed paths edge.2 = true := by rw [← kept.mirror]; exact seen
      simp [enabled, exposedTarget]
    refine ⟨kept.mirror, kept.trailed, ?_, ?_⟩
    · intro other otherEdge otherFound active
      have differs : place ≠ other := fun same ↦ by
        rw [same, otherFound] at found
        cases found
        rw [dead] at active
        cases active
      exact Std.TreeSet.mem_erase.mpr
        ⟨by simpa using differs, kept.holds other otherEdge otherFound active⟩
    · intro other present
      exact kept.sourced other (Std.TreeSet.mem_erase.mp present).2
  | case4 known trails paths ready place least edge found unseen next =>
    obtain ⟨present, least_all⟩ := Std.TreeSet.min?_eq_some_iff_mem_and_forall.mp least
    have hidden : exposed paths edge.2 = false := by
      rw [← kept.mirror]
      simpa using unseen
    have active : enabled paths edge = true := by
      simp [enabled, kept.sourced place present edge found, hidden]
    have first : edges.toList.find? (enabled paths) = some edge := by
      have listed : edges.toList[place]? = some edge := by simpa using found
      obtain ⟨bound, same⟩ := List.getElem?_eq_some_iff.mp listed
      refine List.find?_eq_some_iff_getElem.mpr ⟨active, place, bound, same, ?_⟩
      intro earlier before
      have inRange : earlier < edges.toList.length := Nat.lt_trans before bound
      cases enabledEarlier : enabled paths edges.toList[earlier] with
      | false => rfl
      | true =>
        have earlierFound : edges[earlier]? = some edges.toList[earlier] := by simp
        have ready_earlier := kept.holds earlier _ earlierFound enabledEarlier
        have ordered := Nat.isLE_compare.mp (least_all earlier ready_earlier)
        omega
    rw [closureQueued_take least found unseen, closure_step first]
    have extended := extendFast_eq kept.trailed edge
    have trailed := trailed_extend kept.trailed edge
    rw [extended] at next trailed ⊢
    apply next
    refine ⟨mirrors_extend kept.mirror edge, trailed, ?_, ?_⟩
    · intro other otherEdge otherFound otherActive
      apply Std.TreeSet.mem_insertMany_list.mpr
      have source := (exposed_extend paths edge otherEdge.1).mp (enabled_source otherActive)
      have target : exposed paths otherEdge.2 ≠ true := fun known ↦
        enabled_target otherActive ((exposed_extend paths edge otherEdge.2).mpr (Or.inr known))
      rcases source with fresh | old
      · right
        have at_source := listed.complete other otherEdge otherFound
        rw [fresh] at at_source
        simpa using at_source
      · left
        have was : enabled paths otherEdge = true := by
          simp [enabled, old, Bool.eq_false_iff.mpr target]
        have differs : place ≠ other := fun same ↦ by
          rw [same, otherFound] at found
          cases found
          exact enabled_target otherActive
            ((exposed_extend paths edge edge.2).mpr (Or.inl rfl))
        exact Std.TreeSet.mem_erase.mpr
          ⟨by simpa using differs, kept.holds other otherEdge otherFound was⟩
    · intro other otherPresent otherEdge otherFound
      apply (exposed_extend paths edge otherEdge.1).mpr
      rcases Std.TreeSet.mem_insertMany_list.mp otherPresent with old | fresh
      · exact Or.inr (kept.sourced other (Std.TreeSet.mem_erase.mp old).2 otherEdge otherFound)
      · exact Or.inl (listed.sound edge.2 other (by simpa using fresh) otherEdge otherFound)

theorem mem_leaving_foldl (pairs : List (Edge × Nat)) (found : Std.HashMap Node (List Nat))
    (node : Node) (place : Nat) :
    place ∈ (pairs.foldl
        (fun found (edge, place) ↦ found.insert edge.1 (place :: found.getD edge.1 []))
        found).getD node [] ↔
      place ∈ found.getD node [] ∨ ∃ edge, (edge, place) ∈ pairs ∧ edge.1 = node := by
  induction pairs generalizing found with
  | nil => simp
  | cons first rest next =>
    rw [List.foldl_cons, next, Std.HashMap.getD_insert]
    by_cases same : first.1.1 = node
    · subst same
      simp only [beq_self_eq_true, ↓reduceIte, List.mem_cons]
      constructor
      · rintro ((here | before) | ⟨edge, later, source⟩)
        · exact Or.inr ⟨first.1, Or.inl (by rw [here]), rfl⟩
        · exact Or.inl before
        · exact Or.inr ⟨edge, Or.inr later, source⟩
      · rintro (before | ⟨edge, here | later, source⟩)
        · exact Or.inl (Or.inr before)
        · exact Or.inl (Or.inl (congrArg Prod.snd here))
        · exact Or.inr ⟨edge, later, source⟩
    · have differs : (first.1.1 == node) = false := beq_eq_false_iff_ne.mpr same
      simp only [differs, Bool.false_eq_true, ↓reduceIte, List.mem_cons]
      constructor
      · rintro (before | ⟨edge, later, source⟩)
        · exact Or.inl before
        · exact Or.inr ⟨edge, Or.inr later, source⟩
      · rintro (before | ⟨edge, here | later, source⟩)
        · exact Or.inl before
        · exact absurd (by subst here; exact source) same
        · exact Or.inr ⟨edge, later, source⟩

theorem leaving_lists (edges : List Edge) : Leaving edges.toArray (leaving edges) := by
  have placed : ∀ (place : Nat) (edge : Edge),
      edges.toArray[place]? = some edge ↔ (edge, place) ∈ edges.zipIdx := by
    intro place edge
    rw [List.mem_zipIdx_iff_getElem?]
    simp
  have listed := fun node place ↦ mem_leaving_foldl edges.zipIdx ∅ node place
  constructor
  · intro place edge found
    exact (listed edge.1 place).mpr (Or.inr ⟨edge, (placed place edge).mp found, rfl⟩)
  · intro node place present edge found
    rcases (listed node place).mp present with none | ⟨other, there, source⟩
    · simp at none
    · have same := (placed place other).mpr there
      rw [found] at same
      cases same
      exact source

theorem trailsOf_find (paths : Trails) (node : Node) :
    (trailsOf paths)[node]? = paths.find? (fun path ↦ path.node == node) := by
  induction paths with
  | nil => simp [trailsOf]
  | cons first rest next =>
    have step : trailsOf (first :: rest) = (trailsOf rest).insert first.node first := rfl
    rw [step, Std.HashMap.getElem?_insert, List.find?_cons, next]
    cases first.node == node <;> rfl

theorem readyPlaces_ready {known : Std.HashSet Node} {paths : Trails}
    (mirror : Mirrors known paths) (edges : List Edge) :
    Ready edges.toArray known (trailsOf paths) paths
      ((∅ : Std.TreeSet Nat).insertMany (readyPlaces known edges)) := by
  have placed : ∀ (place : Nat) (edge : Edge),
      edges.toArray[place]? = some edge ↔ (edge, place) ∈ edges.zipIdx := by
    intro place edge
    rw [List.mem_zipIdx_iff_getElem?]
    simp
  have member : ∀ place, place ∈ (∅ : Std.TreeSet Nat).insertMany (readyPlaces known edges) ↔
      ∃ edge, (edge, place) ∈ edges.zipIdx ∧ known.contains edge.1 = true := by
    intro place
    rw [Std.TreeSet.mem_insertMany_list]
    simp [readyPlaces]
  refine ⟨mirror, trailsOf_find paths, ?_, ?_⟩
  · intro place edge found active
    refine (member place).mpr ⟨edge, (placed place edge).mp found, ?_⟩
    rw [mirror]
    exact enabled_source active
  · intro place present edge found
    obtain ⟨other, there, sourced⟩ := (member place).mp present
    have same := (placed place other).mpr there
    rw [found] at same
    cases same
    rw [← mirror]
    exact sourced

theorem closureFast_eq (known : Std.HashSet Node) (paths : Trails) (edges : List Edge)
    (mirror : Mirrors known paths) :
    (closureFast known paths edges).1 = closure paths edges ∧
      Mirrors (closureFast known paths edges).2 (closure paths edges) := by
  have same := closureQueued_eq edges.toArray (leaving edges) (leaving_lists edges) known _
    paths _ (readyPlaces_ready mirror edges)
  simpa [closureFast] using same

end Piecemeal
