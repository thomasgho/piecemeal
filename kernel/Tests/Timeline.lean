import Piecemeal.Proofs.History
import Piecemeal.Proofs.Justified
import Piecemeal.Proofs.Distinct
import Piecemeal.Proofs.Fast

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

-- An approval that leaves out a newly exposed node explains nothing.
example : ¬ Explains ["s"] ["t"] [] (.add [("s", "a")]) (.approve []) := by
  rintro ⟨_, listed⟩
  have after : MayHold ["s"] [(Change.add [("s", "a")]).apply (Timeline.current [])] "a" :=
    ⟨_, ⟨_, rfl, .move ("s", "a") (.inr (List.mem_singleton.mpr rfl)) .stay⟩, by decide⟩
  have before : ¬ MayHold ["s"] [] "a" := by
    rintro ⟨holds, possible, held⟩
    rw [possible] at held
    exact absurd held (by decide)
  exact absurd ((listed "a").mpr ⟨after, before⟩) List.not_mem_nil

-- A rejection must show a route. A node nothing reaches is no route.
example : ¬ Explains ["s"] ["t"] [] (.add [("a", "t")]) (.reject ["a", "t"]) := by
  rintro ⟨sink, previous, shown, _, _, _, flow⟩
  have nodes : [sink] ++ previous = ["t", "a"] := by
    have reversed := congrArg List.reverse shown
    rw [List.reverse_reverse] at reversed
    exact reversed.symm
  injection nodes with sameSink rest
  subst sameSink rest
  cases flow with
  | wait flow => cases flow
  | hop _ flow =>
    cases flow with
    | wait flow =>
      cases flow with
      | source isSource => exact absurd isSource (by decide)

-- A route must stop at the first sink it reaches.
example :
    ¬ Explains ["s"] ["t", "u"] [] (.add [("s", "t"), ("t", "u")])
      (.reject ["s", "t", "u"]) := by
  rintro ⟨sink, previous, shown, _, _, apart, _⟩
  have nodes : [sink] ++ previous = ["u", "t", "s"] := by
    have reversed := congrArg List.reverse shown
    rw [List.reverse_reverse] at reversed
    exact reversed.symm
  injection nodes with sameSink rest
  subst sameSink rest
  exact apart "t" (by decide) (by decide)

-- Restated so that weakening the headline claim breaks the build.
example (plan : Plan) : Justified plan.sources plan.sinks [] plan.changes plan.run.2 :=
  plan.run_justified

example (plan : Plan) :
    (∀ edge, edge ∈ plan.run.1.edges ↔
        (Timeline.replay [] plan.changes plan.run.2).current edge) ∧
      ∀ node, exposed plan.run.1.paths node = true ↔
        MayHold plan.sources (Timeline.replay [] plan.changes plan.run.2) node :=
  plan.run_state

example {sources sinks : List Node} {timeline : Timeline} {changes : List Change}
    {left right : List Decision}
    (one : Justified sources sinks timeline changes left)
    (other : Justified sources sinks timeline changes right) :
    left.map Decision.rejects = right.map Decision.rejects :=
  justified_verdicts one other

example {sources sinks : List Node} {timeline : Timeline} {changes : List Change}
    {decisions : List Decision}
    (justified : Justified sources sinks timeline changes decisions) :
    decisions.length = changes.length :=
  justified_length justified

-- The worker decides and holds what the proofs are about.
example (plan : Plan) :
    (((Indexed.start plan.sources).after plan.sinks plan.changes).fleet,
      followFast plan.sinks (Indexed.start plan.sources) plan.changes) = plan.run :=
  plan.followFast_run

-- The grants and the exposed nodes are printed without repeats.
example (plan : Plan) :
    let fleet := ((Indexed.start plan.sources).after plan.sinks plan.changes).fleet
    fleet.edges.Nodup ∧
      (distinct plan.sources = true → (fleet.paths.reverse.map Trail.node).Nodup) :=
  plan.after_distinct

example {sources : List Node} {timeline : Timeline} {node : Node} :
    MayHold sources timeline node ↔ ∃ previous, Flow sources timeline node previous :=
  mayHold_iff_flow

example {sources sinks : List Node} {timeline : Timeline} {edges : List Edge}
    {decision : Decision} (secure : Secure sources sinks timeline)
    (explained : Explains sources sinks timeline (.remove edges) decision) :
    decision = .approve [] :=
  removal_approved secure explained

example (sources sinks : List Node) (first second : List Change) :
    (runHistory sources sinks (first ++ second)).2.take first.length =
      (runHistory sources sinks first).2 :=
  runHistory_prefix sources sinks first second

example {sources : List Node} {timeline : Timeline} {node : Node} {previous : List Node}
    (flow : Flow sources timeline node previous) :
    ∃ source ∈ sources, (node :: previous).getLast? = some source :=
  flow_starts_at_source flow
