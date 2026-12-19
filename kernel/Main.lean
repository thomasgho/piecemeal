import Worker.Protocol

partial def readAll (input : IO.FS.Stream) (text : String := "") : IO String := do
  let next ← input.getLine
  if next.isEmpty then return text else readAll input (text ++ next)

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
    | .error message =>
      IO.eprintln message
      return 2
  | _ =>
    IO.eprintln "expected --protocol or check"
    return 2
