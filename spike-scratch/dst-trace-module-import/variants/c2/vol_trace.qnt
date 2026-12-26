// C2: instance declared as a module in the same file, then imported + exported.
import node_volume from "../../../../specs/quint/node-local-volume/node_volume"
module vol_inst = node_volume(OFF = Set(), REC = true, OPS = Set("stop", "restart", "shutdown", "storeAbsent", "poolFull"), NA = 6, FB = 4, LIMIT = 6, DVMAX = 2, BOOTBOUND = true, TIMEFREE = false)
module vol_trace {
  import vol_inst.*
  export vol_inst.*
  action trace_start = init
  def vol_projects(active: bool, held: bool): bool = st.active == active and (st.claim != 0) == held and Safety
}
