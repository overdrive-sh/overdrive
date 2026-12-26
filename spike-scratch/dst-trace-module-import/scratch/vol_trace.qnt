// Scratch stand-in for the approved `vol_trace` module: it imports the real spec by relative path (the spec is not edited),
// binds every constant at a fixed cap, and wraps every action a trace can use, because imports are not transitive.
module vol_trace {
  import node_volume(OFF = Set(), REC = true, OPS = Set("stop", "restart", "shutdown", "storeAbsent", "poolFull"), NA = 6, FB = 6, LIMIT = 6, DVMAX = 2, BOOTBOUND = true, TIMEFREE = false).* from "../../../specs/quint/node-local-volume/node_volume"
  action start_trace = init
  action t_Declare = Declare
  action t_OpStop = OpStop
  action t_OpResume = OpResume
  action t_StoreAbsentBoot = StoreAbsentBoot
  action t_PoolFull = PoolFull
  action t_Shutdown = Shutdown
  action t_Boot = Boot
  action t_GuestWrite = GuestWrite
  action t_DeviceSlow = DeviceSlow
  action t_Drain = Drain
  action t_CpCrash = CpCrash
  action t_NodeReboot = NodeReboot
  action t_WorkloadRestart(a: int): bool = WorkloadRestart(a)
  action t_WlStart(a: int): bool = WlStart(a)
  action t_StopAlloc(a: int): bool = StopAlloc(a)
  action t_LaunchEnsureCreate(a: int): bool = LaunchEnsureCreate(a)
  action t_LaunchEnsureActivate(a: int): bool = LaunchEnsureActivate(a)
  action t_LaunchUnavailable(a: int): bool = LaunchUnavailable(a)
  action t_LaunchCmdFail(a: int): bool = LaunchCmdFail(a)
  action t_LaunchCheck(a: int): bool = LaunchCheck(a)
  action t_LaunchPoll(a: int): bool = LaunchPoll(a)
  action t_LaunchHeldFail(a: int): bool = LaunchHeldFail(a)
  action t_GuestReady(a: int): bool = GuestReady(a)
  action t_VmmSpawn(a: int): bool = VmmSpawn(a)
  action t_VmmSpawnFail(a: int): bool = VmmSpawnFail(a)
  action t_BootDeadline(a: int): bool = BootDeadline(a)
  action t_VmmSigkill(a: int): bool = VmmSigkill(a)
  action t_Reclaim(a: int): bool = Reclaim(a)
  def vol_projects(active: bool, held: bool): bool = st.active == active and (st.claim != 0) == held and Safety
}
