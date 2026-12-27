// Fixture-only owner module for the derives' lexical scanner (compile_fail
// spec_wrapper_arity.rs, spec_wrapper_body.rs and spec_wrapper_body_multiline.rs).
// It is not a conformance oracle, belongs to no model-check run, and is not
// under specs/quint: the real specs' wrappers are all correct, so a wrapper
// with the wrong arity or body has no real-spec producer. The trace files in
// this directory import it by the relative path the derive resolves.
module wrapper_owner {
  var n: int

  action init = n' = 0
  action Solo(a: int): bool = n' = a
  action Pair(a: int, b: int): bool = n' = a + b
}
