import Piecemeal.Semantics

namespace Piecemeal

theorem transfer_preserves_exposure (before : Exposure) (source destination node : Node)
    (alreadyExposed : before node = true) :
    transfer before source destination node = true := by
  unfold transfer
  rw [alreadyExposed]
  rfl

theorem transfer_exposes_destination (before : Exposure) (source destination : Node)
    (sourceExposed : before source = true) :
    transfer before source destination destination = true := by
  unfold transfer
  rw [sourceExposed, beq_self_eq_true]
  exact Bool.or_true _

theorem transfer_leaves_other_nodes_unchanged (before : Exposure) (source destination node : Node)
    (other : node ≠ destination) :
    transfer before source destination node = before node := by
  have different : (node == destination) = false := beq_eq_false_iff_ne.mpr other
  unfold transfer
  rw [different]
  exact Bool.or_false _

end Piecemeal
