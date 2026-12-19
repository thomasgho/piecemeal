import Piecemeal.Closure

namespace Piecemeal

def initialFleet (sources : List Node) : Fleet :=
  ⟨sources.map (fun node ↦ ⟨node, []⟩), []⟩

def freshEdges (fleet : Fleet) (edges : List Edge) : List Edge :=
  (edges.filter (fun edge ↦ !fleet.edges.contains edge)).eraseDups

def candidateEdges (fleet : Fleet) : Change → List Edge
  | .add edges => fleet.edges ++ freshEdges fleet edges
  | .remove edges => fleet.edges.filter (fun edge ↦ !edges.contains edge)

/-- The sink exposed first, so that the route to it passes through no other sink. Trails
are newest first, so that is the last one found. -/
def findSink (paths : Trails) (sinks : List Node) : Option Trail :=
  paths.foldl (fun oldest path ↦ if sinks.contains path.node then some path else oldest) none

def newlyExposed (before after : Trails) : List Node :=
  let added := after.take (after.length - before.length)
  added.reverse.map Trail.node

def step (fleet : Fleet) (sinks : List Node) (change : Change) : Fleet × Decision :=
  let edges := candidateEdges fleet change
  let paths := closure fleet.paths edges
  match findSink paths sinks with
  | some path => (fleet, .reject path.reversedNodes.reverse)
  | none => (⟨paths, edges⟩, .approve (newlyExposed fleet.paths paths))

end Piecemeal
