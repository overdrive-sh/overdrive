module vol_trace {
  import node_volume(OFF = Set(), REC = true, OPS = Set("stop", "restart", "shutdown", "storeAbsent", "poolFull"), NA = 6, FB = 4, LIMIT = 6, DVMAX = 2, BOOTBOUND = true, TIMEFREE = false).* from "../../../../specs/quint/node-local-volume/node_volume"
  action trace_start = init
  action t_Declare = Declare
  action t_WlStart(a: int): bool = WlStart(a)
  action t_LaunchEnsureCreate(a: int): bool = LaunchEnsureCreate(a)
  action t_LaunchEnsureActivate(a: int): bool = LaunchEnsureActivate(a)
  action t_LaunchCheck(a: int): bool = LaunchCheck(a)
  action t_VmmSpawn(a: int): bool = VmmSpawn(a)
  action t_GuestReady(a: int): bool = GuestReady(a)
  def vol_projects(active: bool, held: bool): bool = st.active == active and (st.claim != 0) == held and Safety
}
