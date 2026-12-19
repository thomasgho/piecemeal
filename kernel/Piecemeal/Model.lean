namespace Piecemeal

abbrev Node := Nat
abbrev Edge := Node × Node
abbrev Exposure := Node → Bool

structure Trail where
  node : Node
  /-- Earlier nodes, nearest predecessor first. -/
  previous : List Node

def Trail.reversedNodes (path : Trail) : List Node :=
  path.node :: path.previous

abbrev Trails := List Trail

def exposed (paths : Trails) : Exposure :=
  fun node ↦ paths.any (fun path ↦ path.node == node)

structure Fleet where
  paths : Trails
  edges : List Edge

structure Change where
  add : List Edge
  remove : List Edge

structure Plan where
  sources : List Node
  sinks : List Node
  changes : List Change
  separate : ∀ node ∈ sinks, node ∉ sources

inductive Decision where
  | approve (newlyExposed : List Node)
  | reject (witness : List Node)

end Piecemeal
