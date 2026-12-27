// trace validation (dst-seed-exploration, ADR-0422): the instance the generated chunks import. It adds no invariant and no
// check beyond typecheck. A Quint import is not transitive, so the instance is imported here (not exported) and every spec
// action a recorded effect maps to is wrapped as `t_<Name>`; the generated run calls only the wrappers, `start_trace` and
// `vol_projects`. BOOTBOUND = true because a boot-deadline start is on-spec. The caps
// are the measured maxima of the planners' traces (largest allocation ordinal 4, most fault-budget actions in one trace 6); a
// trace over a cap is not validated, never a rejection. Not exhaustively checked: vol_ok_boot checks BOOTBOUND = true at vol_ok's bounds.
module vol_trace {
  pure val TRACE_NA: int = 6
  pure val TRACE_FB: int = 6
  import node_volume(OFF = Set(), REC = true,
    OPS = Set("stop", "restart", "shutdown", "storeAbsent", "poolFull"), NA = TRACE_NA, FB = TRACE_FB,
    LIMIT = 6, DVMAX = 2, BOOTBOUND = true, TIMEFREE = false).* from "./node_volume"

  action start_trace = init
  action t_Declare: bool = Declare
  action t_WlStart(a: int): bool = WlStart(a)
  action t_LaunchEnsureCreate(a: int): bool = LaunchEnsureCreate(a)
  action t_LaunchEnsureActivate(a: int): bool = LaunchEnsureActivate(a)
  action t_LaunchCheck(a: int): bool = LaunchCheck(a)
  action t_LaunchPoll(a: int): bool = LaunchPoll(a)
  action t_LaunchUnavailable(a: int): bool = LaunchUnavailable(a)
  action t_LaunchCmdFail(a: int): bool = LaunchCmdFail(a)
  action t_LaunchHeldFail(a: int): bool = LaunchHeldFail(a)
  action t_DeviceSlow: bool = DeviceSlow
  action t_VmmSpawn(a: int): bool = VmmSpawn(a)
  action t_VmmSpawnFail(a: int): bool = VmmSpawnFail(a)
  action t_GuestReady(a: int): bool = GuestReady(a)
  action t_BootDeadline(a: int): bool = BootDeadline(a)
  action t_VmmSigkill(a: int): bool = VmmSigkill(a)
  action t_Drain: bool = Drain
  action t_Reclaim(a: int): bool = Reclaim(a)
  action t_NodeReboot: bool = NodeReboot
  action t_CpCrash: bool = CpCrash

  def vol_projects(active: bool, held: bool): bool = st.active == active and (st.claim != 0) == held and Safety
}
