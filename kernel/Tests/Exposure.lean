import Piecemeal.Semantics

open Piecemeal

private def writer : Node := 0
private def store : Node := 1
private def reader : Node := 2

private def initial : Exposure := fun node ↦ node == writer
private def afterWrite := transfer initial writer store
private def afterRead := transfer initial store reader

private def readAfterWrite := transfer afterWrite store reader
private def writeAfterRead := transfer afterRead writer store

#guard readAfterWrite reader
#guard !writeAfterRead reader
#guard afterWrite writer
#guard !afterRead store
