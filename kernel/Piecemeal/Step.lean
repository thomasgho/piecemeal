import Piecemeal.Closure

namespace Piecemeal

def initialFleet (sources : List Node) : Fleet :=
  ⟨sources.map (fun node ↦ ⟨node, []⟩), []⟩

def candidateEdges (fleet : Fleet) (change : Change) : List Edge :=
  let retained := fleet.edges.filter (fun edge ↦ !change.remove.contains edge)
  (retained ++ change.add).eraseDups

def findSink (paths : Trails) (sinks : List Node) : Option Trail :=
  paths.find? (fun path ↦ sinks.contains path.node)

private def newlyExposed (before after : Trails) : List Node :=
  let added := after.take (after.length - before.length)
  added.reverse.map Trail.node

def step (fleet : Fleet) (sinks : List Node) (change : Change) : Fleet × Decision :=
  let edges := candidateEdges fleet change
  let paths := closure fleet.paths edges
  match findSink paths sinks with
  | some path => (fleet, .reject path.reversedNodes.reverse)
  | none => (⟨paths, edges⟩, .approve (newlyExposed fleet.paths paths))

end Piecemeal
