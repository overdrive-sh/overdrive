// Fixture-only trace file (compile_fail spec_owner_import_twice.rs): it imports
// its owner module twice, so the derive has no single owner file to read the
// actions from (M15). Not a conformance oracle, not under specs/quint, in no
// model-check run.
module owner_import_twice_trace {
  import wrapper_owner.* from "./wrapper_owner"
  import wrapper_owner.* from "./wrapper_owner"

  action start_trace = init
  action t_Solo(a: int): bool = Solo(a)

  def wrapper_projects(x: int): bool = n == x
}
