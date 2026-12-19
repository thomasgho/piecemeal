import Piecemeal.Proofs.Witness

namespace Piecemeal

variable {sources sinks : List Node} {timeline : Timeline}

theorem justified_secure {changes : List Change} {decisions : List Decision}
    (justified : Justified sources sinks timeline changes decisions) :
    Secure sources sinks timeline := by
  cases changes with
  | nil =>
    cases decisions with
    | nil => exact justified
    | cons _ _ => exact justified.elim
  | cons _ _ =>
    cases decisions with
    | nil => exact justified.elim
    | cons _ _ => exact justified.1

theorem justified_length {changes : List Change} {decisions : List Decision}
    (justified : Justified sources sinks timeline changes decisions) :
    decisions.length = changes.length := by
  induction changes generalizing timeline decisions with
  | nil =>
    cases decisions with
    | nil => rfl
    | cons _ _ => exact justified.elim
  | cons change rest next =>
    cases decisions with
    | nil => exact justified.elim
    | cons decision later => exact congrArg (· + 1) (next justified.2.2)

theorem approval_excludes_rejection {change : Change} {new witness : List Node}
    {changes : List Change} {decisions : List Decision}
    (approved : Justified sources sinks (timeline.record change (.approve new)) changes decisions)
    (rejected : Explains sources sinks timeline change (.reject witness)) : False := by
  obtain ⟨sink, previous, _, isSink, _, flow⟩ := rejected
  exact justified_secure approved sink isSink (flow_is_possible flow)

theorem justified_verdicts {changes : List Change} {left right : List Decision}
    (one : Justified sources sinks timeline changes left)
    (other : Justified sources sinks timeline changes right) :
    left.map Decision.rejects = right.map Decision.rejects := by
  induction changes generalizing timeline left right with
  | nil =>
    cases left with
    | cons _ _ => exact one.elim
    | nil =>
      cases right with
      | cons _ _ => exact other.elim
      | nil => rfl
  | cons change rest next =>
    cases left with
    | nil => exact one.elim
    | cons mine later =>
      cases right with
      | nil => exact other.elim
      | cons theirs remaining =>
        obtain ⟨_, explained, onward⟩ := one
        obtain ⟨_, explains, further⟩ := other
        cases mine with
        | approve new =>
          cases theirs with
          | approve _ => exact congrArg (false :: ·) (next onward further)
          | reject witness => exact (approval_excludes_rejection onward explains).elim
        | reject witness =>
          cases theirs with
          | reject _ => exact congrArg (true :: ·) (next onward further)
          | approve new => exact (approval_excludes_rejection further explained).elim

end Piecemeal
