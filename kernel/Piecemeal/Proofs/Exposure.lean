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

end Piecemeal
