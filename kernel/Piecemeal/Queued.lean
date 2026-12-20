import Std.Data.TreeSet
import Std.Data.HashMap
import Std.Data.HashSet
import Piecemeal.Closure

namespace Piecemeal

/-- The places in a list of the edges that leave each node. -/
def leaving (edges : List Edge) : Std.HashMap Node (List Nat) :=
  edges.zipIdx.foldl
    (fun found (edge, place) ↦ found.insert edge.1 (place :: found.getD edge.1 [])) ∅

/-- The places of the edges that leave a node that is known. -/
def readyPlaces (known : Std.HashSet Node) (edges : List Edge) : List Nat :=
  (edges.zipIdx.filter (fun placed ↦ known.contains placed.1.1)).map (·.2)

/-- The trail of each exposed node. -/
def trailsOf (paths : Trails) : Std.HashMap Node Trail :=
  paths.foldr (fun path found ↦ found.insert path.node path) ∅

/-- The trail `extend` gives the node an edge leads to, with the trail of the edge's
source looked up and not searched for. -/
def extendFast (trails : Std.HashMap Node Trail) (edge : Edge) : Trail :=
  ⟨edge.2, ((trails[edge.1]?).map Trail.reversedNodes).getD []⟩

/-- How many of the edges lead to a node that is not known. -/
def unknownTargets (edges : Array Edge) (known : Std.HashSet Node) : Nat :=
  edges.toList.countP (fun edge ↦ !known.contains edge.2)

theorem countP_lt {α : Type} {narrow wide : α → Bool} {items : List α}
    (within : ∀ item ∈ items, narrow item = true → wide item = true) {item : α}
    (member : item ∈ items) (inWide : wide item = true) (notNarrow : narrow item = false) :
    items.countP narrow < items.countP wide := by
  induction items with
  | nil => cases member
  | cons first rest next =>
    have rest_le : rest.countP narrow ≤ rest.countP wide :=
      List.countP_mono_left fun other present ↦ within other (List.mem_cons_of_mem _ present)
    rw [List.countP_cons, List.countP_cons]
    rcases List.mem_cons.mp member with same | later
    · subst same
      simp [inWide, notNarrow]
      omega
    · have smaller := next (fun other present ↦ within other (List.mem_cons_of_mem _ present)) later
      by_cases firstNarrow : narrow first = true
      · simp [firstNarrow, within first List.mem_cons_self firstNarrow]
        omega
      · simp [firstNarrow]
        omega

theorem size_erase_least {ready : Std.TreeSet Nat} {place : Nat}
    (least : ready.min? = some place) : (ready.erase place).size < ready.size := by
  have member : place ∈ ready := (Std.TreeSet.min?_eq_some_iff_mem_and_forall.mp least).1
  have held : ready.contains place = true := Std.TreeSet.contains_iff_mem.mpr member
  have some : ready.isEmpty = false := Std.TreeSet.isEmpty_eq_false_iff_exists_mem.mpr ⟨place, member⟩
  rw [Std.TreeSet.isEmpty_eq_size_eq_zero] at some
  rw [Std.TreeSet.size_erase, held]
  simp at some ⊢
  omega

theorem unknownTargets_insert {edges : Array Edge} {known : Std.HashSet Node} {place : Nat}
    {edge : Edge} (found : edges[place]? = some edge) (unknown : ¬known.contains edge.2 = true) :
    unknownTargets edges (known.insert edge.2) < unknownTargets edges known := by
  have member : edge ∈ edges.toList := by
    have listed : edges.toList[place]? = some edge := by simpa using found
    exact List.mem_of_getElem? listed
  unfold unknownTargets
  apply countP_lt (item := edge) _ member
  · simpa using unknown
  · simp [Std.HashSet.contains_insert]
  · intro other _ narrow
    simp [Std.HashSet.contains_insert] at narrow ⊢
    exact narrow.2

/-- The closure, taking the enabled edge that comes first in the list each time, as
`closure` does. The edges that may be enabled are kept ready by their place, so that a
step costs what it exposes and not every edge. -/
def closureQueued (edges : Array Edge) (out : Std.HashMap Node (List Nat))
    (known : Std.HashSet Node) (trails : Std.HashMap Node Trail) (paths : Trails)
    (ready : Std.TreeSet Nat) : Trails × Std.HashSet Node :=
  match _least : ready.min? with
  | none => (paths, known)
  | some place =>
    match _edge : edges[place]? with
    | none => closureQueued edges out known trails paths (ready.erase place)
    | some edge =>
      if _known : known.contains edge.2 then
        closureQueued edges out known trails paths (ready.erase place)
      else
        closureQueued edges out (known.insert edge.2)
          (trails.insert edge.2 (extendFast trails edge)) (extendFast trails edge :: paths)
          ((ready.erase place).insertMany (out.getD edge.2 []))
termination_by (unknownTargets edges known, ready.size)
decreasing_by
  all_goals simp_wf
  · exact Prod.Lex.right _ (size_erase_least _least)
  · exact Prod.Lex.right _ (size_erase_least _least)
  · exact Prod.Lex.left _ _ (unknownTargets_insert _edge _known)

/-- The closure of `closure`, with the set of exposed nodes it arrives at. The edges are
looked at once to find those that leave an exposed node and to list every edge under its
source, and the trails once to find each by its node. After that each exposed node costs
the edges that leave it. -/
def closureFast (known : Std.HashSet Node) (paths : Trails) (edges : List Edge) :
    Trails × Std.HashSet Node :=
  closureQueued edges.toArray (leaving edges) known (trailsOf paths) paths
    ((∅ : Std.TreeSet Nat).insertMany (readyPlaces known edges))

end Piecemeal
