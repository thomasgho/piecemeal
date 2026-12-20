import Std.Data.HashSet
import Piecemeal.History

namespace Piecemeal

structure Indexed where
  fleet : Fleet
  /-- Mirrors `exposed fleet.paths`. -/
  known : Std.HashSet Node
  /-- Mirrors `fleet.edges`. -/
  granted : Std.HashSet Edge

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

def freshFast (granted : Std.HashSet Edge) (edges : List Edge) : List Edge :=
  (edges.filter (fun edge ↦ !granted.contains edge)).eraseDups

def eraseFast (granted : Std.HashSet Edge) (edges : List Edge) : Std.HashSet Edge :=
  edges.foldl (fun kept edge ↦ kept.erase edge) granted

def insertFast (granted : Std.HashSet Edge) (edges : List Edge) : Std.HashSet Edge :=
  edges.foldl (fun kept edge ↦ kept.insert edge) granted

/-- The set is added to only where the change is approved, and only once the fleet it came
from is no longer needed, so that it is updated in place and not copied. -/
def closeFast (indexed : Indexed) (sinks : List Node) (edges fresh : List Edge) :
    Indexed × Decision :=
  let result := closureFast indexed.known indexed.fleet.paths edges
  match findSink result.1 sinks with
  | some path => (indexed, .reject path.reversedNodes.reverse)
  | none =>
    (⟨⟨result.1, edges⟩, result.2, insertFast indexed.granted fresh⟩,
      .approve (newlyExposed indexed.fleet.paths result.1))

/-- A removal, and an addition none of whose new edges is enabled, cannot expose anything in
a fleet that is already closed, so neither needs the closure or the sink search. Whether an
edge is already granted is asked of a set, so that a change costs what it adds and not what
was granted before it. -/
def stepFast (indexed : Indexed) (sinks : List Node) : Change → Indexed × Decision
  | .remove removed =>
    let edges := candidateEdges indexed.fleet (.remove removed)
    (⟨⟨indexed.fleet.paths, edges⟩, indexed.known, eraseFast indexed.granted removed⟩,
      .approve [])
  | .add added =>
    let fresh := freshFast indexed.granted added
    let edges := fresh ++ indexed.fleet.edges
    if fresh.any (enabledFast indexed.known) then
      closeFast indexed sinks edges fresh
    else
      (⟨⟨indexed.fleet.paths, edges⟩, indexed.known, insertFast indexed.granted fresh⟩,
        .approve [])

/-- Whether every one of the edges is in force. -/
def Indexed.holds (indexed : Indexed) (edges : List Edge) : Bool :=
  edges.all indexed.granted.contains

def advanceFast (sinks : List Node) (history : Indexed × List Decision) (change : Change) :
    Indexed × List Decision :=
  match history with
  | (indexed, decisions) =>
    match stepFast indexed sinks change with
    | (next, decision) => (next, decision :: decisions)

def runHistoryFast (sources sinks : List Node) (changes : List Change) : History :=
  let start : Indexed × List Decision :=
    (⟨initialFleet sources, Std.HashSet.ofList sources, ∅⟩, [])
  let (indexed, decisions) := changes.foldl (advanceFast sinks) start
  (indexed.fleet, decisions.reverse)

def Plan.runFast (plan : Plan) : History :=
  runHistoryFast plan.sources plan.sinks plan.changes

def Indexed.start (sources : List Node) : Indexed :=
  ⟨initialFleet sources, Std.HashSet.ofList sources, ∅⟩

/-- The decisions made when the changes arrive one at a time, each answered before the next
is known. -/
def followFast (sinks : List Node) : Indexed → List Change → List Decision
  | _, [] => []
  | indexed, change :: rest =>
    (stepFast indexed sinks change).2 :: followFast sinks (stepFast indexed sinks change).1 rest

end Piecemeal
