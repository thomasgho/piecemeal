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
  obtain ⟨sink, previous, _, isSink, _, _, flow⟩ := rejected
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

theorem moves_trans {grants : Grants} {first middle last : Exposure}
    (earlier : Moves grants first middle) (later : Moves grants middle last) :
    Moves grants first last := by
  induction later with
  | stay => exact earlier
  | move edge live _ joined => exact .move edge live joined

theorem moves_mono {narrow wide : Grants} {before holds : Exposure}
    (included : ∀ edge, narrow edge → wide edge) (moves : Moves narrow before holds) :
    Moves wide before holds := by
  induction moves with
  | stay => exact .stay
  | move edge live _ widened => exact .move edge (included edge live) widened

theorem possible_narrower {grants : Grants} {holds : Exposure}
    (included : ∀ edge, grants edge → timeline.current edge)
    (possible : Possible sources (grants :: timeline) holds) :
    Possible sources timeline holds := by
  obtain ⟨before, earlier, moves⟩ := possible
  cases timeline with
  | nil =>
    have same : holds = before := by
      induction moves with
      | stay => rfl
      | move edge live _ _ => exact (included edge live).elim
    rw [same]
    exact earlier
  | cons current rest =>
    obtain ⟨start, origin, old⟩ := earlier
    exact ⟨start, origin, moves_trans old (moves_mono included moves)⟩

theorem narrowing_approved {change : Change} {decision : Decision}
    (included : ∀ edge, change.apply timeline.current edge → timeline.current edge)
    (secure : Secure sources sinks timeline)
    (explained : Explains sources sinks timeline change decision) :
    decision = .approve [] := by
  have shrinks : ∀ node, MayHold sources (change.apply timeline.current :: timeline) node →
      MayHold sources timeline node := by
    rintro node ⟨holds, possible, held⟩
    exact ⟨holds, possible_narrower included possible, held⟩
  cases decision with
  | reject witness =>
    obtain ⟨sink, previous, _, isSink, _, _, flow⟩ := explained
    exact (secure sink isSink (shrinks sink (flow_is_possible flow))).elim
  | approve new =>
    have empty : new = [] := by
      apply List.eq_nil_iff_forall_not_mem.mpr
      intro node member
      obtain ⟨after, notBefore⟩ := (explained.2 node).mp member
      exact notBefore (shrinks node after)
    rw [empty]

theorem removal_approved {edges : List Edge} {decision : Decision}
    (secure : Secure sources sinks timeline)
    (explained : Explains sources sinks timeline (.remove edges) decision) :
    decision = .approve [] :=
  narrowing_approved (change := .remove edges) (fun _ granted ↦ And.left granted) secure explained

end Piecemeal
