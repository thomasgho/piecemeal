import Piecemeal.Model

namespace Piecemeal

def enabled (paths : Trails) (edge : Edge) : Bool :=
  exposed paths edge.1 && !exposed paths edge.2

def extend (paths : Trails) (edge : Edge) : Trails :=
  let source := paths.find? (fun path ↦ path.node == edge.1)
  let previous := source.map Trail.reversedNodes
  ⟨edge.2, previous.getD []⟩ :: paths

theorem length_erase_lt {edges : List Edge} {edge : Edge} {chosen : Edge → Bool}
    (found : edges.find? chosen = some edge) : (edges.erase edge).length < edges.length := by
  have member := List.mem_of_find?_eq_some found
  rw [List.length_erase_of_mem member]
  have positive := List.length_pos_of_mem member
  omega

/-- Each iteration prepends one newly exposed node and retires its incoming edge. -/
def closure (paths : Trails) (edges : List Edge) : Trails :=
  match _found : edges.find? (enabled paths) with
  | none => paths
  | some edge => closure (extend paths edge) (edges.erase edge)
termination_by edges.length
decreasing_by exact length_erase_lt _found

end Piecemeal
