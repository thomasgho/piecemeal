import Lean.Data.Json.FromToJson.Basic
import Lean.Data.Json.Parser
import Lean.Data.Json.Printer
import Piecemeal.History

open Lean Piecemeal

namespace Worker

def protocol := "piecemeal/1"

private def parseChange (json : Json) : Except String Change := do
  let add ← json.getObjValAs? (List Edge) "add"
  let remove ← json.getObjValAs? (List Edge) "remove"
  unless (← json.getObj?).size == 2 do throw "unexpected change field"
  if add.isEmpty == remove.isEmpty then
    throw "expected exactly one nonempty edge list"
  return ⟨add, remove⟩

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
  unless sources.Nodup ∧ sinks.Nodup do throw "duplicate endpoint"
  let changes ← steps.mapM parseChange
  if separate : ∀ node ∈ sinks, node ∉ sources then
    return ⟨sources, sinks, changes, separate⟩
  else
    throw "sources and sinks overlap"

private def encodeDecision : Decision → Json
  | .approve nodes => Json.mkObj [("approve", toJson nodes)]
  | .reject path => Json.mkObj [("reject", toJson path)]

def check (line : String) : Except String Json := do
  let plan ← parsePlan line
  let decisions := plan.run.2.map encodeDecision
  return Json.mkObj [("protocol", toJson protocol), ("decisions", toJson decisions)]

end Worker
