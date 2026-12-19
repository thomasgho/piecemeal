import Piecemeal.Proofs.History

open Piecemeal

/-! Node 0 is the source and node 2 the sink. Timelines list the newest revision first. -/

private def only (edges : List Edge) : Grants := fun edge ↦ edge ∈ edges

-- Grant 0→1, remove it, then grant 1→2. Node 1 keeps what it learned.
private theorem retained : Flow [0] [only [(1, 2)], only [], only [(0, 1)]] 2 [1, 0] :=
  .hop (List.mem_singleton.mpr rfl)
    (.wait (.wait (.hop (List.mem_singleton.mpr rfl) (.wait (.source (by decide))))))

example : MayHold [0] [only [(1, 2)], only [], only [(0, 1)]] 2 := flow_is_possible retained

-- Grant 1→2, remove it, then grant 0→1. The union of past grants would invent this flow.
example : ¬ Flow [0] [only [(0, 1)], only [], only [(1, 2)]] 2 [1, 0] := by
  intro flow
  cases flow with
  | hop live _ => simp [only] at live
  | wait flow =>
    cases flow with
    | hop live _ => simp [only] at live
    | wait flow =>
      cases flow with
      | wait flow => cases flow
      | hop _ flow =>
        cases flow with
        | wait flow => cases flow
        | hop live _ => simp [only] at live

-- One change grants 1→2 and 0→1. Both hops happen within the same revision.
example : Flow [0] [only [(1, 2), (0, 1)]] 2 [1, 0] :=
  .hop (List.mem_cons_self) (.hop (List.mem_cons_of_mem _ List.mem_cons_self)
    (.wait (.source (by decide))))

-- A transcript needs exactly one decision per change.
example : ¬ Justified [0] [2] [] [] [.approve []] := id
example : ¬ Justified [0] [2] [] [⟨[(0, 1)], []⟩] [] := id

-- An approval must take effect: after granting 0→2 the sink could hold the secret.
example : ¬ Justified [0] [2] [] [⟨[(0, 2)], []⟩] [.approve [2]] := by
  rintro ⟨_, _, secure⟩
  have leak : MayHold [0] [Change.apply ⟨[(0, 2)], []⟩ (Timeline.current [])] 2 :=
    ⟨_, ⟨_, rfl, .move (0, 2) (.inr (List.mem_singleton.mpr rfl)) .stay⟩, rfl⟩
  exact secure 2 (List.mem_singleton.mpr rfl) leak

-- The headline claim, restated so that weakening it breaks the build.
example (plan : Plan) : Justified plan.sources plan.sinks [] plan.changes plan.run.2 :=
  plan.run_justified
