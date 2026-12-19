import Piecemeal.Model

namespace Piecemeal

def transfer (before : Exposure) (source destination : Node) : Exposure :=
  fun node ↦ before node || (node == destination && before source)

inductive Reachable (seeds : Exposure) (edges : List Edge) : Node → Prop where
  | seed {node} : seeds node = true → Reachable seeds edges node
  | follow {edge : Edge} :
      edge ∈ edges → Reachable seeds edges edge.1 → Reachable seeds edges edge.2

def ClosedUnder (edges : List Edge) (property : Node → Prop) : Prop :=
  ∀ edge ∈ edges, property edge.1 → property edge.2

def Safe (fleet : Fleet) (sinks : List Node) : Prop :=
  ∀ node ∈ sinks, exposed fleet.paths node ≠ true

end Piecemeal
