import Piecemeal.History
import Piecemeal.Grow

namespace Piecemeal

structure Indexed where
  fleet : Fleet
  /-- The trail of each exposed node, as `fleet.paths` has it. -/
  trails : Std.HashMap Node Trail
  /-- Mirrors `fleet.edges`. -/
  granted : Std.HashSet Edge
  /-- The edges of `fleet.edges` that leave each node, with their places. -/
  leaving : Std.HashMap Node Placed
  /-- The place the next edge gets. -/
  next : Nat

def distinct (nodes : List Node) : Bool :=
  (Std.HashSet.ofList nodes).size == nodes.length

/-- The edges that are not granted, each once. -/
def freshFast (granted seen : Std.HashSet Edge) : List Edge → List Edge
  | [] => []
  | edge :: rest =>
    if granted.contains edge || seen.contains edge then freshFast granted seen rest
    else edge :: freshFast granted (seen.insert edge) rest

def eraseFast (granted : Std.HashSet Edge) (edges : List Edge) : Std.HashSet Edge :=
  edges.foldl (fun kept edge ↦ kept.erase edge) granted

def insertFast (granted : Std.HashSet Edge) (edges : List Edge) : Std.HashSet Edge :=
  edges.foldl (fun kept edge ↦ kept.insert edge) granted

def insertTrails (trails : Std.HashMap Node Trail) (new : Trails) : Std.HashMap Node Trail :=
  new.foldr (fun trail trails ↦ trails.insert trail.node trail) trails

/-- The trails that new edges add. Only they can enable anything in a fleet that is closed.
What they leave is looked up beside the fleet's own index and not entered there, so that a
change that is rejected has nothing to undo. -/
def growFresh (indexed : Indexed) (fresh : Placed) (next : Nat) : Trails :=
  let late := enter ∅ fresh
  grow (fun node ↦ late.getD node [] ++ indexed.leaving.getD node [])
    (fun node ↦ indexed.trails[node]?) next ∅ []
    (queue ∅ (fresh.filter (fun edge ↦ indexed.trails.contains edge.2.1)))

/-- A removal exposes nothing. An addition costs its own edges and what it exposes: the
exposed nodes and the edges in force are not read. -/
def stepFast (indexed : Indexed) (sinks : List Node) : Change → Indexed × Decision
  | .remove removed =>
    let gone := Std.HashSet.ofList removed
    ({ indexed with
        fleet := ⟨indexed.fleet.paths, indexed.fleet.edges.filter (!gone.contains ·)⟩
        granted := eraseFast indexed.granted removed
        leaving := forget indexed.leaving gone removed }, .approve [])
  | .add added =>
    let fresh := freshFast indexed.granted ∅ added
    let (placed, next) := number indexed.next fresh
    let new := growFresh indexed placed next
    match findSink new sinks with
    | some path => (indexed, .reject path.reversedNodes.reverse)
    | none =>
      (⟨⟨new ++ indexed.fleet.paths, fresh ++ indexed.fleet.edges⟩,
          insertTrails indexed.trails new, insertFast indexed.granted fresh,
          enter indexed.leaving placed, next⟩,
        .approve (new.reverse.map Trail.node))

/-- Whether every one of the edges is in force. -/
def Indexed.holds (indexed : Indexed) (edges : List Edge) : Bool :=
  edges.all indexed.granted.contains

def advanceFast (sinks : List Node) (history : Indexed × List Decision) (change : Change) :
    Indexed × List Decision :=
  match history with
  | (indexed, decisions) =>
    match stepFast indexed sinks change with
    | (next, decision) => (next, decision :: decisions)

def Indexed.start (sources : List Node) : Indexed :=
  let fleet := initialFleet sources
  ⟨fleet, insertTrails ∅ fleet.paths, ∅, ∅, 0⟩

def runHistoryFast (sources sinks : List Node) (changes : List Change) : History :=
  let (indexed, decisions) := changes.foldl (advanceFast sinks) (.start sources, [])
  (indexed.fleet, decisions.reverse)

def Plan.runFast (plan : Plan) : History :=
  runHistoryFast plan.sources plan.sinks plan.changes

/-- What a session holds after some changes. -/
def Indexed.after (sinks : List Node) (indexed : Indexed) (changes : List Change) : Indexed :=
  changes.foldl (fun indexed change ↦ (stepFast indexed sinks change).1) indexed

/-- The decisions made when the changes arrive one at a time, each answered before the next
is known. -/
def followFast (sinks : List Node) : Indexed → List Change → List Decision
  | _, [] => []
  | indexed, change :: rest =>
    (stepFast indexed sinks change).2 :: followFast sinks (stepFast indexed sinks change).1 rest

end Piecemeal
