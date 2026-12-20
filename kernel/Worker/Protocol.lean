import Piecemeal.Fast

open Piecemeal

namespace Worker

def protocol := "piecemeal/1"

/-- A plan, and for some of its changes the decision recorded when they were first made. -/
structure Request where
  plan : Plan
  recorded : List (Option Decision)

/-- Names are compared byte for byte, so only characters with one encoding are accepted. -/
private def validName (name : String) : Bool :=
  !name.isEmpty && name.length ≤ 128 &&
    name.toList.all (fun char ↦ char.isAlphanum || "_-.:/".toList.contains char)

private def pairs : List Node → Except String (List Edge)
  | [] => pure []
  | [_] => throw "an edge needs two nodes"
  | first :: second :: rest => do return (first, second) :: (← pairs rest)

private def flat (edges : List Edge) : List Node :=
  edges.flatMap (fun edge ↦ [edge.1, edge.2])

private def line (kind : String) (names : List Node) : String :=
  " ".intercalate (kind :: names)

private def renderChange : Change → String
  | .add edges => line "add" (flat edges)
  | .remove edges => line "remove" (flat edges)

private def renderDecision : Decision → String
  | .approve nodes => line "approve" nodes
  | .reject nodes => line "reject" nodes

private def named (kind : String) (text : String) : Except String (List Node) :=
  match text.splitOn " " with
  | first :: names =>
    if first == kind && !names.isEmpty then pure names else throw s!"expected {kind}"
  | [] => throw s!"expected {kind}"

/-- Reads one line after the sinks: a change, or the decision recorded for the change
before it. Steps are kept newest first. -/
private def readStep (steps : List (Change × Option Decision)) (text : String) :
    Except String (List (Change × Option Decision)) :=
  match text.splitOn " ", steps with
  | "add" :: names@(_ :: _), _ => do return (.add (← pairs names), none) :: steps
  | "remove" :: names@(_ :: _), _ => do return (.remove (← pairs names), none) :: steps
  | "approve" :: nodes, (change, none) :: earlier =>
    pure ((change, some (.approve nodes)) :: earlier)
  | "reject" :: nodes@(_ :: _), (change, none) :: earlier =>
    pure ((change, some (.reject nodes)) :: earlier)
  | _, _ => throw s!"unexpected line: {text}"

private def names (step : Change × Option Decision) : List Node :=
  let changed := match step.1 with
    | .add edges | .remove edges => flat edges
  let decided := match step.2 with
    | some (.approve nodes) | some (.reject nodes) => nodes
    | none => []
  changed ++ decided

def parse (input : String) : Except String Request := do
  match input.splitOn "\n" with
  | version :: sources :: sinks :: rest =>
    unless version == protocol do throw "unsupported protocol"
    let sources ← named "sources" sources
    let sinks ← named "sinks" sinks
    unless rest.getLast? == some "" do throw "the request must end with a newline"
    let steps := (← rest.dropLast.foldlM readStep []).reverse
    if steps.isEmpty then throw "expected at least one step"
    unless (sources ++ sinks ++ steps.flatMap names).all validName do
      throw "invalid node name"
    unless distinct sources && distinct sinks do throw "duplicate source or sink"
    if separate : ∀ node ∈ sinks, node ∉ sources then
      return ⟨⟨sources, sinks, steps.map (·.1), separate⟩, steps.map (·.2)⟩
    else
      throw "sources and sinks overlap"
  | _ => throw "incomplete request"

/-- The request as the kernel understood it. `check` answers only a request that is
written exactly so, and the command compares the answer's copy with what it sent. -/
def render (request : Request) : String :=
  let steps := (request.plan.changes.zip request.recorded).flatMap fun (change, decision) ↦
    renderChange change :: (decision.map renderDecision).toList
  let head := [protocol, line "sources" request.plan.sources, line "sinks" request.plan.sinks]
  "\n".intercalate (head ++ steps) ++ "\n"

/-- The first recorded decision that differs from the one made now. -/
private def divergence :
    Nat → List (Option Decision) → List Decision → Option (Nat × Decision)
  | revision, recorded :: expected, decision :: decisions =>
    if recorded.all (· = decision) then divergence (revision + 1) expected decisions
    else some (revision, decision)
  | _, _, _ => none

def check (input : String) : Except String String := do
  let request ← parse input
  unless render request == input do throw "the request is not written as the kernel writes it"
  let (fleet, decisions) := request.plan.runFast
  let answer := match divergence 1 request.recorded decisions with
    | some (revision, decision) => [s!"diverged {revision} {renderDecision decision}"]
    | none =>
      let fresh := (request.recorded.zip decisions).filterMap fun (recorded, decision) ↦
        if recorded.isNone then some (renderDecision decision) else none
      fresh ++ [line "grants" (flat fleet.edges),
        line "exposed" (fleet.paths.reverse.map Trail.node)]
  return render request ++ "\n" ++ "\n".intercalate answer ++ "\n"

/-- A worker that is sent a plan's changes one at a time. It holds what the changes so far
have granted and exposed. -/
structure Session where
  sinks : List Node
  indexed : Indexed

/-- Starts a session from the first three lines of a request. The answer repeats them as
understood. -/
def Session.start (version sources sinks : String) : Except String (Session × String) := do
  unless version == protocol do throw "unsupported protocol"
  let sources ← named "sources" sources
  let sinks ← named "sinks" sinks
  unless (sources ++ sinks).all validName do throw "invalid node name"
  unless distinct sources && distinct sinks do throw "duplicate source or sink"
  unless sinks.all (!sources.contains ·) do throw "sources and sinks overlap"
  return (⟨sinks, .start sources⟩,
    "\n".intercalate [protocol, line "sources" sources, line "sinks" sinks] ++ "\n")

private def readChange (text : String) : Except String Change := do
  let change ← match text.splitOn " " with
    | "add" :: names@(_ :: _) => pure (Change.add (← pairs names))
    | "remove" :: names@(_ :: _) => pure (Change.remove (← pairs names))
    | _ => throw s!"unexpected line: {text}"
  unless (names (change, none)).all validName do throw "invalid node name"
  unless renderChange change == text do throw "the change is not written as the kernel writes it"
  return change

/-- Whether every one of the edges is in force, for a line that asks so. -/
private def readGranted (indexed : Indexed) (text : String) : Except String String := do
  let edges ← match text.splitOn " " with
    | "granted" :: names@(_ :: _) => pairs names
    | _ => throw s!"unexpected line: {text}"
  unless (flat edges).all validName do throw "invalid node name"
  unless line "granted" (flat edges) == text do
    throw "the question is not written as the kernel writes it"
  return text ++ "\n" ++ (if indexed.holds edges then "yes" else "no") ++ "\n"

/-- Answers one line. A change is decided by `stepFast`, as `followFast` decides it, and
answered with the change as understood and the decision. `state` is answered with the grants
in force and the exposed nodes, and `granted` with whether its edges are all in force, which
is when adding them would change nothing (`stepFast_holds`). -/
def Session.answer (session : Session) (text : String) : Except String (Session × String) := do
  if text == "state" then
    let fleet := session.indexed.fleet
    return (session, line "grants" (flat fleet.edges) ++ "\n" ++
      line "exposed" (fleet.paths.reverse.map Trail.node) ++ "\n")
  if text.startsWith "granted " then
    return (session, ← readGranted session.indexed text)
  let change ← readChange text
  -- The session is taken apart so that the kernel holds the only reference to what it
  -- updates, and updates it in place.
  let ⟨sinks, indexed⟩ := session
  let (next, decision) := stepFast indexed sinks change
  return (⟨sinks, next⟩, renderChange change ++ "\n" ++ renderDecision decision ++ "\n")

end Worker
