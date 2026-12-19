import Piecemeal.History

open Piecemeal

private def grant (edge : Edge) : Change := ⟨[edge], []⟩
private def revoke (edge : Edge) : Change := ⟨[], [edge]⟩

private def checkHistory (changes : List Change) : List Decision :=
  (runHistory [0] [2] changes).2

#guard match checkHistory [grant (0, 1), revoke (0, 1), grant (1, 2)] with
  | [.approve [1], .approve [], .reject [0, 1, 2]] => true
  | _ => false

#guard match checkHistory [grant (1, 2), grant (0, 1), revoke (1, 2), grant (0, 1)] with
  | [.approve [], .reject [0, 1, 2], .approve [], .approve [1]] => true
  | _ => false
