// Fixture-only trace file for the derives' lexical scanner (compile_fail
// spec_wrapper_arity.rs and spec_wrapper_body.rs): the shape of a real trace
// file, importing its owner (`wrapper_owner.qnt`) by relative path. Not a
// conformance oracle, not under specs/quint, in no model-check run.
module wrapper_trace {
  import wrapper_owner.* from "./wrapper_owner"

  action start_trace = init
  // wrong body: not the call of `Solo` on its own parameter
  action t_Solo(a: int): bool = Solo(a + 1)
  // wrong arity: one parameter where `Pair` declares two
  action t_Pair(a: int): bool = Pair(a, 0)

  def wrapper_projects(x: int): bool = n == x
}
