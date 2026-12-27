// Fixture-only trace file (compile_fail spec_wrapper_body_multiline.rs): its
// wrapper is the call of `Solo` on its own parameter, but the body spans two
// lines, which the derives' lexical scanner refuses rather than guesses.
module wrapper_multiline_trace {
  import wrapper_owner.* from "./wrapper_owner"

  action start_trace = init
  action t_Solo(a: int): bool =
    Solo(a)

  def wrapper_projects(x: int): bool = n == x
}
