// Fixture-only trace file (compile_fail spec_owner_import.rs): it declares the
// trace module but never imports the owner module, so the derive has no owner
// file to read the actions from.
module owner_import_trace {
  action start_trace = init

  def wrapper_projects(x: int): bool = true
}
