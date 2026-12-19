import Lean.Data.Json.FromToJson.Basic
import Lean.Data.Json.Parser
import Lean.Data.Json.Printer
import Piecemeal.Fast

open Lean Piecemeal

namespace Worker

def protocol := "piecemeal/1"

/-- Names are compared byte for byte, so only characters with one encoding are accepted. -/
private def validName (name : String) : Bool :=
  !name.isEmpty && name.length ≤ 128 &&
    name.toList.all (fun char ↦ char.isAlphanum || "_-.:/".toList.contains char)

private def names : Change → List Node
  | .add edges | .remove edges => edges.flatMap (fun edge ↦ [edge.1, edge.2])

private def parseChange (json : Json) : Except String Change := do
  unless (← json.getObj?).size == 1 do throw "expected exactly one of add and remove"
  let (change, edges) ← match json.getObjVal? "add" with
    | .ok edges => pure (Change.add, edges)
    | .error _ => pure (Change.remove, ← json.getObjVal? "remove")
  let edges : List Edge ← fromJson? edges
  if edges.isEmpty then throw "expected at least one edge"
  return change edges

def parsePlan (line : String) : Except String Plan := do
  let request ← Json.parse line
  let version ← request.getObjValAs? String "protocol"
  unless version == protocol do throw "unsupported protocol"
  let sources ← request.getObjValAs? (List Node) "sources"
  let sinks ← request.getObjValAs? (List Node) "sinks"
  let steps ← request.getObjValAs? (List Json) "steps"
  unless (← request.getObj?).size == 4 do throw "unexpected request field"
  if sources.isEmpty || sinks.isEmpty || steps.isEmpty then
    throw "sources, sinks and steps must all be nonempty"
  unless distinct sources && distinct sinks do throw "duplicate endpoint"
  let changes ← steps.mapM parseChange
  unless (sources ++ sinks ++ changes.flatMap names).all validName do throw "invalid node name"
  if separate : ∀ node ∈ sinks, node ∉ sources then
    return ⟨sources, sinks, changes, separate⟩
  else
    throw "sources and sinks overlap"

private def encodeDecision : Decision → Json
  | .approve nodes => Json.mkObj [("approve", toJson nodes)]
  | .reject path => Json.mkObj [("reject", toJson path)]

def check (line : String) : Except String Json := do
  let plan ← parsePlan line
  let (fleet, decisions) := plan.runFast
  return Json.mkObj [
    ("protocol", toJson protocol),
    ("decisions", toJson (decisions.map encodeDecision)),
    ("grants", toJson fleet.edges),
    ("exposed", toJson (fleet.paths.reverse.map Trail.node))]

end Worker
