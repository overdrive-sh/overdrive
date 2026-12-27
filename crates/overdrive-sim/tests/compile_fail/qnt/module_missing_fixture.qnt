// Fixture-only trace file (compile_fail spec_module_missing.rs): it imports
// `absent_owner` from the fixture owner file `wrapper_owner.qnt`, which declares
// no module of that name, so the derive finds no owner module to read the
// actions from. Not a conformance oracle, not under specs/quint, in no
// model-check run.
module module_missing_trace {
  import absent_owner.* from "./wrapper_owner"

  action start_trace = init

  def wrapper_projects(x: int): bool = true
}
