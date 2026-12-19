import Piecemeal.Model

namespace Piecemeal

def transfer (before : Exposure) (source destination : Node) : Exposure :=
  fun node ↦ before node || (node == destination && before source)

inductive Reachable (seeds : Exposure) (edges : List Edge) : Node → Prop where
  | seed {node} : seeds node = true → Reachable seeds edges node
  | follow {edge : Edge} :
      edge ∈ edges → Reachable seeds edges edge.1 → Reachable seeds edges edge.2

def ClosedUnder (edges : List Edge) (property : Node → Prop) : Prop :=
  ∀ edge ∈ edges, property edge.1 → property edge.2

abbrev Grants := Edge → Prop

/-- Newest first. -/
abbrev Timeline := List Grants

def Timeline.current : Timeline → Grants
  | [] => fun _ ↦ False
  | grants :: _ => grants

def Change.apply : Change → Grants → Grants
  | .add edges, before => fun edge ↦ before edge ∨ edge ∈ edges
  | .remove edges, before => fun edge ↦ before edge ∧ edge ∉ edges

def Decision.rejects : Decision → Bool
  | .approve _ => false
  | .reject _ => true

def Timeline.record (timeline : Timeline) (change : Change) : Decision → Timeline
  | .approve _ => change.apply timeline.current :: timeline
  | .reject _ => timeline.current :: timeline

def Timeline.replay (timeline : Timeline) : List Change → List Decision → Timeline
  | change :: changes, decision :: decisions =>
      (timeline.record change decision).replay changes decisions
  | _, _ => timeline

inductive Moves (grants : Grants) (before : Exposure) : Exposure → Prop where
  | stay : Moves grants before before
  | move {holds : Exposure} (edge : Edge) :
      grants edge → Moves grants before holds →
      Moves grants before (transfer holds edge.1 edge.2)

def Possible (sources : List Node) : Timeline → Exposure → Prop
  | [], holds => holds = fun node ↦ sources.contains node
  | grants :: timeline, holds =>
      ∃ before, Possible sources timeline before ∧ Moves grants before holds

def MayHold (sources : List Node) (timeline : Timeline) (node : Node) : Prop :=
  ∃ holds, Possible sources timeline holds ∧ holds node = true

def Secure (sources sinks : List Node) (timeline : Timeline) : Prop :=
  ∀ sink ∈ sinks, ¬ MayHold sources timeline sink

/-- `previous` lists the nearest predecessor first. No hop uses an older revision than the
hop before it. The route need not be the shortest. -/
inductive Flow (sources : List Node) : Timeline → Node → List Node → Prop where
  | source {node : Node} : node ∈ sources → Flow sources [] node []
  | wait {timeline : Timeline} {grants : Grants} {node : Node} {previous : List Node} :
      Flow sources timeline node previous → Flow sources (grants :: timeline) node previous
  | hop {timeline : Timeline} {grants : Grants} {node target : Node} {previous : List Node} :
      grants (node, target) → Flow sources (grants :: timeline) node previous →
      Flow sources (grants :: timeline) target (node :: previous)

/-- The order of an approval's list and the choice among routes are left open. -/
def Explains (sources sinks : List Node) (timeline : Timeline) (change : Change) :
    Decision → Prop
  | .approve new => new.Nodup ∧ ∀ node, node ∈ new ↔
      MayHold sources (change.apply timeline.current :: timeline) node ∧
        ¬ MayHold sources timeline node
  | .reject witness => ∃ sink previous, witness = (sink :: previous).reverse ∧ sink ∈ sinks ∧
      (sink :: previous).Nodup ∧
      Flow sources (change.apply timeline.current :: timeline) sink previous

def Justified (sources sinks : List Node) (timeline : Timeline) :
    List Change → List Decision → Prop
  | [], [] => Secure sources sinks timeline
  | change :: changes, decision :: decisions =>
      Secure sources sinks timeline ∧ Explains sources sinks timeline change decision ∧
        Justified sources sinks (timeline.record change decision) changes decisions
  | _, _ => False

end Piecemeal
