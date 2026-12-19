import Piecemeal.History
import Piecemeal.Proofs.Step

namespace Piecemeal

theorem changes_preserve_safety (history : History) (sinks : List Node) (changes : List Change)
    (safe : Safe history.1 sinks) :
    Safe (changes.foldl (advance sinks) history).1 sinks := by
  induction changes generalizing history with
  | nil => exact safe
  | cons change rest next =>
    let updated := advance sinks history change
    have stillSafe : Safe updated.1 sinks := step_preserves_safety history.1 sinks change safe
    exact next updated stillSafe

theorem history_safe (sources sinks : List Node) (changes : List Change)
    (separate : ∀ node ∈ sinks, node ∉ sources) :
    Safe (runHistory sources sinks changes).1 sinks := by
  let start : History := (initialFleet sources, [])
  have safe : Safe start.1 sinks := initial_safe sources sinks separate
  exact changes_preserve_safety start sinks changes safe

theorem Plan.run_safe (plan : Plan) : Safe plan.run.1 plan.sinks :=
  history_safe plan.sources plan.sinks plan.changes plan.separate

end Piecemeal
