import Worker.Protocol

private def request := "piecemeal/1
sources s
sinks t u
add s a
approve a
add a t t u
"

-- The answer repeats the request as understood, then decides the step with no recorded
-- decision. The proofs are about `Plan.runFast`; this checks what the worker makes of it.
#guard (Worker.check request).toOption == some (request ++ "
reject s a t
grants s a
exposed s a
")

#guard (Worker.check (request.replace "approve a" "approve")).toOption == some
  (request.replace "approve a" "approve" ++ "
diverged 1 approve a
")

#guard (Worker.check (request.replace "add a t t u" "add a t t")).toOption.isNone
#guard (Worker.check (request.replace "sinks t u" "sinks t s")).toOption.isNone
#guard (Worker.check (request ++ "approve\napprove\n")).toOption.isNone
#guard (Worker.check (request.replace "approve a" "reject")).toOption.isNone
