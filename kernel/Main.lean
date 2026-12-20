import Worker.Protocol

partial def readAll (input : IO.FS.Stream) (text : String := "") : IO String := do
  let next ← input.getLine
  if next.isEmpty then return text else readAll input (text ++ next)

def refuse (message : String) : IO UInt32 := do
  IO.eprintln message
  return 2

/-- One line without its newline. None at the end of the input and for a last line that was
cut short. -/
def readLine (input : IO.FS.Stream) : IO (Option String) := do
  let next ← input.getLine
  return if next.endsWith "\n" then some (next.takeWhile (· != '\n')).toString else none

/-- Answers each line as it arrives, so that whoever asks need not send the changes before
it again. -/
partial def follow (input output : IO.FS.Stream) (session : Worker.Session) : IO UInt32 := do
  let some text ← readLine input | return 0
  match session.answer text with
  | .ok (next, answer) =>
    output.putStr answer
    output.flush
    follow input output next
  | .error message => refuse message

def main (args : List String) : IO UInt32 := do
  match args with
  | ["--protocol"] =>
    IO.println Worker.protocol
    return 0
  | ["check"] =>
    match Worker.check (← readAll (← IO.getStdin)) with
    | .ok answer =>
      IO.print answer
      return 0
    | .error message => refuse message
  | ["follow"] =>
    let (input, output) := (← IO.getStdin, ← IO.getStdout)
    let some version ← readLine input | refuse "incomplete request"
    let some sources ← readLine input | refuse "incomplete request"
    let some sinks ← readLine input | refuse "incomplete request"
    match Worker.Session.start version sources sinks with
    | .ok (session, understood) =>
      output.putStr understood
      output.flush
      follow input output session
    | .error message => refuse message
  | _ => refuse "expected --protocol, check or follow"
