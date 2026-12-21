import Piecemeal.Grow
import Piecemeal.Proofs.Closure

namespace Piecemeal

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

def leaves (node : Node) (edge : Nat × Edge) : Bool :=
  edge.2.1 == node

/-- Places fall along the list, so the greatest is the first. -/
def Falling (placed : Placed) : Prop :=
  placed.Pairwise (fun first second ↦ second.1 < first.1)

theorem getD_enter (leaving : Std.HashMap Node Placed) (placed : Placed) (node : Node) :
    (enter leaving placed).getD node [] =
      placed.filter (leaves node) ++ leaving.getD node [] := by
  induction placed with
  | nil => rfl
  | cons first rest next =>
    have step : enter leaving (first :: rest) = (enter leaving rest).insert first.2.1
        (first :: (enter leaving rest).getD first.2.1 []) := rfl
    rw [step, Std.HashMap.getD_insert, List.filter_cons]
    unfold leaves at next ⊢
    by_cases same : first.2.1 = node
    · subst same
      simp [next]
    · simp [same, next]

theorem getD_forget (leaving : Std.HashMap Node Placed) (removed : List Edge) (node : Node)
    (listed : ∀ edge ∈ leaving.getD node [], edge.2.1 = node) :
    (forget leaving removed).getD node [] =
      (leaving.getD node []).filter (fun placed ↦ !removed.contains placed.2) := by
  induction removed generalizing leaving with
  | nil => exact (List.filter_eq_self.mpr fun _ _ ↦ rfl).symm
  | cons first rest next =>
    have step : forget leaving (first :: rest) = forget (leaving.insert first.1
        ((leaving.getD first.1 []).filter (fun placed ↦ placed.2 != first))) rest := rfl
    have here : (leaving.insert first.1
        ((leaving.getD first.1 []).filter (fun placed ↦ placed.2 != first))).getD node [] =
        (leaving.getD node []).filter (fun placed ↦ placed.2 != first) := by
      rw [Std.HashMap.getD_insert]
      by_cases same : first.1 = node
      · subst same
        simp
      · simp only [beq_iff_eq, same, ↓reduceIte]
        symm
        apply List.filter_eq_self.mpr
        intro edge member
        apply bne_iff_ne.mpr
        intro equal
        exact same (equal ▸ listed edge member)
    rw [step, next _ (by
      intro edge member
      rw [here] at member
      exact listed edge (List.mem_filter.mp member).1), here, List.filter_filter]
    apply List.filter_congr
    intro edge _
    apply Bool.eq_iff_iff.mpr
    simp [and_comm]

theorem getElem?_queue_of (ready : Std.TreeMap Nat Edge) (placed : Placed) (place : Nat)
    (edge : Edge) (found : (queue ready placed)[place]? = some edge) :
    (place, edge) ∈ placed ∨ ready[place]? = some edge := by
  induction placed generalizing ready with
  | nil => exact Or.inr found
  | cons first rest next =>
    have step : queue ready (first :: rest) = queue (ready.insert first.1 first.2) rest := rfl
    rw [step] at found
    rcases next _ found with later | here
    · exact Or.inl (List.mem_cons_of_mem _ later)
    · rw [Std.TreeMap.getElem?_insert] at here
      split at here
      · next same =>
        have place_eq := Nat.compare_eq_eq.mp same
        have edge_eq := Option.some.inj here
        exact Or.inl (by rw [← place_eq, ← edge_eq]; exact List.mem_cons_self)
      · exact Or.inr here

theorem getElem?_queue (ready : Std.TreeMap Nat Edge) (placed : Placed) (place : Nat)
    (edge : Edge) (present : (place, edge) ∈ placed ∨ ready[place]? = some edge)
    (only : ∀ other, (place, other) ∈ placed → other = edge) :
    (queue ready placed)[place]? = some edge := by
  induction placed generalizing ready with
  | nil => simpa [queue] using present
  | cons first rest next =>
    have step : queue ready (first :: rest) = queue (ready.insert first.1 first.2) rest := rfl
    rw [step]
    apply next
    · rw [Std.TreeMap.getElem?_insert]
      by_cases same : first.1 = place
      · right
        have equal := only first.2 (by rw [← same]; exact List.mem_cons_self)
        simp [same, equal]
      · have differs : ¬ compare first.1 place = Ordering.eq := fun equal ↦
          same (Nat.compare_eq_eq.mp equal)
        simp only [differs, ↓reduceIte]
        rcases present with member | held
        · rcases List.mem_cons.mp member with head | tail
          · exact absurd (congrArg Prod.fst head).symm same
          · exact Or.inl tail
        · exact Or.inr held
    · intro other member
      exact only other (List.mem_cons_of_mem _ member)

theorem size_queue (ready : Std.TreeMap Nat Edge) (placed : Placed) :
    (queue ready placed).size ≤ ready.size + placed.length := by
  induction placed generalizing ready with
  | nil => simp [queue]
  | cons first rest next =>
    have step : queue ready (first :: rest) = queue (ready.insert first.1 first.2) rest := rfl
    have rest_le := next (ready.insert first.1 first.2)
    have grown : (ready.insert first.1 first.2).size ≤ ready.size + 1 :=
      Std.TreeMap.size_insert_le
    rw [step, List.length_cons]
    omega

/-- An edge's place says which edge it is. -/
theorem falling_unique {placed : Placed} (falling : Falling placed) {place : Nat}
    {one other : Edge} (first : (place, one) ∈ placed) (second : (place, other) ∈ placed) :
    other = one := by
  induction placed with
  | nil => cases first
  | cons head rest next =>
    obtain ⟨above, later⟩ := List.pairwise_cons.mp falling
    rcases List.mem_cons.mp first with here | there
    · rcases List.mem_cons.mp second with here' | there'
      · exact congrArg Prod.snd (here'.trans here.symm)
      · have := above _ there'
        rw [← here] at this
        exact absurd this (Nat.lt_irrefl _)
    · rcases List.mem_cons.mp second with here' | there'
      · have := above _ there
        rw [← here'] at this
        exact absurd this (Nat.lt_irrefl _)
      · exact next later there there'

/-- The edge with the greatest place among those chosen is the first in the list. -/
theorem find?_greatest {placed : Placed} (falling : Falling placed) {chosen : Edge → Bool}
    {place : Nat} {edge : Edge} (member : (place, edge) ∈ placed) (active : chosen edge = true)
    (greatest : ∀ other ∈ placed, chosen other.2 = true → other.1 ≤ place) :
    (placed.map Prod.snd).find? chosen = some edge := by
  induction placed with
  | nil => cases member
  | cons head rest next =>
    obtain ⟨above, later⟩ := List.pairwise_cons.mp falling
    rw [List.map_cons, List.find?_cons]
    rcases List.mem_cons.mp member with here | there
    · rw [← here]
      simp [active]
    · have lower := above _ there
      cases on : chosen head.2 with
      | true =>
        have := greatest head List.mem_cons_self on
        omega
      | false =>
        exact next later there fun other present ↦
          greatest other (List.mem_cons_of_mem _ present)

/-- What `grow` must hold to take the edges `closure` takes and extend the trails as it
does: a trail is at hand for every exposed node, every enabled edge is ready, a ready edge
is one of the fleet's that leaves an exposed node, and there is fuel for every edge that is
ready or can still become so. -/
structure Kept (placed : Placed) (base : Node → Option Trail) (paths : Trails) (fuel : Nat)
    (seen : Std.HashMap Node Trail) (new : Trails) (ready : Std.TreeMap Nat Edge) : Prop where
  trailed : ∀ node, seen[node]?.or (base node) =
    (new ++ paths).find? (fun path ↦ path.node == node)
  holds : ∀ edge ∈ placed, enabled (new ++ paths) edge.2 = true → ready[edge.1]? = some edge.2
  sourced : ∀ (place : Nat) (edge : Edge), ready[place]? = some edge →
    (place, edge) ∈ placed ∧ exposed (new ++ paths) edge.1 = true
  fueled : ready.size + placed.countP (fun edge ↦ !exposed (new ++ paths) edge.2.1) ≤ fuel

theorem isSome_find?_exposed (paths : Trails) (node : Node) :
    (paths.find? (fun path ↦ path.node == node)).isSome = exposed paths node := by
  apply Bool.eq_iff_iff.mpr
  rw [List.find?_isSome]
  simp [exposed]

theorem size_erase_present {ready : Std.TreeMap Nat Edge} {place : Nat} {edge : Edge}
    (found : ready[place]? = some edge) : (ready.erase place).size + 1 = ready.size := by
  have held : place ∈ ready := Std.TreeMap.mem_iff_isSome_getElem?.mpr (by rw [found]; rfl)
  have some : ready.isEmpty = false :=
    Std.TreeMap.isEmpty_eq_false_iff_exists_mem.mpr ⟨place, held⟩
  rw [Std.TreeMap.isEmpty_eq_size_eq_zero] at some
  rw [Std.TreeMap.size_erase, Std.TreeMap.contains_iff_mem.mpr held]
  simp at some ⊢
  omega

/-- Exposing a node moves the edges that leave it from those that wait to those ready. -/
theorem waiting_extend (placed : Placed) (paths : Trails) (edge : Edge)
    (hidden : exposed paths edge.2 = false) :
    (placed.filter (leaves edge.2)).length +
        placed.countP (fun other ↦ !exposed (extend paths edge) other.2.1) =
      placed.countP (fun other ↦ !exposed paths other.2.1) := by
  have at_node : ∀ node, exposed (extend paths edge) node = (node == edge.2 || exposed paths node) := by
    intro node
    apply Bool.eq_iff_iff.mpr
    simp [exposed_extend]
  induction placed with
  | nil => rfl
  | cons head rest next =>
    rw [List.filter_cons, List.countP_cons, List.countP_cons, ← next]
    unfold leaves
    rw [at_node]
    by_cases same : head.2.1 = edge.2
    · simp [same, hidden]
      omega
    · simp [same]
      omega

/-- With no edge ready, nothing is enabled. -/
theorem Kept.settled {placed : Placed} {base : Node → Option Trail} {paths : Trails} {fuel : Nat}
    {seen : Std.HashMap Node Trail} {new : Trails} {ready : Std.TreeMap Nat Edge}
    (kept : Kept placed base paths fuel seen new ready) (none : ready.size = 0) :
    closure (new ++ paths) (placed.map Prod.snd) = new ++ paths := by
  apply closure_idle
  intro edge member active
  obtain ⟨found, present, same⟩ := List.mem_map.mp member
  have := size_erase_present (kept.holds found present (by rw [same]; exact active))
  omega

theorem grow_eq (placed : Placed) (falling : Falling placed) (out : Node → Placed)
    (listed : ∀ node, out node = placed.filter (leaves node)) (base : Node → Option Trail)
    (paths : Trails) (fuel : Nat) (seen : Std.HashMap Node Trail) (new : Trails)
    (ready : Std.TreeMap Nat Edge) (kept : Kept placed base paths fuel seen new ready) :
    grow out base fuel seen new ready ++ paths =
      closure (new ++ paths) (placed.map Prod.snd) := by
  induction fuel generalizing seen new ready with
  | zero =>
    have empty := kept.fueled
    exact (kept.settled (by omega)).symm
  | succ fuel next =>
    unfold grow
    split
    · next none =>
      have empty := Std.TreeMap.maxKey?_eq_none_iff.mp none
      rw [Std.TreeMap.isEmpty_eq_size_eq_zero] at empty
      exact (kept.settled (by simpa using empty)).symm
    · next place greatest =>
      obtain ⟨held, above⟩ := Std.TreeMap.maxKey?_eq_some_iff_mem_and_forall.mp greatest
      split
      · next missing =>
        have some := Std.TreeMap.mem_iff_isSome_getElem?.mp held
        rw [missing] at some
        cases some
      · next edge found =>
        obtain ⟨member, source⟩ := kept.sourced place edge found
        have smaller := size_erase_present found
        have fueled := kept.fueled
        have known : (seen[edge.2]?.or (base edge.2)).isSome = exposed (new ++ paths) edge.2 := by
          rw [kept.trailed, isSome_find?_exposed]
        -- Edges other than this one stay ready when it is taken.
        have others : ∀ other ∈ placed, enabled (new ++ paths) other.2 = true →
            other.2 ≠ edge → (ready.erase place)[other.1]? = some other.2 := by
          intro other present active differs
          rw [Std.TreeMap.getElem?_erase]
          have apart : ¬ compare place other.1 = Ordering.eq := by
            intro equal
            have same := Nat.compare_eq_eq.mp equal
            exact differs (falling_unique falling member (by rw [same]; exact present))
          simp only [apart, ↓reduceIte]
          exact kept.holds other present active
        have remains : ∀ (other : Nat) (left : Edge), (ready.erase place)[other]? = some left →
            ready[other]? = some left := by
          intro other left present
          rw [Std.TreeMap.getElem?_erase] at present
          split at present
          · cases present
          · exact present
        split
        · next seenAlready =>
          rw [known] at seenAlready
          have rest : Kept placed base paths fuel seen new (ready.erase place) := by
            refine ⟨kept.trailed, ?_, ?_, by omega⟩
            · intro other present active
              apply others other present active
              intro same
              rw [same] at active
              exact enabled_target active seenAlready
            · intro other left present
              exact kept.sourced other left (remains other left present)
          exact next _ _ _ rest
        · next unseen =>
          have hidden : exposed (new ++ paths) edge.2 = false := by
            rw [← known]
            exact Bool.eq_false_iff.mpr unseen
          have active : enabled (new ++ paths) edge = true := by
            simp [enabled, source, hidden]
          have first : (placed.map Prod.snd).find? (enabled (new ++ paths)) = some edge := by
            apply find?_greatest falling member active
            intro other present on
            have ready_other : other.1 ∈ ready := Std.TreeMap.mem_iff_isSome_getElem?.mpr
              (by rw [kept.holds other present on]; rfl)
            exact Nat.isLE_compare.mp (above _ ready_other)
          rw [closure_step first]
          generalize trail_eq : (⟨edge.2, ((seen[edge.1]?.or (base edge.1)).map
            Trail.reversedNodes).getD []⟩ : Trail) = trail
          have extended : trail :: (new ++ paths) = extend (new ++ paths) edge := by
            rw [← trail_eq]
            unfold extend
            rw [kept.trailed]
          have rest : Kept placed base paths fuel (seen.insert edge.2 trail) (trail :: new)
              (queue (ready.erase place) (out edge.2)) := by
            have named : trail.node = edge.2 := by rw [← trail_eq]
            have unique : ∀ (other : Nat) (one two : Edge), (other, one) ∈ placed →
                (other, two) ∈ out edge.2 → two = one := by
              intro other one two there here
              rw [listed] at here
              exact falling_unique falling there (List.mem_filter.mp here).1
            refine ⟨?_, ?_, ?_, ?_⟩
            · intro node
              rw [List.cons_append, List.find?_cons, named, Std.HashMap.getElem?_insert]
              cases edge.2 == node with
              | true => rfl
              | false => exact kept.trailed node
            · intro other present on
              rw [List.cons_append, extended] at on
              apply getElem?_queue _ _ _ _ _ fun two here ↦ unique other.1 other.2 two present here
              have source' := (exposed_extend (new ++ paths) edge other.2.1).mp (enabled_source on)
              have target : exposed (new ++ paths) other.2.2 ≠ true := fun shown ↦
                enabled_target on ((exposed_extend _ edge other.2.2).mpr (Or.inr shown))
              rcases source' with fresh | old
              · left
                rw [listed]
                exact List.mem_filter.mpr ⟨present, by simp [leaves, fresh]⟩
              · right
                apply others other present
                · simp [enabled, old, Bool.eq_false_iff.mpr target]
                · intro same
                  rw [same] at on
                  exact enabled_target on ((exposed_extend _ edge edge.2).mpr (Or.inl rfl))
            · intro other left present
              rw [List.cons_append, extended]
              rcases getElem?_queue_of _ _ _ _ present with fresh | old
              · rw [listed] at fresh
                obtain ⟨within, from_node⟩ := List.mem_filter.mp fresh
                exact ⟨within, (exposed_extend _ edge left.1).mpr
                  (Or.inl (by simpa [leaves] using from_node))⟩
              · obtain ⟨within, shown⟩ := kept.sourced other left (remains other left old)
                exact ⟨within, (exposed_extend _ edge left.1).mpr (Or.inr shown)⟩
            · rw [List.cons_append, extended]
              have moved := waiting_extend placed (new ++ paths) edge hidden
              have queued := size_queue (ready.erase place) (out edge.2)
              rw [listed] at queued ⊢
              omega
          rw [← extended, ← List.cons_append]
          dsimp only
          rw [trail_eq]
          exact next _ _ _ rest

end Piecemeal
