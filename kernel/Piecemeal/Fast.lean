import Std.Data.HashSet
import Piecemeal.History

namespace Piecemeal

structure Indexed where
  fleet : Fleet
  /-- Mirrors `exposed fleet.paths`. -/
  known : Std.HashSet Node

def distinct (nodes : List Node) : Bool :=
  (Std.HashSet.ofList nodes).size == nodes.length

def enabledFast (known : Std.HashSet Node) (edge : Edge) : Bool :=
  known.contains edge.1 && !known.contains edge.2

def closureFast (known : Std.HashSet Node) (paths : Trails) (edges : List Edge) :
    Trails × Std.HashSet Node :=
  match _found : edges.find? (enabledFast known) with
  | none => (paths, known)
  | some edge => closureFast (known.insert edge.2) (extend paths edge) (edges.erase edge)
termination_by edges.length
decreasing_by exact length_erase_lt _found

def closeFast (indexed : Indexed) (sinks : List Node) (edges : List Edge) : Indexed × Decision :=
  let result := closureFast indexed.known indexed.fleet.paths edges
  match findSink result.1 sinks with
  | some path => (indexed, .reject path.reversedNodes.reverse)
  | none =>
    (⟨⟨result.1, edges⟩, result.2⟩, .approve (newlyExposed indexed.fleet.paths result.1))

/-- A removal, and an addition none of whose new edges is enabled, cannot expose anything in
a fleet that is already closed, so neither needs the closure or the sink search. -/
def stepFast (indexed : Indexed) (sinks : List Node) : Change → Indexed × Decision
  | .remove removed =>
    let edges := candidateEdges indexed.fleet (.remove removed)
    (⟨⟨indexed.fleet.paths, edges⟩, indexed.known⟩, .approve [])
  | .add added =>
    let fresh := freshEdges indexed.fleet added
    let edges := indexed.fleet.edges ++ fresh
    if fresh.any (enabledFast indexed.known) then
      closeFast indexed sinks edges
    else
      (⟨⟨indexed.fleet.paths, edges⟩, indexed.known⟩, .approve [])

def advanceFast (sinks : List Node) (history : Indexed × List Decision) (change : Change) :
    Indexed × List Decision :=
  let (next, decision) := stepFast history.1 sinks change
  (next, decision :: history.2)

def runHistoryFast (sources sinks : List Node) (changes : List Change) : History :=
  let start : Indexed × List Decision :=
    (⟨initialFleet sources, Std.HashSet.ofList sources⟩, [])
  let (indexed, decisions) := changes.foldl (advanceFast sinks) start
  (indexed.fleet, decisions.reverse)

def Plan.runFast (plan : Plan) : History :=
  runHistoryFast plan.sources plan.sinks plan.changes

def Indexed.start (sources : List Node) : Indexed :=
  ⟨initialFleet sources, Std.HashSet.ofList sources⟩

/-- The decisions made when the changes arrive one at a time, each answered before the next
is known. -/
def followFast (sinks : List Node) : Indexed → List Change → List Decision
  | _, [] => []
  | indexed, change :: rest =>
    (stepFast indexed sinks change).2 :: followFast sinks (stepFast indexed sinks change).1 rest

end Piecemeal
