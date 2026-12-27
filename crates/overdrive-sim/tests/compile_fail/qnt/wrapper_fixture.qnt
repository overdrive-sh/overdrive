// Fixture-only input to the derives' lexical scanner (compile_fail
// spec_wrapper_arity.rs and spec_wrapper_body.rs). It is not a conformance
// oracle, belongs to no model-check run, and is not under specs/quint: it
// exists because the real specs' wrappers are all correct, so a wrapper with
// the wrong arity or body has no real-spec producer.
module wrapper_owner {
  var n: int

  action init = n' = 0
  action Solo(a: int): bool = n' = a
  action Pair(a: int, b: int): bool = n' = a + b
}

module wrapper_trace {
  import wrapper_owner.*

  action start_trace = init
  // wrong body: not the call of `Solo` on its own parameter
  action t_Solo(a: int): bool = Solo(a + 1)
  // wrong arity: one parameter where `Pair` declares two
  action t_Pair(a: int): bool = Pair(a, 0)

  def wrapper_projects(x: int): bool = n == x
}
