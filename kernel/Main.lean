import Worker.Protocol

def main (args : List String) : IO UInt32 := do
  match args with
  | ["--protocol"] =>
    IO.println Worker.protocol
    return 0
  | ["check"] =>
    let input ← (← IO.getStdin).getLine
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
