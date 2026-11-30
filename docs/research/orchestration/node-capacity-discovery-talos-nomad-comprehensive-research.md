# Research: How Talos Linux (with the Kubernetes kubelet) and HashiCorp Nomad determine a node's schedulable CPU and memory capacity

**Date**: 2026-11-30 | **Researcher**: nw-researcher (Nova) | **Confidence**: Medium-High | **Sources**: 12 groups

## Executive Summary
Both systems detect gross capacity from the machine, let the operator declare reservations, and hand the scheduler a number that already accounts for the OS. They differ on units, overrides and where the subtraction happens.

**Nomad** fingerprints CPU as the sum of per-core MHz (sysfs cpufreq, then dmidecode, then gopsutil), restricted to the cgroup cpuset's effective CPUs, and memory as host total from gopsutil (`/proc/meminfo`). Both totals can be overridden (`client.cpu_total_compute`, `client.memory_total_mb`); the override wins. Reservations (`client.reserved.{cpu,cores,memory,disk}`, all default 0) are always operator-declared, registered next to the gross capacity, and subtracted on the server at every fit check (`AllocsFit`). Detection happens once before first registration; CPU and memory became SIGHUP-reloadable only in Feb 2026. Missing CPU frequency (arm64, VMs) gives zero compute, a logged error, and an operator workaround via `cpu_total_compute`.

**Kubernetes on Talos**: capacity is detected only (cAdvisor: `NumCores`x1000m, memory = `/proc/meminfo` `MemTotal`), with no override key. Allocatable = capacity - kubeReserved - systemReserved - hard eviction, computed by the kubelet and published in `status.allocatable`. Kubelet defaults reserve nothing but 100Mi of memory for eviction; Talos adds `systemReserved` of cpu 50m, pid 100, ephemeral-storage 256Mi and memory 512Mi (control plane) / 384Mi (worker) unless the user sets any `systemReserved` key. cAdvisor refreshes machine info every 5 minutes; reservation config needs a kubelet restart. Detection failure advertises 0 CPU / 0 memory.

**Linux v7.0**: `MemTotal` is pages handed to the buddy allocator, not installed RAM; `memory.max` does not exist on the root cgroup; arm64 `/proc/cpuinfo` prints no `cpu MHz`; `sched_getaffinity` and `cpuset.cpus.effective` give usable CPUs. Overall conclusion: the evidence supports "detect + declared reservation + optional override" as the common shape; see Implications for Overdrive.

## Research Methodology
**Search Strategy**: Fetched Nomad, Talos, Kubernetes and cAdvisor source and docs directly (raw.githubusercontent.com, developer.hashicorp.com, kubernetes.io, docs.siderolabs.com); GitHub commit histories for change dates; web search to find the moved Talos docs and cAdvisor tags; kernel claims read directly from the vendored v7.0 tree.
**Source Selection**: Types: official docs, primary source code, vendored kernel source | Reputation: high / medium-high (github.com) | Verification: docs cross-checked against source, and source against a second component (kubelet vs cAdvisor, Nomad fingerprinter vs agent config vs scheduler). Community threads (discuss.hashicorp.com, homelab PRs, blog posts) were excluded or used only as leads.
**Quality Standards**: Target 3 sources/claim (min 1 authoritative). Several Nomad source claims rest on a single file, tagged accordingly. Line numbers were unavailable from the fetch tool for non-kernel code; citations name functions and files, with the commit/tag. A summarising fetch tool (not a raw reader) returned the code content, so paraphrases of code were not verified character-by-character. Avg reputation approx 0.95.

## Findings

### Part A: Nomad

Version basis: `hashicorp/nomad` `main` as read 2026-11-30 (latest commit touching `client/fingerprint/cpu.go` is `5e54242`, 2026-05-13; latest release tag v2.1.1, commit `d0f2104`). Raw files fetched from `main`; line numbers were not exposed by the fetch tool, so citations are by function name. File history: <https://github.com/hashicorp/nomad/commits/main/client/fingerprint/cpu.go>.

#### A1. Detected, declared, or both? Both; the declaration wins for totals, and reservations are always declared
**Evidence**
- CPU total override. `TotalCompute()` returns `st.OverrideTotalCompute` when it is `> 0`; otherwise it sums per-core MHz. `UsableCompute()` also returns the override directly, skipping the withhold subtraction (`client/lib/numalib/topology.go`). The docs: `cpu_total_compute` "Specifies an override for the total CPU compute", default `0`, "This value should be set to `# Cores * Core MHz`" (e.g. 4 cores at 2 GHz is 8000).
- Memory total override. `memory.go`: `if cfg.MemoryMB != 0 { totalMemory = int64(cfg.MemoryMB) * bytesInMB }`, else `mem.VirtualMemory()` (gopsutil) and `totalMemory = int64(memInfo.Total)`. Docs: `memory_total_mb` "If set, this value overrides any detected memory."
- Reservations are declared only. `convertClientConfig()` in `command/agent/agent.go` maps `client.reserved.cpu` to `Node.ReservedResources.Cpu.CpuShares`, `reserved.memory` to `Memory.MemoryMB`, `reserved.disk` to `Disk.DiskMB`, and parses `reserved.cores` via `idset.Parse` into `Cpu.ReservedCpuCores`. `cpu_total_compute` and `memory_total_mb` are copied into `conf.CpuCompute` / `conf.MemoryMB` only when non-zero.
- Docs for the `reserved` block: `cpu` (int, MHz, default 0), `cores` (string cpuset, "Only supported on Linux"), `memory` (MB, default 0), `disk` (MB, default 0), `reserved_ports`.

**Sources**: [client/fingerprint/cpu.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/fingerprint/cpu.go), [client/fingerprint/memory.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/fingerprint/memory.go), [client/lib/numalib/topology.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/lib/numalib/topology.go), [command/agent/agent.go](https://raw.githubusercontent.com/hashicorp/nomad/main/command/agent/agent.go), [Nomad client configuration docs](https://developer.hashicorp.com/nomad/docs/configuration/client) (accessed 2026-11-30).
**Confidence**: High (official docs plus source agree).
**Analysis**: Override semantics are asymmetric. A total override replaces the detected total and also becomes the usable total, so `reserved.cpu` is NOT subtracted from it in `UsableCompute()` (per the code read; this is a subtle behavior worth confirming on a live node, see Gaps). Memory has no analogous "usable" computation in the fingerprinter: the reservation is applied later at fit time (A3).

#### A2. What is detected
**Evidence**
- Linux scanner order (`PlatformScanners` in `detect_linux.go`): Sysfs first (documented as "the best source of truth on Linux and should always be used first"), then Smbios/dmidecode (unless `cpu_disable_dmidecode`), then Cgroups1, Cgroups2, then Fallback.
- Sysfs reads under `/sys/devices/system`: `node/online`, `node/node%d/distance`, `node/node%d/cpulist` (NUMA), `cpu/online`, `cpu/cpu%d/topology/physical_package_id`, `.../thread_siblings_list`, `cpu/cpu%d/cpufreq/scaling_driver`, `cpufreq/cpuinfo_max_freq`, `cpufreq/base_frequency` (Intel), `acpi_cppc/nominal_freq` (when driver is `acpi-cpufreq`), plus PCI `numa_node`.
- Usable cores come from the cgroup cpuset: cgroups v2 reads `cpuset.cpus.effective` under Nomad's cgroup; v1 reads `cpuset.effective_cpus`. Cores not in the set get `cpu.Disable = true`.
- Per-core MHz is the first positive of `BaseSpeed`, `MaxSpeed`, `GuessSpeed` (`Core.MHz()`). `GuessSpeed` is set by the dmidecode scanner (`dmidecode -t 4`, regex `Current Speed:\s+(\d+)\s+MHz`, highest value applied to every core, 3 s timeout).
- Generic fallback (`detect_generic.go`): gopsutil logical CPU count (`cpu.CountsWithContext(ctx, true)`) and the first `cpu.InfoWithContext` entry's MHz. There is no zero check, so a zero MHz yields zero speed for each core.
- Node attributes set: `cpu.modelname`, `cpu.frequency[.performance|.efficiency]`, `cpu.numcores[.performance|.efficiency]`, `cpu.reservablecores` (Linux; `usable.Size()`), `cpu.totalcompute`, `cpu.usablecompute`, `numa.node.count`, `numa.node%d.cores`. Resources: `NodeResources.Processors = structs.NewNodeProcessorResources(top)`.
- Memory: only host total, from gopsutil `mem.VirtualMemory().Total` (on Linux gopsutil reads `/proc/meminfo`), as attribute `memory.totalbytes` and `NodeResources.Memory.MemoryMB = total / bytesInMB`. No cgroup memory limit is consulted in `memory.go` as fetched. NUMA node memory is not fingerprinted.
- Docs: "The total CPU bandwidth of a Nomad node is the sum of the product between the frequency of each core type"; P-cores count as two logical cores, E-cores as one.

**Sources**: [detect_linux.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/lib/numalib/detect_linux.go), [detect_smbios.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/lib/numalib/detect_smbios.go), [detect_generic.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/lib/numalib/detect_generic.go), [topology.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/lib/numalib/topology.go), [memory.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/fingerprint/memory.go), [How Nomad uses CPUs](https://developer.hashicorp.com/nomad/docs/architecture/cpu) (accessed 2026-11-30).
**Confidence**: High for CPU (source plus docs); Medium for the memory "no cgroup limit" claim (one source file, absence-of-evidence from a summarising fetch; verify by reading the file directly).

#### A3. Reserved resources: how subtracted, defaults
**Evidence**
- Defaults: all reserved amounts are `0`/empty (docs).
- Cores: `Node.ReservedResources.Cpu.ReservedCpuCores` removes cores from the reservable set; `UsableCompute()` sums only non-disabled cores then subtracts `OverrideWitholdCompute` (the `reserved.cpu` MHz).
- Scheduler fit: `AllocsFit` in `nomad/structs/funcs.go` begins `available := node.NodeResources.Comparable(); available.Subtract(node.ReservedResources.Comparable())`, sums all non-client-terminal allocations, rejects if any core is claimed twice (dimension `"cores"`), then `available.Superset(used)` returns the exhausted dimension.
- Docs note `reserved` "can be used to target a certain capacity usage for the node" but do not describe the subtraction mechanics; the code is the source for that.

**Sources**: [nomad/structs/funcs.go](https://raw.githubusercontent.com/hashicorp/nomad/main/nomad/structs/funcs.go), [topology.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/lib/numalib/topology.go), [client config docs](https://developer.hashicorp.com/nomad/docs/configuration/client) (accessed 2026-11-30).
**Confidence**: Medium-High. `Superset`'s dimension names were not read (see Gaps).
**Analysis**: Nomad registers gross capacity plus a separate reserved record; the server computes available as total minus reserved at every fit check. Capacity is therefore never stored pre-reduced in `NodeResources`.

#### A4. When capacity is read, and what happens on change
**Evidence**
- `NewClient` runs `fingerprintManager.Run()` synchronously and waits on the first fingerprint batch before restoring state and calling `registerAndHeartbeat` (`client/client.go`).
- The CPU fingerprinter embeds `StaticFingerprinter` (not periodic). Until commit `88fc799` (2026-02-03, #27452) CPU/memory were read once at start. That commit "Make CPU, memory, network, CNI, and cloud platform fingerprinting reloadable"; reload is triggered by SIGHUP (`Client.Reload` calls `fingerprintManager.Reload()`).
- On a fingerprint result, `updateNodeFromFingerprint` diffs attributes, links and `NodeResources`; only if changed does it call `updateNode()`, which after a debounce (`retryIntv(nodeUpdateRetryIntv)`, 5 s base plus stagger) re-sends `Node.Register`. Heartbeats (`Node.UpdateStatus`) carry no resource data.
- Config changes (`cpu_total_compute`, `memory_total_mb`, `reserved`) take effect on agent restart, or, for reloadable fingerprinters, SIGHUP (reload scope for reserved/override config: not confirmed, see Gaps).

**Sources**: [client/client.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/client.go), [commit 88fc799](https://github.com/hashicorp/nomad/commit/88fc799), [cpu.go history](https://github.com/hashicorp/nomad/commits/main/client/fingerprint/cpu.go) (accessed 2026-11-30).
**Confidence**: Medium-High (source plus commit history; the tool read only the first 100k characters of `client.go`).

#### A5. How the result reaches the scheduler
**Evidence**: Fingerprint output populates `Node.Attributes` and `Node.NodeResources` (`Processors`, `Memory`, `Disk`); `Node.ReservedResources` comes from the agent `reserved` block. `registerNode()` sends the full node via `Node.Register` RPC to servers; servers' `AllocsFit` uses those two records. Initial registration happens only after the first fingerprint batch completes.
**Sources**: [client/client.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/client.go), [command/agent/agent.go](https://raw.githubusercontent.com/hashicorp/nomad/main/command/agent/agent.go), [funcs.go](https://raw.githubusercontent.com/hashicorp/nomad/main/nomad/structs/funcs.go).
**Confidence**: High.

#### A6. Failure modes
**Evidence**
- Zero frequency (VMs, ARM, s390x): `/proc/cpuinfo` lacks an MHz on arm64 (confirmed in the kernel source, Part C) and cpufreq sysfs files are absent without a driver, so per-core speed is 0 and `TotalCompute()` is 0. The current fingerprinter logs `"cpu.totalcompute is zero, CPU fingerprinting likely failed"` (commit `0bc9796`, Aug 2024) and still sets `Detected = true`; frequency attribute is simply omitted. Operators must set `client.cpu_total_compute`. In 2020 commit `da1235f` (#7989) replaced a hard startup failure with a fallback of `defaultCPUTicks = 1000` (1 core x 1 GHz); whether that constant still exists in current `main` was not confirmed.
- Docs: on virtualized hosts Nomad uses `dmidecode` for CPU performance data ("Some Linux distributions require installing that package manually"), and `cpu_disable_dmidecode = true` turns it off.
- Sysfs partial failures are best-effort (zero defaults). If topology is broken (no NUMA nodes, no distances, zero cores, zero total/usable compute, empty usable cores), `Fallback.ScanSystem` discards the sysfs result and runs the generic gopsutil scanner.
- Memory: `mem.VirtualMemory()` error is logged ("error reading memory information") and returned; `Total == 0` yields neither attribute nor `NodeResources.Memory` (no error).
- Cloud fingerprinters (e.g. AWS) run after CPU and can overwrite values (Discuss thread reports; Medium confidence, community source).

**Sources**: [cpu.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/fingerprint/cpu.go), [memory.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/fingerprint/memory.go), [detect_linux.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/lib/numalib/detect_linux.go), [commit da1235f](https://github.com/hashicorp/nomad/commit/da1235f), [Nomad CPU architecture docs](https://developer.hashicorp.com/nomad/docs/architecture/cpu) (accessed 2026-11-30). Web search also surfaced community threads on discuss.hashicorp.com and github.com issues #17628/#20285 about zero compute on ARM; discuss.hashicorp.com is outside the trusted-domain list and was not used as evidence.
**Confidence**: High for zero-MHz behavior and log text; Medium for the 1000 MHz fallback's current presence.

### Part B: Talos + Kubernetes kubelet

Version basis: Kubernetes `master` as read 2026-11-30 (kubelet docs at kubernetes.io current; v1.36 beta is in Talos `main`); cAdvisor tag `v0.55.1`; Talos tag `v1.12.0` for stable behavior and Talos `main` (commits through 2026-11-27, `40868e5`) for unreleased behavior (v1.15 beta). Talos itself has no scheduler: the schedulable numbers belong to the kubelet, and Talos only generates the `KubeletConfiguration` that the kubelet runs with.

#### B1. Detected, declared, or both? Capacity is detected only; reservations are declared; Talos supplies defaults
**Evidence**
- Capacity has no override key. Kubernetes docs: "The `kubelet` calculates 'Allocatable' by subtracting `kubeReserved`, `systemReserved`, and the eviction thresholds from the node's `Capacity`." For memory, "the node's `Capacity` is the `MemTotal` value from `/proc/meminfo`, not the physical memory installed in the machine."
- Kubelet side: `kubeReserved` (default `{}`), `systemReserved` (default `{}`), `evictionHard` (documented default `memory.available: 100Mi`, `nodefs.available: 10%`, `nodefs.inodesFree: 5%`, `imagefs.available: 15%`), `enforceNodeAllocatable` (default `[pods]`), `reservedSystemCPUs` (mutually exclusive with `kubeReservedCgroup`/`systemReservedCgroup`; "its number of CPUs replaces the CPU quantities specified by `kubeReserved` and `systemReserved`").
- Talos side: user config goes in `machine.kubelet.extraConfig` ("used to provide kubelet configuration overrides"; "Some fields are not allowed to be overridden: authentication and authorization, cgroups configuration, ports, etc."). `NewKubeletConfiguration` (`internal/app/machined/pkg/controllers/k8s/kubelet_spec.go`, tag v1.12.0) starts from `extraConfig` and applies defaults only when `len(config.SystemReserved) == 0`: `cpu: 50m` (`KubeletSystemReservedCPU`), `pid: 100`, `ephemeral-storage: 256Mi`, and `memory: 512Mi` on control-plane (`KubeletSystemReservedMemoryControlPlane`) or `384Mi` on workers (`KubeletSystemReservedMemoryWorker`). It sets no default for `KubeReserved` or `EvictionHard`, so kubelet defaults apply. Setting any `systemReserved` key therefore replaces the whole Talos default map.
- Talos sets `CgroupRoot`, `SystemCgroups`, `KubeletCgroups` itself.
- Unreleased (Talos `main` / v1.15.0-beta.0 notes): a `WorkloadResourceConfig` document with `kubepods.memory.limit` / `taloscontainers.memory.limit` / `virtualMachines.memory.limit`; "For `kubepods`, Talos derives `systemReserved.memory` so kubelet enforces the cap and adjusts Node Allocatable", and an explicit `systemReserved.memory` is rejected when such a cap is active. Commit `a0d3b86` (2026-11-21) is titled "split workload memory by percentage and reserve host memory". The percentage and reserved-host-memory semantics were not readable in the sources fetched (see Gaps).

**Sources**: [Kubernetes: Reserve Compute Resources for System Daemons](https://kubernetes.io/docs/tasks/administer-cluster/reserve-compute-resources/), [Talos v1.12 v1alpha1 config reference](https://docs.siderolabs.com/talos/v1.12/reference/configuration/v1alpha1/config), [talos `kubelet_spec.go` @ v1.12.0](https://raw.githubusercontent.com/siderolabs/talos/v1.12.0/internal/app/machined/pkg/controllers/k8s/kubelet_spec.go), [talos `kubelet_spec.go` @ main](https://raw.githubusercontent.com/siderolabs/talos/main/internal/app/machined/pkg/controllers/k8s/kubelet_spec.go), [talos `constants.go` @ main](https://raw.githubusercontent.com/siderolabs/talos/main/pkg/machinery/constants/constants.go), [Talos v1.15.0-beta.0 release notes](https://github.com/siderolabs/talos/discussions/14915), [kubelet `v1beta1/defaults.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/apis/config/v1beta1/defaults.go) (accessed 2026-11-30).
**Confidence**: High (Talos docs, Talos source and Kubernetes docs agree). The Talos default values were read from `main`'s constants file and the v1.12.0 `kubelet_spec.go`; the constant values at the v1.12.0 tag itself were not separately fetched (Medium for exact numbers at v1.12.0).
**Analysis**: The Talos reference docs do not document the `systemReserved` defaults at all; the source is the only authority, and it shows an explicit reservation, never zero.

#### B2. What is detected
**Evidence**
- `NewContainerManager` takes `machineInfo := cadvisorInterface.MachineInfo(...)` then `capacity := cadvisor.CapacityFromMachineInfo(machineInfo)` (`pkg/kubelet/cm/container_manager_linux.go`).
- `CapacityFromMachineInfo` (`pkg/kubelet/cadvisor/util.go`): CPU is `resource.NewMilliQuantity(int64(info.NumCores*1000), DecimalSI)`; memory is `resource.NewQuantity(int64(info.MemoryCapacity), BinarySI)`. So CPU capacity is logical cores x 1000m with no MHz component.
- cAdvisor `v0.55.1` `machine.Info()`: `NumCores` and `Topology` from `GetTopology(sysFs)` (sysfs); `MemoryCapacity` from `GetMachineMemoryCapacity()`, which parses `/proc/meminfo` with `MemTotal:\s*([0-9]+) kB` and multiplies by 1024; `CpuFrequency` from `GetClockSpeed` (`cpufreq/cpuinfo_max_freq`, else `/proc/cpuinfo` `cpu MHz`; returns 0 on aarch64/s390x/riscv64/arm32/mips64 without that file). Frequency is informational and does not enter capacity. Physical core count (`GetPhysicalCores`) counts unique `core id` in `/proc/cpuinfo`, falling back to sysfs.
- Capacity is not clamped to the kubelet's own cgroup or cpuset limit in the code read: `NumCores` is the machine's, not `sched_getaffinity`'s. (Not directly verified for `GetTopology`; see Gaps.) Other capacity entries: ephemeral-storage from root filesystem (`RootFsInfo`), pods (`maxPods`, or `min(NumCores*podsPerCore, maxPods)`), PIDs, swap, hugepages, and device-plugin extended resources.
- Hugepages: node memory allocatable also has pre-allocated hugepages subtracted (docs; `setters.go` MachineInfo setter loop).

**Sources**: [kubelet `cm/container_manager_linux.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/cm/container_manager_linux.go), [kubelet `cadvisor/util.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/cadvisor/util.go), [kubelet `nodestatus/setters.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/nodestatus/setters.go), [cadvisor `machine/machine.go` @ v0.55.1](https://raw.githubusercontent.com/google/cadvisor/v0.55.1/machine/machine.go), [cadvisor `machine/info.go` @ v0.55.1](https://raw.githubusercontent.com/google/cadvisor/v0.55.1/machine/info.go), [Kubernetes docs](https://kubernetes.io/docs/tasks/administer-cluster/reserve-compute-resources/) (accessed 2026-11-30).
**Confidence**: High for memory (docs plus source plus cAdvisor), High for CPU = cores x 1000m (source), Medium for the "not clamped to cpuset" statement.

#### B3. Reserved resources: subtraction and defaults
**Evidence**
- `GetNodeAllocatableReservation` sums, per resource key, `SystemReserved[k] + KubeReserved[k] + evictionReservation[k]` where eviction comes from `hardEvictionReservation(HardEvictionThresholds, capacity)`; zero entries are dropped.
- The MachineInfo setter then does `allocatable = capacity - reservation` per entry and clamps negatives to zero ("Negative Allocatable resources don't make sense"). `validateNodeAllocatable` rejects a configuration where a reservation exceeds capacity ("invalid Node Allocatable configuration").
- Reservation is not enforced on system daemons unless `enforceNodeAllocatable` includes `system-reserved`/`kube-reserved` and the matching cgroup is set; the kubelet "will fail to start if an invalid cgroup is specified". By default only the `pods` cgroup is capped to `allocatable`.
- Defaults on plain Kubernetes: no kube/system reservation; hard memory eviction 100Mi. Defaults on Talos: see B1.

**Sources**: [`cm/node_container_manager_linux.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/cm/node_container_manager_linux.go), [`nodestatus/setters.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/nodestatus/setters.go), [Kubernetes reserve-compute-resources docs](https://kubernetes.io/docs/tasks/administer-cluster/reserve-compute-resources/) (accessed 2026-11-30).
**Confidence**: High.
**Analysis**: Unlike Nomad (gross + reserved registered separately), the Kubernetes Node object carries both `capacity` (gross) and `allocatable` (already net). The scheduler reads `allocatable` only.

#### B4. When capacity is (re)read
**Evidence**
- cAdvisor's manager sets `machineInfo` in `New()` and refreshes it in `updateMachineInfo` on a ticker defined by the flag `update_machine_info_interval`, default 5 minutes; on failure it logs "Could not get machine info" and keeps the old value.
- The kubelet's node status setter pulls `machineInfoFunc()` on every node-status sync (`nodeStatusUpdateFrequency`, default 10 s; `nodeStatusReportFrequency` default 5 min if not set explicitly), so a changed cAdvisor value propagates into `status.capacity` within roughly one cAdvisor refresh plus one status sync.
- The container manager's own `capacity` map (used by `GetNodeAllocatableReservation`, `hardEvictionReservation`, validation and the allocatable cgroup) is set once in `NewContainerManager`; only ephemeral-storage is re-queried (`GetCapacity` / `Start`). So the reservation arithmetic is computed against start-time capacity while the Node object reports refreshed capacity (an inconsistency inferred from the two code paths; not confirmed by a runtime test, see Gaps).
- Config changes (`systemReserved`, `evictionHard`, ...) require a kubelet restart. The kubernetes.io page does not say this explicitly; on Talos, `extraConfig` changes regenerate the kubelet spec and Talos restarts kubelet (Talos v1.15.0-beta.0 notes: "Changing the Kubernetes cap restarts kubelet"). The same release notes warn that changing `reservedSystemCPUs` or `reservedMemory` can stop kubelet from starting until its resource manager state file is removed.
- Memory capacity can legitimately change across reboots: "The node's `Capacity` can change when the boot-time reservation changes... Even a plain reboot of the same kernel can change the node's `Capacity` slightly".

**Sources**: [cadvisor `manager/manager.go` @ v0.55.1](https://raw.githubusercontent.com/google/cadvisor/v0.55.1/manager/manager.go), [kubelet `v1beta1/defaults.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/apis/config/v1beta1/defaults.go), [`container_manager_linux.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/cm/container_manager_linux.go), [Kubernetes docs](https://kubernetes.io/docs/tasks/administer-cluster/reserve-compute-resources/), [Talos v1.15.0-beta.0 notes](https://github.com/siderolabs/talos/discussions/14915) (accessed 2026-11-30).
**Confidence**: High for the 5 min / 10 s intervals; Medium for the capacity/reservation inconsistency (inferred).

#### B5. How the result reaches the scheduler
**Evidence**: The kubelet writes `node.Status.Capacity` and `node.Status.Allocatable` through the node status setters (`MachineInfo` setter) on each status sync; the kube-scheduler reads `allocatable` only (Kubernetes docs: Allocatable "exposes the amount of resources available for Pods"; this exact phrase was not verified in the fetched text, so treat the statement as the standard documented contract, Medium).
**Sources**: [`nodestatus/setters.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/nodestatus/setters.go), [Kubernetes docs](https://kubernetes.io/docs/tasks/administer-cluster/reserve-compute-resources/).
**Confidence**: Medium-High.

#### B6. Failure modes
**Evidence**
- If `machineInfoFunc()` fails, the setter logs "Error getting machine info" and returns `nil`; capacity is set to CPU `0`, memory `0Gi`, pods `maxPods`; machine ID, system UUID, boot ID, ephemeral storage and swap are not set; allocatable is computed from whatever exists. So a detection failure yields a node that advertises zero CPU/memory and schedules nothing, rather than a guess.
- cAdvisor `Info()` logs and continues when `GetTopology` fails.
- Reservation larger than capacity: `validateNodeAllocatable` error at kubelet start.
- Invalid reserved cgroup: kubelet fails to start.
- On aarch64/s390x, cAdvisor returns `0` clock speed without error. Because Kubernetes capacity does not use frequency, ARM/VM frequency gaps are harmless there (contrast with Nomad).

**Sources**: [`nodestatus/setters.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/nodestatus/setters.go), [`node_container_manager_linux.go`](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/kubelet/cm/node_container_manager_linux.go), [cadvisor `machine/machine.go` @ v0.55.1](https://raw.githubusercontent.com/google/cadvisor/v0.55.1/machine/machine.go), [cadvisor `machine/info.go` @ v0.55.1](https://raw.githubusercontent.com/google/cadvisor/v0.55.1/machine/info.go).
**Confidence**: High.

### Part C: Linux v7.0 source, where the numbers come from

All paths relative to `/Users/marcus/conductor/workspaces/helios/little-rock-v1/vendors/linux` (tag v7.0).

| Number | Kernel source | What it means |
|---|---|---|
| `/proc/meminfo` `MemTotal` | `fs/proc/meminfo.c:60` prints `i.totalram`; `mm/show_mem.c:75-77` `si_meminfo()` sets `val->totalram = totalram_pages()`; `mm/memblock.c:2338-2349` `memblock_free_all()` calls `totalram_pages_add(pages)` for pages released to the buddy allocator | It is pages managed by the page allocator, i.e. installed RAM minus memory reserved or claimed at boot (kernel image, memblock-reserved regions, firmware). It is not installed RAM, and it is not a cgroup limit. This is exactly what kubelet/cAdvisor and Nomad (via gopsutil) read. |
| CPU affinity | `kernel/sched/syscalls.c:1272-1290` `sched_getaffinity()`: `cpumask_and(mask, &p->cpus_mask, cpu_active_mask)` | The calling task's allowed CPUs intersected with active CPUs. cpuset cgroup restriction and `taskset` are reflected here, because cpuset narrows `cpus_mask`; the cpuset-to-`cpus_mask` propagation was not separately read in `kernel/cgroup/cpuset.c` for this note. |
| cgroup v2 cpuset | `kernel/cgroup/cpuset.c:3380-3383` file `cpus.effective` (`FILE_EFFECTIVE_CPULIST`) | The CPUs actually usable by a cgroup after hierarchy intersection. This is what Nomad's `Cgroups2` scanner reads (`cpuset.cpus.effective`). |
| cgroup v2 memory limit | `mm/memcontrol.c:4657-4660` file `max` with `.flags = CFTYPE_NOT_ON_ROOT` | `memory.max` does not exist on the root cgroup; a limit exists only for a non-root cgroup. A node-level detector has no kernel-provided "machine limit" in cgroup v2; it must choose a cgroup (such as the slice workloads run under) to read. |
| `cpu MHz` in `/proc/cpuinfo` (x86) | `arch/x86/kernel/cpu/proc.c:88-95`: `arch_freq_get_on_cpu(cpu)`; prints `Unknown` if negative | Frequency is a runtime estimate and can be unavailable. |
| `cpu MHz` (arm64) | `arch/arm64/kernel/cpuinfo.c`: only `BogoMIPS` (line 232) is printed; no `cpu MHz` string present in the file | Matches the Nomad and cAdvisor ARM behavior of "no MHz in `/proc/cpuinfo`". |
| `cpufreq/cpuinfo_max_freq` | `drivers/cpufreq/cpufreq.c:716` `show_one(cpuinfo_max_freq, cpuinfo.max_freq)`, attribute at `:961` | Exists only when a cpufreq driver is bound; virtual machines commonly have none, which is why both Nomad and cAdvisor need fallbacks. |

**Confidence**: High for each cited line (read directly in the vendored source). The statements "VMs commonly lack a cpufreq driver" is general knowledge, supported only by the Nomad docs recommendation to use `dmidecode` on virtualized hosts (Nomad CPU docs) and not by kernel source.

## Source Analysis
| Source | Domain | Reputation | Type | Access Date | Cross-verified |
|--------|--------|------------|------|-------------|----------------|
| Nomad client configuration docs | developer.hashicorp.com | High | official | 2026-11-30 | Y (vs source) |
| Nomad "How Nomad uses CPUs" | developer.hashicorp.com | High | official | 2026-11-30 | Y |
| nomad `client/fingerprint/cpu.go`, `memory.go` | github.com | Medium-High | source | 2026-11-30 | Y (docs, history) |
| nomad `client/lib/numalib/*.go` | github.com | Medium-High | source | 2026-11-30 | Partly |
| nomad `nomad/structs/funcs.go`, `command/agent/agent.go`, `client/client.go` | github.com | Medium-High | source | 2026-11-30 | Partly |
| nomad commits `da1235f`, `88fc799`, cpu.go history | github.com | Medium-High | source | 2026-11-30 | Y |
| Kubernetes reserve-compute-resources | kubernetes.io | High | official | 2026-11-30 | Y (vs source) |
| kubelet `cm/*`, `cadvisor/util.go`, `nodestatus/setters.go`, `v1beta1/defaults.go` | github.com | Medium-High | source | 2026-11-30 | Y |
| cadvisor `machine/*.go`, `manager/manager.go` @ v0.55.1 | github.com | Medium-High | source | 2026-11-30 | Y (docs "MemTotal") |
| Talos v1.12 config reference | docs.siderolabs.com | High | official | 2026-11-30 | Y |
| talos `kubelet_spec.go` @ v1.12.0 and main, `constants.go` | github.com | Medium-High | source | 2026-11-30 | Y (two versions) |
| Talos v1.15.0-beta.0 release notes | github.com (discussion) | Medium-High | release notes | 2026-11-30 | N (partly read) |
| Linux v7.0 vendored source | local vendors/linux | High | primary | 2026-11-30 | Y |

Reputation: High 6 (46%) | Medium-high 7 (54%) | Avg approx 0.9. Excluded or not relied on: discuss.hashicorp.com, homelab PRs on github.com, oneuptime.com blog posts.

## Knowledge Gaps
### Gap 1: Does `reserved.cpu` apply when `cpu_total_compute` is set (Nomad)?
**Issue**: `UsableCompute()` returns the override without subtracting `OverrideWitholdCompute`, yet `AllocsFit` separately subtracts `ReservedResources` from `NodeResources`. Whether reservation is double-counted, never counted, or counted once in the scheduler needs a live check. | **Attempted**: `topology.go`, `funcs.go`, `agent.go`. | **Recommendation**: Read `NodeResources.Processors`/`Comparable()` in `nomad/structs` and test on a node.
### Gap 2: Is the 1000 MHz fallback still present in Nomad?
**Issue**: Commit `da1235f` (2020) added `defaultCPUTicks = 1000`. `main` summaries show only a logged error for zero compute. | **Attempted**: commit page, `cpu.go` fetch. | **Recommendation**: Read `cpu.go` at the latest tag directly.
### Gap 3: Scope of SIGHUP reload for Nomad overrides and reserved
**Issue**: Commit `88fc799` makes CPU/memory fingerprinters reloadable; whether re-reading `reserved` and the two override keys works on SIGHUP was not confirmed. | **Attempted**: commit page, `client.go` (first 100k chars). | **Recommendation**: Read `Client.Reload` and `convertClientConfig` call path.
### Gap 4: Nomad memory fingerprint and cgroup limits
**Issue**: `memory.go` as fetched uses only gopsutil; no cgroup read. Claim rests on one summarised fetch. | **Recommendation**: Re-read raw file.
### Gap 5: Talos v1.15 reserved-host-memory and percentage semantics
**Issue**: Commit `a0d3b86` and release notes mention percentage and reserved host memory; not readable in the fetched slice (first 100k of 150k chars of the discussion; `kubepodsMemoryReservation` body not fetched). Unreleased as of this research. | **Recommendation**: Read the Talos `WorkloadResourceConfig` doc when v1.15 ships.
### Gap 6: Kubelet capacity vs cpuset
**Issue**: Whether `GetTopology(sysFs)` honors the kubelet's cpuset/affinity was not read. | **Recommendation**: Read cAdvisor `machine/topology`.
### Gap 7: Kubernetes docs for Node status contract
**Issue**: The statement that the scheduler reads `allocatable` only was not found verbatim in fetched text. | **Recommendation**: Fetch the "Nodes" concept page.
### Gap 8: Kernel claims not read
**Issue**: cpuset-to-`cpus_mask` propagation (`kernel/cgroup/cpuset.c`) and why VMs lack cpufreq were not read. | **Recommendation**: Read `cpuset.c` `update_tasks_cpumask` before relying on `sched_getaffinity` as a cpuset proxy.

## Conflicting Information
### Conflict 1: Where reserved is subtracted in Nomad
**Position A**: `UsableCompute()` subtracts reserved MHz and reserved cores, exposed as `cpu.usablecompute` (`topology.go`; Nomad CPU docs "`cpu.usablecompute` shows the bandwidth left for Nomad tasks").
**Position B**: the scheduler's `AllocsFit` subtracts `node.ReservedResources.Comparable()` from `NodeResources.Comparable()` (`funcs.go`).
**Assessment**: Not a contradiction in intent (attribute vs scheduler), but the interaction is unclear when the total override is set; see Gap 1. Source is more authoritative than docs here.
### Conflict 2: Nomad zero-compute behavior across time
**Position A** (2020, `da1235f`): fall back to 1000. **Position B** (2024, `0bc9796`; current `main`): log an error. **Assessment**: the later commit and current main are authoritative; fallback presence unverified (Gap 2).

## Implications for Overdrive
Presented as evidence and a recommendation, not a decision. Per `.claude/rules/design.md`, picking one is a material design decision for the user. Today `baseline_nodes_phase1` hard-codes 4000 millicores and 8 GiB and `[node] cpu_milli`/`memory_bytes` are parsed but unread.

### What the evidence says
1. **Both systems detect gross capacity from the machine and never trust a hard-coded constant.** Nomad: sysfs/gopsutil. Kubelet: cAdvisor reading `/proc/meminfo` and sysfs topology.
2. **Reservations are always declared, never detected.** Nomad `reserved.*` defaults to 0 (zero reserve out of the box). Kubelet defaults to nothing but 100Mi eviction; Talos, an appliance OS like Overdrive, ships a non-zero default (50m CPU, 384Mi worker memory reserve) because it controls the image.
3. **Overrides exist for the cases detection cannot cover.** Nomad has `cpu_total_compute` and `memory_total_mb`. Kubernetes has no override; it has no need because it does not use MHz.
4. **Units decide how fragile detection is.** Nomad's MHz x cores depends on frequency data that arm64 and VMs often lack; its documented workaround is an operator override. Kubernetes' cores x 1000m and `MemTotal` need only `/proc` and sysfs core counts, and never failed on ARM for this reason. Overdrive's `cpu = "500m"` is the Kubernetes unit, so frequency detection is not needed.
5. **Memory is `MemTotal` in both**, i.e. kernel-managed pages (`mm/memblock.c:2349`, `mm/show_mem.c:77`, `fs/proc/meminfo.c:60`), which already excludes kernel image and boot reservations. It changes by kilobytes across reboots (Kubernetes docs).
6. **cgroup v2 offers no machine-wide limit file.** `memory.max` is not on the root (`mm/memcontrol.c:4657-4658`); CPU restriction is visible via `cpuset.cpus.effective` (`kernel/cgroup/cpuset.c:3381`) or `sched_getaffinity` (`kernel/sched/syscalls.c:1272-1290`). On an appliance where Overdrive runs as PID-tree root with no cpuset, these equal the machine totals; they matter only if the agent itself is confined (e.g. an Overdrive nested inside a VM workload).
7. **Re-read policy differs**: Nomad once at start (SIGHUP only since 2026); cAdvisor every 5 min, with kubelet status every 10 s but a start-time `capacity` in the allocatable arithmetic. Neither re-registers on a hot-plug event; a restart is the supported path. On an immutable appliance with no operator shell, boot-time read matches the lifecycle (CLAUDE.md: converge on boot).
8. **Failure policy differs**: Kubelet fails open to 0/0 (schedules nothing). Nomad logs and continues with zero compute (then everything fails to fit). Neither guesses a capacity silently (modulo the 2020 Nomad fallback). This agrees with `.claude/rules/rust.md` ("never silently absorb a fallible boundary read into a default").

### Options
| | A. Detect at boot | B. Declare in node file | C. Detect + override + reservation |
|---|---|---|---|
| Matches | kubelet/cAdvisor shape | Nomad `cpu_total_compute`/`memory_total_mb` only | Nomad (override + reserved), Talos (non-zero default reserve) |
| Sources of numbers | `/proc/meminfo` MemTotal (or sysinfo), `available_parallelism`/`sched_getaffinity` x 1000m, optional cgroup v2 clamp | `[node] cpu_milli`, `memory_bytes` (already parsed) | both |
| Gives the OS and agent headroom? | No (allocates 100% of RAM to workloads) | Operator picks a number; nothing enforces it | Yes, explicit |
| Failure when detection fails | Typed boot error (preferred) or 0 | n/a | Typed boot error; operator can declare |
| Fits appliance model (no shell) | Yes | Needs a config edit and reboot | Yes |
| Cost | Small | Smallest | Small plus a reserve default to choose |
| Risk | Overcommits RAM against kernel, agent, VMM overhead | Stale if hardware changes; config unread today | Another config surface; precedence rule needed |

### Recommendation (for the user to decide)
**Option C**, because it is the only shape both reference systems converge on and the only one that reserves headroom. Concretely, from the evidence:
- Detect CPU as logical cores x 1000 millicores and memory as `MemTotal`, at boot, once (no MHz).
- Treat `[node] cpu_milli` / `memory_bytes` as an override of the detected total that wins when present (Nomad precedence), and fail with a typed boot error (not 0, not 4000m/8Gi) when detection fails and no override is given.
- Subtract a reservation for the OS, agent and per-VM VMM overhead before the scheduler sees the number (Kubernetes `allocatable` model: publish net, not gross). Talos shows an appliance ships a non-zero default (50m CPU, 384Mi worker memory); the actual amount is a measurement for Overdrive's image and is not derivable from this research.
- Keep the precedence rules explicit so reservations are applied to detected totals; Nomad's treatment of reserved CPU under an override is an unresolved ambiguity (Gap 1) and a pattern to avoid.
Open questions needing user input: whether the reservation is declared in the node file or built into the image; whether a nested Overdrive (VM workload) should clamp to its own cgroup/cpuset; whether detected capacity should be re-read at runtime. Any new config keys or public types are API surface for DESIGN, per CLAUDE.md "Implement to the design".

## Recommendations for Further Research
1. Close Gaps 1-3 by reading Nomad at a release tag and testing `reserved` under `cpu_total_compute`.
2. Measure the actual OS/agent/VMM memory floor on the Overdrive appliance to size a reserve.
3. Check how Overdrive's cgroup layout (`overdrive.slice`) interacts with a clamp-to-cgroup read.

## Full Citations
[1] HashiCorp. "client Block in Agent Configuration". developer.hashicorp.com. https://developer.hashicorp.com/nomad/docs/configuration/client. Accessed 2026-11-30.
[2] HashiCorp. "How Nomad Uses CPUs". https://developer.hashicorp.com/nomad/docs/architecture/cpu. Accessed 2026-11-30.
[3] hashicorp/nomad `main` (latest release v2.1.1, `d0f2104`): `client/fingerprint/cpu.go`, `memory.go`; `client/lib/numalib/{topology,detect_linux,detect_smbios,detect_generic}.go`; `nomad/structs/funcs.go`; `command/agent/agent.go`; `client/client.go`. https://github.com/hashicorp/nomad. Accessed 2026-11-30.
[4] hashicorp/nomad commits `da1235f` (2020), `0bc9796` (2024-08-15), `88fc799` (2026-02-03, #27452). https://github.com/hashicorp/nomad/commits/main/client/fingerprint/cpu.go. Accessed 2026-11-30.
[5] Kubernetes. "Reserve Compute Resources for System Daemons". https://kubernetes.io/docs/tasks/administer-cluster/reserve-compute-resources/. Accessed 2026-11-30.
[6] Kubernetes. "Node-pressure Eviction". https://kubernetes.io/docs/concepts/scheduling-eviction/node-pressure-eviction/. Accessed 2026-11-30 (page truncated; defaults confirmed from [5]).
[7] kubernetes/kubernetes `master`: `pkg/kubelet/cm/{container_manager_linux,node_container_manager_linux}.go`, `pkg/kubelet/cadvisor/util.go`, `pkg/kubelet/nodestatus/setters.go`, `pkg/kubelet/apis/config/v1beta1/defaults.go`. https://github.com/kubernetes/kubernetes. Accessed 2026-11-30.
[8] google/cadvisor tag v0.55.1: `machine/machine.go`, `machine/info.go`, `manager/manager.go`. https://github.com/google/cadvisor. Accessed 2026-11-30.
[9] Sidero Labs. "Talos v1.12 Configuration reference (v1alpha1)". https://docs.siderolabs.com/talos/v1.12/reference/configuration/v1alpha1/config. Accessed 2026-11-30.
[10] siderolabs/talos tag v1.12.0 and `main` (2026-11-27, `40868e5`): `internal/app/machined/pkg/controllers/k8s/kubelet_spec.go`, `pkg/machinery/constants/constants.go`. https://github.com/siderolabs/talos. Accessed 2026-11-30.
[11] siderolabs/talos. "v1.15.0-beta.0" release notes. https://github.com/siderolabs/talos/discussions/14915. Accessed 2026-11-30.
[12] Linux kernel v7.0 (vendored at `vendors/linux`): `fs/proc/meminfo.c:60`; `mm/show_mem.c:75-77`; `mm/memblock.c:2338-2349`; `mm/memcontrol.c:4657-4660`; `kernel/cgroup/cpuset.c:3380-3383`; `kernel/sched/syscalls.c:1272-1290`; `arch/x86/kernel/cpu/proc.c:88-95`; `arch/arm64/kernel/cpuinfo.c:232`; `drivers/cpufreq/cpufreq.c:716,961`.

## Research Metadata
Duration: approx 45 tool turns | Examined: approx 40 pages/files | Cited: 12 source groups | Cross-refs: Nomad (docs vs source vs history), kubelet (docs vs source vs cAdvisor), Talos (two tags) | Confidence: High 60%, Medium 35%, Low 5% | Output: docs/research/orchestration/node-capacity-discovery-talos-nomad-comprehensive-research.md
