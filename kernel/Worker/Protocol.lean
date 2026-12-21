import Piecemeal.Fast

open Piecemeal

namespace Worker

def protocol := "piecemeal/1"

/-- Names are compared byte for byte, so only characters with one encoding are accepted. -/
private def validName (name : String) : Bool :=
  !name.isEmpty && name.length ≤ 160 &&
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

/-- What the changes so far have granted and exposed. -/
structure Session where
  sinks : List Node
  indexed : Indexed

/-- Starts a session from its first three lines. The answer repeats them as understood. -/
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
  let (change, edges) ← match text.splitOn " " with
    | "add" :: names => do let edges ← pairs names; pure (Change.add edges, edges)
    | "remove" :: names@(_ :: _) => do let edges ← pairs names; pure (Change.remove edges, edges)
    | _ => throw s!"unexpected line: {text}"
  unless (flat edges).all validName do throw "invalid node name"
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
