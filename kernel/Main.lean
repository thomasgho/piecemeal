import Worker.Protocol

def main (args : List String) : IO UInt32 := do
  match args with
  | ["--protocol"] =>
    IO.println Worker.protocol
    return 0
  | ["check"] =>
    let stdin ← IO.getStdin
    let input ← stdin.getLine
    unless (← stdin.getLine).isEmpty do
      IO.eprintln "expected a single line"
      return 2
    match Worker.check input with
    | .ok result =>
      IO.println result.compress
      return 0
    | .error message =>
      IO.eprintln message
      return 2
  | _ =>
    IO.eprintln "expected --protocol or check"
    return 2
