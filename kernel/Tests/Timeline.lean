import Piecemeal.Proofs.History

open Piecemeal

private def only (edges : List Edge) : Grants := fun edge ↦ edge ∈ edges

private theorem retained :
    Flow ["s"] [only [("a", "t")], only [], only [("s", "a")]] "t" ["a", "s"] :=
  .hop (List.mem_singleton.mpr rfl)
    (.wait (.wait (.hop (List.mem_singleton.mpr rfl) (.wait (.source (by decide))))))

example : MayHold ["s"] [only [("a", "t")], only [], only [("s", "a")]] "t" :=
  flow_is_possible retained

-- The union of past grants would invent this flow.
example : ¬ Flow ["s"] [only [("s", "a")], only [], only [("a", "t")]] "t" ["a", "s"] := by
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

-- Both hops happen within one revision.
example : Flow ["s"] [only [("a", "t"), ("s", "a")]] "t" ["a", "s"] :=
  .hop (List.mem_cons_self) (.hop (List.mem_cons_of_mem _ List.mem_cons_self)
    (.wait (.source (by decide))))

example : ¬ Justified ["s"] ["t"] [] [] [.approve []] := id
example : ¬ Justified ["s"] ["t"] [] [.add [("s", "a")]] [] := id

example : ¬ Justified ["s"] ["t"] [] [.add [("s", "t")]] [.approve ["t"]] := by
  rintro ⟨_, _, secure⟩
  have leak : MayHold ["s"] [(Change.add [("s", "t")]).apply (Timeline.current [])] "t" :=
    ⟨_, ⟨_, rfl, .move ("s", "t") (.inr (List.mem_singleton.mpr rfl)) .stay⟩, by decide⟩
  exact secure "t" (List.mem_singleton.mpr rfl) leak

-- Restated so that weakening the headline claim breaks the build.
example (plan : Plan) : Justified plan.sources plan.sinks [] plan.changes plan.run.2 :=
  plan.run_justified

example (plan : Plan) :
    (∀ edge, edge ∈ plan.run.1.edges ↔
        (Timeline.replay [] plan.changes plan.run.2).current edge) ∧
      ∀ node, exposed plan.run.1.paths node = true ↔
        MayHold plan.sources (Timeline.replay [] plan.changes plan.run.2) node :=
  plan.run_state
