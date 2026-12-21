import Worker.Protocol

private def answers (session : Worker.Session) : List String → Option (List String)
  | [] => some []
  | text :: rest => do
    let (next, answer) ← (session.answer text).toOption
    return answer :: (← answers next rest)

private def started := Worker.Session.start "piecemeal/1" "sources s" "sinks t u"

-- A rejected change leaves the state as it was.
#guard started.toOption.map (·.2) == some "piecemeal/1\nsources s\nsinks t u\n"
#guard (started.toOption.bind fun (session, _) ↦
    answers session ["add s a", "add a t t u", "state", "remove s a", "add a b"]) == some
  ["add s a\napprove a\n", "add a t t u\nreject s a t\n", "grants s a\nexposed s a\n",
    "remove s a\napprove\n", "add a b\napprove b\n"]

#guard (started.toOption.bind fun (session, _) ↦
    answers session ["add s a a b", "granted s a", "granted a b s a", "granted s a b a",
      "remove s a", "granted s a"]) == some
  ["add s a a b\napprove a b\n", "granted s a\nyes\n", "granted a b s a\nyes\n",
    "granted s a b a\nno\n", "remove s a\napprove\n", "granted s a\nno\n"]
#guard (started.toOption.bind fun (session, _) ↦ answers session ["granted s"]).isNone
#guard (started.toOption.bind fun (session, _) ↦ answers session ["granted s  a"]).isNone

#guard (Worker.Session.start "piecemeal/0" "sources s" "sinks t").toOption.isNone
#guard (Worker.Session.start "piecemeal/1" "sources s" "sinks s").toOption.isNone
#guard (Worker.Session.start "piecemeal/1" "sources s s" "sinks t").toOption.isNone
#guard (Worker.Session.start "piecemeal/1" "sources" "sinks t").toOption.isNone
#guard (started.toOption.bind fun (session, _) ↦ answers session ["add s"]).isNone
#guard (started.toOption.bind fun (session, _) ↦ answers session ["add s  a"]).isNone
#guard (started.toOption.bind fun (session, _) ↦ answers session ["add s a "]).isNone
#guard (started.toOption.bind fun (session, _) ↦ answers session ["grant s a"]).isNone
#guard (started.toOption.bind fun (session, _) ↦ answers session ["approve a"]).isNone
#guard (started.toOption.bind fun (session, _) ↦ answers session [""]).isNone
