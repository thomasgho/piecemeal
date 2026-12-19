import Worker.Protocol

private def answer (line : String) : Option String :=
  (Worker.check line).toOption.map (·.compress)

-- The proofs are about `Plan.runFast`. This checks that the worker reports what it returns.
#guard answer "{\"protocol\":\"piecemeal/1\",\"sources\":[\"s\"],\"sinks\":[\"t\",\"u\"],\
  \"steps\":[{\"add\":[[\"s\",\"a\"]]},{\"add\":[[\"a\",\"t\"],[\"t\",\"u\"]]}]}" ==
  some "{\"decisions\":[{\"approve\":[\"a\"]},{\"reject\":[\"s\",\"a\",\"t\"]}],\
  \"exposed\":[\"s\",\"a\"],\"grants\":[[\"s\",\"a\"]],\"protocol\":\"piecemeal/1\"}"
