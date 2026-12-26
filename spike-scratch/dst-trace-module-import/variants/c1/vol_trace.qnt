// C1: named instance (as nv), exported by alias.
module vol_trace {
  import node_volume(OFF = Set(), REC = true, OPS = Set("stop", "restart", "shutdown", "storeAbsent", "poolFull"), NA = 6, FB = 4, LIMIT = 6, DVMAX = 2, BOOTBOUND = true, TIMEFREE = false) as nv from "../../../../specs/quint/node-local-volume/node_volume"
  export nv.*
  import nv.*
  action trace_start = nv::init
  def vol_projects(active: bool, held: bool): bool = nv::st.active == active and (nv::st.claim != 0) == held and nv::Safety
}
