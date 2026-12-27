// Fixture-only trace file (compile_fail spec_owner_import_absolute.rs): it
// imports its owner module by a path that is not relative (`./` or `../`), so
// the derive refuses it (M15). Not a conformance oracle, not under specs/quint,
// in no model-check run.
module owner_import_absolute_trace {
  import wrapper_owner.* from "wrapper_owner"

  action start_trace = init
  action t_Solo(a: int): bool = Solo(a)

  def wrapper_projects(x: int): bool = n == x
}
