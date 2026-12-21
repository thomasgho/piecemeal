import Piecemeal.Fast

open Piecemeal

private def grant (edge : Edge) : Change := .add [edge]
private def revoke (edge : Edge) : Change := .remove [edge]

private def checkHistory (changes : List Change) : List Decision :=
  (runHistory ["s"] ["t"] changes).2

private def checkHistoryFast (changes : List Change) : List Decision :=
  followFast ["t"] (.start ["s"]) changes

#guard match checkHistory [grant ("s", "a"), revoke ("s", "a"), grant ("a", "t")] with
  | [.approve ["a"], .approve [], .reject ["s", "a", "t"]] => true
  | _ => false

#guard match checkHistory
    [grant ("a", "t"), grant ("s", "a"), revoke ("a", "t"), grant ("s", "a")] with
  | [.approve [], .reject ["s", "a", "t"], .approve [], .approve ["a"]] => true
  | _ => false

#guard match checkHistoryFast [grant ("s", "a"), revoke ("s", "a"), grant ("a", "t")] with
  | [.approve ["a"], .approve [], .reject ["s", "a", "t"]] => true
  | _ => false

#guard match checkHistoryFast
    [grant ("a", "t"), grant ("s", "a"), revoke ("a", "t"), grant ("s", "a")] with
  | [.approve [], .reject ["s", "a", "t"], .approve [], .approve ["a"]] => true
  | _ => false

-- With two sinks the route stops at the first one it reaches.
#guard match followFast ["t", "u"] (.start ["s"]) [.add [("s", "t"), ("t", "u")]] with
  | [.reject ["s", "t"]] => true
  | _ => false
