import Std.Data.TreeMap
import Std.Data.HashMap
import Std.Data.HashSet
import Piecemeal.Closure

namespace Piecemeal

/-- Edges with the order they were granted in, the latest first. A place is never given
again, so the edges of a fleet keep theirs when others are removed. -/
abbrev Placed := List (Nat × Edge)

/-- Gives new edges their places, the first of them the greatest. -/
def number (next : Nat) (edges : List Edge) : Placed × Nat :=
  edges.foldr (fun edge numbered ↦ ((numbered.2, edge) :: numbered.1, numbered.2 + 1)) ([], next)

/-- Lists edges under the nodes they leave, before those that are listed there. -/
def enter (leaving : Std.HashMap Node Placed) (placed : Placed) : Std.HashMap Node Placed :=
  placed.foldr (fun edge leaving ↦
    leaving.insert edge.2.1 (edge :: leaving.getD edge.2.1 [])) leaving

/-- Takes removed edges, which `gone` holds, from the nodes they are listed under. All that
leave one node go at once, so that a node with many costs them once. -/
def forget (leaving : Std.HashMap Node Placed) (gone : Std.HashSet Edge) (removed : List Edge) :
    Std.HashMap Node Placed :=
  removed.foldl (fun leaving edge ↦
    leaving.insert edge.1 ((leaving.getD edge.1 []).filter (fun placed ↦ !gone.contains placed.2)))
    leaving

def queue (ready : Std.TreeMap Nat Edge) (placed : Placed) : Std.TreeMap Nat Edge :=
  placed.foldl (fun ready edge ↦ ready.insert edge.1 edge.2) ready

/-- The trails of `closure` that `paths` does not have, where `base` looks a trail of
`paths` up and `out` lists the edges that leave a node. `ready` holds the edges that may be
enabled, and the one with the greatest place comes first in the list `closure` reads. So
this costs the nodes that are exposed and the edges that leave them, and not the fleet.
`fuel` bounds the edges that can ever be ready. -/
def grow (out : Node → Placed) (base : Node → Option Trail) :
    Nat → Std.HashMap Node Trail → Trails → Std.TreeMap Nat Edge → Trails
  | 0, _, new, _ => new
  | fuel + 1, seen, new, ready =>
    match ready.maxKey? with
    | none => new
    | some place =>
      match ready[place]? with
      | none => new
      | some edge =>
        if (seen[edge.2]?.or (base edge.2)).isSome then
          grow out base fuel seen new (ready.erase place)
        else
          let source := seen[edge.1]?.or (base edge.1)
          let trail : Trail := ⟨edge.2, (source.map Trail.reversedNodes).getD []⟩
          grow out base fuel (seen.insert edge.2 trail) (trail :: new)
            (queue (ready.erase place) (out edge.2))

end Piecemeal
