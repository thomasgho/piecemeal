import Piecemeal.Step

namespace Piecemeal

abbrev History := Fleet × List Decision

def advance (sinks : List Node) (history : History) (change : Change) : History :=
  let (next, decision) := step history.1 sinks change
  (next, decision :: history.2)

def runHistory (sources sinks : List Node) (changes : List Change) : History :=
  let start := (initialFleet sources, [])
  let (fleet, decisions) := changes.foldl (advance sinks) start
  (fleet, decisions.reverse)

def Plan.run (plan : Plan) : History :=
  runHistory plan.sources plan.sinks plan.changes

end Piecemeal
