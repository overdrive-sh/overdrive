# C4 Diagrams — Overdrive

This file collects per-phase / per-feature C4 diagrams referenced from
`brief.md`, ADRs, and per-feature DESIGN docs. Each section is a
snapshot of the system at the close of a feature; superseded sections
remain for traceability.

## Workload deletion (GH #211, accepted 2026-12-06)

**Accepted** (ADR-0381 to ADR-0389; [feature delta](../../feature/workload-deletion/feature-delta.md)). Level 1 and level 2.

```mermaid
C4Context
  title System Context - workload deletion
  Person(operator, "Operator", "Retires a workload and, on request, its volume")
  System(overdrive, "Overdrive node", "Runs workloads; owns addresses, dataplane and the volume pool")
  Rel(operator, overdrive, "Asks to delete a workload on")
```

```mermaid
C4Container
  title Container Diagram - workload deletion
  Person(operator, "Operator")
  Container(cli, "overdrive workload delete", "Rust CLI", "Sends the delete, streams progress")
  Container(api, "Operator API", "axum", "DELETE /v1/workloads/id; guarded lifecycle transactions")
  ContainerDb(intent, "IntentStore", "redb", "Head, revision rows, declaration")
  Container(wl, "WorkloadLifecycle", "Reconciler", "Deleting branch: ends allocations, plans teardown, completes last")
  Container(svc, "ServiceLifecycle and ServiceMapHydrator", "Reconcilers", "Empty the backend row and purge the dataplane")
  Container(shim, "Action shim", "Rust", "Executes releases, volume reclaim and completion")
  Container(alloc, "VIP and frontend allocators", "Rust", "Report held or free")
  Container(pool, "VolumeBacking", "LVM adapter", "presence, reclaim: claim, zero, remove")
  ContainerDb(obs, "ObservationStore", "redb", "alloc_status, service_backends rows")
  Rel(operator, cli, "Runs")
  Rel(cli, api, "Sends the delete to")
  Rel(api, intent, "Appends the deletion revision to")
  Rel(wl, intent, "Reads the head and declaration from")
  Rel(wl, obs, "Reads in-scope rows from")
  Rel(wl, shim, "Emits stop, release, reclaim and completion actions to")
  Rel(svc, obs, "Writes the empty backend row to")
  Rel(shim, alloc, "Releases addresses in")
  Rel(shim, pool, "Reclaims the volume through")
  Rel(shim, intent, "Commits the completion transaction to")
```

## Operator TCP tunnel (GH #381, design approved)

**Accepted by the user 2026-11-29** (ADR-0372 to ADR-0379; [feature delta](../../feature/operator-tcp-tunnel/feature-delta.md)). Level 1 and level 2 only.

```mermaid
C4Context
  title System Context - operator TCP tunnel
  Person(operator, "Operator", "Runs ssh, scp or herdr from a workstation")
  System(overdrive, "Overdrive node", "Runs VM Services; operator API over HTTPS")
  System_Ext(ssh, "OpenSSH client", "Starts the tunnel as its ProxyCommand")
  System_Ext(guest, "Guest sshd", "Listens on a declared TCP port inside the VM")
  Rel(operator, ssh, "Runs")
  Rel(ssh, overdrive, "Reaches the guest listener through the tunnel verb of")
  Rel(overdrive, guest, "Opens a vsock flow to")
```

```mermaid
C4Container
  title Container Diagram - operator TCP tunnel
  Person(operator, "Operator")
  Container(cli, "overdrive tunnel", "Rust CLI", "Stdio to frames; h1-only client; one connection per process")
  Container(api, "Operator API", "axum over rustls", "GET /v1/workloads/{id}/tunnel upgrade handler")
  Container(sel, "Selection and codec", "Rust, pure", "select_tunnel_allocation, frame codec")
  Container(sup, "TunnelSupervisor", "Rust", "Admits, tracks and cancels sessions; two pumps per session")
  ContainerDb(obs, "ObservationStore", "alloc_status rows", "Running instances of the workload")
  Container(owner, "Guest-flow owner", "Rust", "GuestAllocationDial: resolves the allocation's own lease and dials")
  Container(vm, "VM guest", "Cloud Hypervisor microVM", "Declared TCP listener, e.g. sshd on 22")
  Rel(operator, cli, "Pipes ssh bytes through")
  Rel(cli, api, "Upgrades one HTTPS connection on")
  Rel(api, obs, "Reads Running rows from")
  Rel(api, sel, "Selects the allocation with")
  Rel(api, owner, "Dials the allocation through")
  Rel(api, sup, "Registers the session with")
  Rel(sup, owner, "Reads and writes the guest stream of")
  Rel(owner, vm, "Pairs a host vsock flow with")
```

## Guest public DNS resolution (GH #382, ACCEPTED)

**ACCEPTED** (decisions GPD-1 to GPD-8 approved by the user 2026-11-25; [feature delta](../../feature/guest-public-dns-resolution/feature-delta.md)). Level 1 and level 2 only.

```mermaid
C4Context
  title System Context - guest public DNS resolution
  Person(operator, "Operator", "Deploys VM workloads")
  System(overdrive, "Overdrive node", "Runs VM workloads, answers their DNS at the guest gateway")
  System_Ext(guest, "Guest workload", "Calls getaddrinfo with the gateway as its only nameserver")
  System_Ext(upstream, "Host upstream resolvers", "Resolve public names for the node")
  Rel(operator, overdrive, "Deploys the VM with")
  Rel(guest, overdrive, "Sends DNS queries to")
  Rel(overdrive, upstream, "Forwards non-mesh queries to")
```

```mermaid
C4Container
  title Container Diagram - DNS responder with the non-mesh arm
  Container(guest, "Guest resolver", "libc", "One nameserver: the gateway")
  Container(owner, "Guest-flow owner", "Rust", "Pairs the guest datagram or stream with a host socket to gateway:53")
  Container(resp, "DnsResponder", "Rust", "UDP wildcard and TCP gateway sockets, source-pinned replies")
  Container(cls, "Classifier", "Rust", "Mesh name, unknown platform name, or forwardable")
  Container(idx, "NameIndex", "Rust", "Answers mesh names from service_backends rows")
  Container(fwd, "Forwarder", "Rust", "Budgeted failover, in-flight permits (ADR-0362), owned-range guard")
  Container(owned, "OwnedAddressRanges", "Rust", "The one list of Overdrive-owned address ranges")
  ContainerDb(rc, "Host resolver file", "/etc/resolv.conf", "Nameservers, re-read per forwarded query")
  System_Ext(up, "Host upstream resolvers", "DNS over UDP or TCP")
  Rel(guest, owner, "Sends queries through")
  Rel(owner, resp, "Delivers queries to")
  Rel(resp, cls, "Classifies each question with")
  Rel(resp, idx, "Answers mesh names from")
  Rel(resp, fwd, "Hands forwardable queries to")
  Rel(fwd, rc, "Reads nameservers from")
  Rel(fwd, up, "Exchanges one query per socket with")
  Rel(fwd, owned, "Checks reply addresses against")
```

## Node-local persistent volume

**ACCEPTED** (GH #348; decisions VD-1 to VD-10 (VD-7a to VD-7c) approved by the user on 2026-11-17,
[feature delta](../../feature/node-local-persistent-volume/feature-delta.md)). Level 1 and level 2 only.

```mermaid
C4Context
  title System Context - node-local persistent volume
  Person(operator, "Operator", "Deploys VM workloads")
  System(overdrive, "Overdrive node", "Runs VM workloads, owns the node's disk")
  System_Ext(guest, "Guest workload", "Formats and mounts its volume")
  Rel(operator, overdrive, "Declares a volume with deploy through")
  Rel(overdrive, guest, "Attaches a raw disk to")
```

```mermaid
C4Container
  title Container Diagram - volume path on one node
  Person(operator, "Operator")
  Container(cli, "overdrive CLI", "Rust", "deploy, workload describe")
  Container(cp, "Control plane", "Rust", "Admits the spec, places allocations")
  Container(lc, "WorkloadLifecycle", "Reconciler", "Mints and replaces allocations")
  Container(drv, "VmDriver", "Rust", "ensure, claim wait, launch")
  Container(vmm, "Cloud Hypervisor fork", "Rust", "Opens the volume O_EXCL, second virtio-blk disk")
  ContainerDb(vg, "Volume pool (VG overdrive)", "LVM2 on labelled partition", "One linear logical volume per workload")
  ContainerDb(intent, "IntentStore", "redb", "Workload intent with the volume size")
  Rel(operator, cli, "Runs")
  Rel(cli, cp, "Submits the spec to")
  Rel(cp, intent, "Persists the spec in")
  Rel(lc, intent, "Reads the declared volume from")
  Rel(lc, drv, "Requests a start from")
  Rel(drv, vg, "Creates and activates the volume in")
  Rel(drv, vmm, "Launches with the volume disk")
  Rel(vmm, vg, "Writes the guest's blocks to")
```

## Metal test placement declared on the test

**ACCEPTED — approved by the user, 2026-11-14.** The decisions of feature
`metal-test-placement-attribute` (DDD-1..DDD-18) in
[the feature delta](../../feature/metal-test-placement-attribute/feature-delta.md#wave-design--ref-decisions)
are all approved. Test tooling only; no production runtime component
changes.

### C4 Level 1 — System Context

```mermaid
C4Context
    title Metal test placement — system context
    Person(engineer, "Verification engineer or coding agent", "Adds, renames and runs integration tests")
    System(placement, "Metal test placement tooling", "Declares where each test runs and runs it there")
    System_Ext(nextest, "cargo-nextest", "Selects, retries and reports tests")
    System_Ext(metal, "Metal box", "Native x86_64 KVM host that executes ordinary runs")
    Rel(engineer, placement, "Declares placement on a test and checks it with")
    Rel(engineer, nextest, "Runs tests through the Metal runner with")
    Rel(nextest, placement, "Launches every test attempt through")
    Rel(placement, metal, "Boots guests and namespaces on")
```

### C4 Level 2 — Container

```mermaid
C4Container
    title Metal test placement — containers
    Person(engineer, "Verification engineer or coding agent")
    System_Ext(nextest, "cargo-nextest", "Per-test process model")
    Container_Boundary(repo, "Overdrive repository tooling") {
        Container(macros, "overdrive-testing-macros", "Rust proc-macro", "Expands the placement attribute and writes the placement record")
        Container(testing, "overdrive-testing", "Rust library", "Guest groups and profiles, run_in_guest, lane entry points, shared-guest client and owner core")
        Container(owner, "Shared-guest owner", "Rust binary, one per shared-guest declaration per run", "Boots one guest, runs attached tests one at a time under an exec bound, exits when idle")
        Container(wrapper, "test-wrapper.sh", "bash and python3", "Reads the record and applies the isolation profile")
        Container(lint, "placement-lint", "xtask subcommand", "Lists tests and refuses any without a placement")
        Container(prepare, "guest-kit-prepare", "xtask subcommand", "Builds the kernel module, guest peer and owner binary")
        Container(tests, "Test binaries", "Rust", "Carry one placement record per declared test")
    }
    System_Ext(guest, "Cloud Hypervisor guest", "Disposable microVM of a named group")
    Rel(engineer, macros, "Declares placement with")
    Rel(macros, tests, "Writes the placement record into")
    Rel(tests, testing, "Calls run_in_guest and inside_guest in")
    Rel(nextest, wrapper, "Launches each test attempt through")
    Rel(wrapper, tests, "Reads the record from and execs")
    Rel(testing, owner, "Elects and attaches to")
    Rel(owner, guest, "Boots, execs in and discards")
    Rel(testing, guest, "Boots one per isolated test")
    Rel(lint, wrapper, "Asks to resolve every listed test through")
    Rel(lint, tests, "Reads the records of every listed test in")
    Rel(prepare, owner, "Builds")

## Reconciler convergence guarantees (GH #351, PROPOSED, ADR-0321)

**Proposed; not accepted.** L1 and L2 are unchanged. This L3 shows the control-plane
convergence subsystem with the proposed resync pass.

```mermaid
C4Component
    title Convergence subsystem — proposed resync pass (L3)
    Container_Boundary(serve, "Overdrive serve (control plane)") {
        Component(pass, "Resync pass", "Tokio task", "Asks every reconciler for its managed targets each period and submits them")
        Component(router, "Interest router", "Tokio task", "Submits an evaluation when an accepted observation row changes")
        Component(broker, "Evaluation broker", "BTreeMap, LWW by key", "Collapses submits per reconciler and target; holds eligibility")
        Component(loop, "Convergence loop", "Tokio task, 8 in flight", "Admits evaluations; one per target at a time")
        Component(tick, "Convergence tick", "Rust", "Hydrates, reconciles, persists the View, dispatches actions")
        Component(rec, "Reconcilers", "overdrive-reconcilers", "Declare managed targets; hydrate and reconcile")
        Component(shim, "Action shim", "Rust", "Executes actions against driven ports")
    }
    ComponentDb(stores, "Intent, observation and View stores", "redb", "Hold intent, rows and Views")
    Component(dp, "Dataplane adapter", "aya", "Owns the service maps")
    Rel(pass, rec, "Enumerates managed targets from")
    Rel(rec, stores, "Reads intent and observation through the hydration context")
    Rel(pass, broker, "Submits level evaluations to")
    Rel(router, broker, "Submits edge evaluations to")
    Rel(loop, broker, "Drains eligible evaluations from")
    Rel(loop, tick, "Runs")
    Rel(tick, rec, "Hydrates and reconciles through")
    Rel(tick, shim, "Dispatches actions to")
    Rel(shim, dp, "Programs service backends in")
```

## Native benchmark program (GH #287)

**PROPOSED — not approved by the user.** Decisions DDD-1..DDD-14 of feature
`native-benchmark-program` ([feature delta](../../feature/native-benchmark-program/feature-delta.md#wave-design--ref-decisions-table)).
Developer tooling; no new production runtime component.

### C4 Level 1 — System Context

```mermaid
C4Context
    title Native benchmark program — system context
    Person(engineer, "Verification engineer or coding agent", "Chooses between mechanisms or checks what a primitive costs")
    System(bench, "Native benchmark program", "Declares a boundary and its arms once, measures it under one fixed method, retains raw samples and a report")
    System_Ext(metal, "Metal box", "Native x86_64 KVM host, taken exclusively for a benchmark run")
    System_Ext(overdrive, "Overdrive production composition", "Control plane, VM driver, dataplane, DNS responder and mTLS agent, driven in process")
    Rel(engineer, bench, "Declares and runs benchmarks with")
    Rel(bench, metal, "Runs exclusively on")
    Rel(bench, overdrive, "Drives and observes in process")
    Rel(engineer, metal, "Retrieves retained results from")
```

### C4 Level 2 — Container

```mermaid
C4Container
    title Native benchmark program — containers
    Person(engineer, "Verification engineer or coding agent")
    Container_Boundary(repo, "Overdrive repository tooling") {
        Container(macros, "overdrive-testing-macros", "Rust proc-macro", "Expands overdrive_bench: registers the benchmark and emits its smoke test")
        Container(core, "overdrive-bench", "Rust library and tool binary", "Schedule, statistics, record, report, host eligibility, host clock, BPF statistics hold, runner entry, bench-report")
        Container(families, "overdrive-bench-families", "Rust library and bench target", "Connect-hook, VM-lifecycle, DNS and mTLS families")
        Container(spike, "Spike crate", "Rust, spike-scratch", "A throwaway probe using the same attribute and record schema")
        Container(xtask, "xtask metal run --benchmark", "Rust xtask and bootstrap.sh", "Closed exclusive form that runs the bench target on the Metal host")
        Container(results, "benchmarks/", "Markdown and JSON Lines", "Catalogue, methodology, retained results")
        Container(testing, "overdrive-testing", "Rust library", "Placement registry, netns, veth, VM image fixtures")
    }
    System_Ext(prod, "Production crates", "control-plane, worker, dataplane, cli library")
    System_Ext(metal, "Metal box")
    Rel(engineer, macros, "Declares benchmarks with")
    Rel(macros, core, "Registers declarations in")
    Rel(families, core, "Runs under the protocol of")
    Rel(spike, core, "Runs under the protocol of")
    Rel(families, testing, "Builds fixtures with")
    Rel(families, prod, "Drives in process")
    Rel(xtask, families, "Runs the bench target of")
    Rel(xtask, spike, "Runs the bench target of")
    Rel(xtask, metal, "Holds exclusively")
    Rel(core, results, "Appends the record and writes the report to")
    Rel(engineer, results, "Pulls and reads")
```

### C4 Level 3 — Measurement core

```mermaid
C4Component
    title overdrive-bench — components
    Container_Boundary(core, "overdrive-bench") {
        Component(registry, "Registry", "linkme slice and substrate registry", "Holds declarations; validates the substrate")
        Component(schedule, "Schedule", "pure", "plan(decl, profile, seed): seeded blocks with an A/A control")
        Component(runner, "Runner", "sequential", "Probe, eligibility, statistics, canary, replicates, canary, finish")
        Component(eligibility, "Host eligibility", "HostProbe port", "Compares the host with the pinned list and refuses on a difference")
        Component(stats, "BPF statistics hold", "StatsEnabler port", "Descriptor-scoped enable; reads run count and time")
        Component(clock, "Host clock", "CLOCK_MONOTONIC_RAW", "Stamps every cross-boundary instant")
        Component(analysis, "Analysis", "pure", "Medians, R-7 percentiles, bootstrap interval, Mann-Whitney U, verdict")
        Component(record, "Record", "RecordSink port", "Append-only JSON Lines, typed reader and validator")
        Component(report, "Report", "pure", "Renders the report from a validated record")
    }
    Rel(runner, registry, "Selects the family from")
    Rel(runner, schedule, "Asks for the run order from")
    Rel(runner, eligibility, "Refuses a drifted host through")
    Rel(runner, stats, "Enables statistics through")
    Rel(runner, clock, "Stamps with")
    Rel(runner, record, "Appends lines to")
    Rel(report, analysis, "Computes intervals with")
    Rel(report, record, "Reads a validated record from")
```

## Guest benchmark substrate (GH #362)

**ACCEPTED 2026-11-19** (ADR-0325 to ADR-0333; feature `guest-benchmark-substrate`,
[feature delta](../../feature/guest-benchmark-substrate/feature-delta.md#wave-design--ref-decisions-table)).
Developer tooling; no new production runtime component and no new crate. Extends the
native benchmark program above.

### C4 Level 1 — System Context

```mermaid
C4Context
  title System Context — measuring a component that runs in a workload VM
  Person(marcus, "Marcus", "Platform verification engineer; coding agents run the same commands")
  System(bench, "Benchmark program", "Declares, runs and records a benchmark; now also in a guest")
  System_Ext(metal, "Native Metal host", "Exclusive, non-virtualized x86_64 host with the pinned settings")
  Rel(marcus, bench, "runs the benchmark form of")
  Rel(bench, metal, "takes exclusive admission on")
```

### C4 Level 2 — Container, one guest benchmark run

```mermaid
C4Container
  title Container — a guest benchmark run on the Metal host
  Person(marcus, "Marcus", "Runs the benchmark form, pulls the result")
  System_Boundary(metal, "Native Metal host (exclusive admission, no nesting)") {
    Container(runner, "Benchmark process", "overdrive-bench, overdrive-bench-families", "Checks the host, runs replicates, writes the record")
    Container(kit, "Guest kit", "overdrive-testing", "Builds the image, launches the guest through CloudHypervisorVmm, plays the node beacon")
    Container(vmm, "Cloud Hypervisor", "VMM process", "Runs one guest at a time")
    Container(init, "overdrive-init", "PID 1 in the guest, production binary", "Guest flow owner over the ovd_fwd forwarder")
    Container(peer, "overdrive-guest-peer", "Static release program in the guest", "Plays flow peer and application, stamps samples on the guest clock")
    ContainerDb(results, "Result directory", "benchmarks/results/family/run-id", "record.jsonl, report.md, artifacts")
  }
  Rel(marcus, runner, "starts through the Metal benchmark form")
  Rel(runner, kit, "asks to run a program in a fresh guest")
  Rel(kit, vmm, "launches and ends")
  Rel(vmm, init, "boots")
  Rel(kit, init, "answers READY and sends EXEC to")
  Rel(init, peer, "execs as the operator command")
  Rel(peer, init, "opens flows to the inbound port of")
  Rel(peer, kit, "prints a framed series block on the console read by")
  Rel(runner, results, "appends the record and the console to")
  Rel(marcus, results, "pulls and reads")
```

## VM lifecycle responsiveness (#283/#260)

**APPROVED, 2026-09-10; independent DESIGN review APPROVED; user ratification APPROVED.**
[Review iteration 2](../../feature/vm-lifecycle-latency/design/review.md#iteration-2--remediation-re-review)
approved the proposal. The user ratified the design on 2026-09-10;
implementation and native validation remain outstanding.
[ADR-0102](adr-0102-bounded-convergence-evaluation-ownership.md) and
[ADR-0103](adr-0103-responsive-vm-stop-and-guest-supervision.md).
The deployment topology is unchanged; the approved ownership/concurrency
changes live inside existing processes.

### C4 Level 1 — System Context

```mermaid
C4Context
    title VM lifecycle responsiveness — system context (approved design)
    Person(operator, "Operator", "Deploys and stops VM Jobs and Services")
    System(overdrive, "Overdrive", "Runs and observes isolated workloads")
    System_Ext(consumer, "Service client", "Uses the declared Service endpoint")
    System_Ext(artifacts, "Operator artifact storage", "Supplies kernel and rootfs images")
    Rel(operator, overdrive, "Submits intent and observes lifecycle through CLI/HTTPS")
    Rel(consumer, overdrive, "Calls declared Service endpoints")
    Rel(overdrive, artifacts, "Reads declared boot artifacts")
```

### C4 Level 2 — Container

```mermaid
C4Container
    title VM lifecycle responsiveness — existing deployment containers (approved design)
    Person(operator, "Operator")
    System_Boundary(platform, "Overdrive node and managed guest") {
        Container(cli, "Overdrive CLI", "Rust executable", "Submits intent and renders observations")
        Container(serve, "Overdrive serve", "Rust / Tokio", "Owns bounded evaluation execution, drivers and exit observers")
        ContainerDb(store, "Existing node stores", "redb and existing stores", "Persist intent, observations and typed Views")
        Container(vmm, "Cloud Hypervisor", "Native process", "Runs one VM and reports host process exit")
        Container(init, "Guest overdrive-init", "Static Rust PID 1", "Owns one control stream and workload process group")
        Container(workload, "Guest workload", "Operator command and descendants", "Serves requests or completes a Job")
    }
    System_Ext(kernel, "Host Linux/KVM", "Provides virtualization and host resource effects")
    Rel(operator, cli, "Deploys, stops and describes workloads")
    Rel(cli, serve, "Writes intent and reads observations over HTTPS")
    Rel(serve, store, "Commits intent, Views and lifecycle observations")
    Rel(serve, vmm, "Creates and awaits termination through Vmm")
    Rel(vmm, kernel, "Executes VM through KVM")
    Rel(vmm, init, "Boots the guest PID 1")
    Rel(serve, init, "Sends EXEC and SHUTDOWN on the accepted vsock session")
    Rel(init, serve, "Reports READY and direct-child EXIT on that session")
    Rel(init, workload, "Starts, signals and reaps the workload group")
```

READY, allocation Running and Service Stable retain their separate owners.
The host reaper's process exit and cleanup evidence do not become new health
states. Broker target leases preserve existing workload Views and do not make
the convergence owner the sole terminal-row publisher.

## Driver-neutral allocation replacement (GH #284 corrective proposal)

**Corrective DESIGN ratified by the user on 2026-09-13 as P-105-1 through
P-105-7, including P-105-4A, P-105-5A and P-105-6A. Final review iteration 2
accepted this topology but returned `CHANGES_REQUESTED` on the complete DESIGN;
F-03…F-06 were remediated afterward without a third review under the user's
two-cycle cap. Explicit user disposition remains required, so this is not
accepted implementation authority.**
[ADR-0105](adr-0105-driver-neutral-allocation-replacement-identity.md),
[ADR-0106](adr-0106-successor-creation-does-not-wait-for-predecessor-cleanup.md),
[ADR-0108](adr-0108-durable-reservation-consumes-successor-allocation-identity.md),
[ADR-0109](adr-0109-replacement-requires-terminal-predecessor-handoff.md), and the
canonical `docs/feature/vm-recreation-allocation-id-reuse/feature-delta.md`
supersede ADR-0104's rejected VM-only boundary only after explicit user
disposition of the final review.
[ADR-0107](adr-0107-successor-identity-consumption-follows-successor-owned-effect.md)
is withdrawn before acceptance.
The existing topology stays. Automatic replacement uses existing
`RestartAllocation` as predecessor `alloc_id` → fresh successor `spec.alloc`
for every driver; successor creation does not wait for exact-old cleanup;
legacy Exec follows the contract until GH #293 removes it.

### C4 Level 1 — System Context

```mermaid
C4Context
    title Driver-neutral allocation replacement — GH #284 corrective proposal
    Person(operator, "Platform operator", "Declares and observes workloads")
    System(overdrive, "Overdrive node", "Owns workload policy, physical allocations and replacement ordering")
    System_Ext(host, "Linux host", "Runs process and microVM allocation effects")
    System_Ext(guest, "MicroVM-family guest", "Runs VM, unikernel or sandboxed workload payloads")
    Rel(operator, overdrive, "deploys, restarts and describes workloads through")
    Rel(overdrive, host, "creates and cleans allocation-scoped effects on")
    Rel(overdrive, guest, "starts and supervises physical executions through")
    Rel(guest, overdrive, "reports execution outcomes to")
```

### C4 Level 2 — Container

```mermaid
C4Container
    title Driver-neutral predecessor-to-successor replacement
    Person(operator, "Platform operator", "Declares and observes workloads")
    Container(cli, "overdrive CLI", "Rust client", "Submits HTTPS commands and renders retained allocation rows")
    System_Boundary(node, "Overdrive node") {
        Container(serve, "overdrive serve control plane", "Rust/Axum", "Handles operator HTTP requests and writes workload intent")
        Container(runtime, "Convergence runtime", "Rust/Tokio", "Persists Views before dispatch and owns complete evaluations")
        Container(recon, "WorkloadLifecycle", "Rust reconciler", "Selects predecessor, policy and fresh successor without driver discrimination")
        Container(shim, "Action shim", "Rust component", "Creates the successor without waiting for exact-old cleanup")
        Container(registry, "DriverRegistry", "Rust core value", "Routes supplied specs to execution adapters")
        Container(exec, "ExecDriver", "Legacy Rust adapter", "Runs allocation-scoped processes until GH #293 removal")
        Container(vm, "VmDriver", "Rust adapter", "Runs allocation-scoped microVM executions and capabilities")
        Container(reclaim, "VmReclamation", "Rust reconciler", "Disposes exact predecessor VM residue")
        Container(vmhost, "VmHostState", "Rust driven port + host adapter", "Observes and removes exact allocation-keyed VM residue")
        ContainerDb(intent, "IntentStore", "redb", "Stores stable workload intent and generation")
        ContainerDb(view, "WorkloadLifecycle ViewStore", "CBOR/redb", "Durably consumes issued IDs and stores candidate policy inputs")
        ContainerDb(obs, "ObservationStore", "redb/Sim", "Retains rows and bounded occurrences per physical AllocationId")
    }
    System_Ext(host, "Linux host", "cgroups, netns/veth/TAP, files, sockets, KVM and processes")
    Rel(operator, cli, "invokes workload commands through")
    Rel(cli, serve, "submits deploy/restart and reads status over HTTPS from")
    Rel(serve, intent, "commits workload intent/generation to")
    Rel(serve, runtime, "runs convergence through")
    Rel(runtime, intent, "hydrates desired workload state from")
    Rel(runtime, obs, "hydrates actual allocation state from")
    Rel(runtime, recon, "hydrates and invokes")
    Rel(recon, view, "returns consumed successor reservation and candidate policy inputs for")
    Rel(runtime, view, "fsyncs before dispatch to")
    Rel(recon, shim, "emits predecessor plus fresh-successor RestartAllocation to")
    Rel(shim, registry, "starts successor and later addresses predecessor cleanup through")
    Rel(registry, exec, "routes legacy process specs to")
    Rel(registry, vm, "routes microVM-family specs to")
    Rel(shim, host, "creates successor effects before one exact-old cleanup attempt on")
    Rel(shim, obs, "retains predecessor and publishes fresh successor in")
    Rel(obs, recon, "feeds retained predecessor/current rows back to")
    Rel(obs, reclaim, "provides old VM allocation terminality to")
    Rel(reclaim, vmhost, "hydrates exact old-ID host facts from")
    Rel(reclaim, shim, "emits exact old-ID reclaim/disposal actions to")
    Rel(shim, vmhost, "kills or discards exact old-ID host state through")
    Rel(vmhost, host, "removes old-ID cgroup, run-dir and recorded clone state from")
```

The predecessor and successor are ratified as separate physical identities and
publish at separate allocation keys. WorkloadLifecycle chooses and durably
reserves the pair without driver policy. The action shim completes the
successor outcome before one exact-old cleanup attempt through existing ports,
and successor error remains primary if both outcomes fail. VmReclamation may
dispose exact-old VM residue independently. No component-level diagram is
needed because the design creates no component; the feature delta owns the
exact component contracts.

---

## Phase 2.1 — eBPF Dataplane Containers

**Source:** `docs/feature/phase-2-aya-rs-scaffolding/design/architecture.md`
**ADR:** ADR-0038
**Date:** 2026-05-04

### C4 Level 1 — System Context

```mermaid
C4Context
  title System Context — Overdrive (Phase 2.1 — eBPF dataplane scaffolding)

  Person(engineer, "Platform Engineer (Ana)", "Writes core-plane logic; runs `cargo dst` and `cargo xtask bpf-build`")
  System(overdrive, "Overdrive node", "Single binary — control plane + worker + dataplane (Phase 2.1: dataplane crate scaffolded with no-op XDP)")
  System_Ext(kernel, "Linux kernel", "BPF subsystem — XDP/TC hooks, BPF maps, BPF_PROG_TEST_RUN syscall (pinned Linux 7.0 appliance kernel — ADR-0068)")
  System_Ext(ci, "CI", "GitHub Actions — runs xtask gates incl. `bpf-build` + `bpf-unit` + `integration-test vm`")
  System_Ext(fs, "Local filesystem (redb + cgroupfs)", "redb for IntentStore + LocalObservationStore; /sys/fs/cgroup for workload isolation")

  Rel(engineer, overdrive, "Runs `cargo xtask bpf-build` + `bpf-unit`; `cargo xtask integration-test vm latest` via Lima")
  Rel(engineer, ci, "Pushes PRs to")
  Rel(ci, overdrive, "Runs `cargo xtask {dst, dst-lint, bpf-build, bpf-unit, integration-test vm}`")
  Rel(overdrive, kernel, "Loads BPF programs; reads/writes BPF maps; receives kernel events", "via aya / bpf(2) syscalls")
  Rel(overdrive, fs, "Persists intent + observation to")
```

### C4 Level 2 — Container

```mermaid
C4Container
  title Container Diagram — Overdrive (post Phase 2.1 — eBPF scaffolding)

  Person(engineer, "Platform Engineer (Ana)")

  Container_Boundary(workspace, "Overdrive workspace (10 crates + xtask)") {
    Container(core, "overdrive-core", "Rust crate (class: core)", "Ports + newtypes + aggregates + Reconciler trait + Dataplane trait")
    Container(scheduler, "overdrive-scheduler", "Rust crate (class: core)", "Pure-fn `schedule(...)`")
    Container(store_local, "overdrive-store-local", "Rust crate (class: adapter-host)", "LocalStore + LocalObservationStore (redb)")
    Container(host, "overdrive-host", "Rust crate (class: adapter-host)", "SystemClock, OsEntropy, TcpTransport")
    Container(worker, "overdrive-worker", "Rust crate (class: adapter-host)", "ExecDriver + workload-cgroup mgmt + node_health writer")
    Container(sim, "overdrive-sim", "Rust crate (class: adapter-sim)", "Sim* adapters incl. SimDataplane + seeded DST harness")
    Container(ctrl, "overdrive-control-plane", "Rust crate (class: adapter-host)", "Axum router + ReconcilerRuntime + ActionShim + JobLifecycle")
    Container(cli, "overdrive-cli", "Rust binary (class: binary)", "`overdrive` CLI + `serve` composition root")
    Container(xtask, "xtask", "Rust binary (class: binary)", "cargo xtask — incl. NEW `bpf-build`, filled-in `bpf-unit` + `integration-test vm`")

    Container(bpf, "overdrive-bpf  [NEW]", "Rust crate (class: binary, target: bpfel-unknown-none, #![no_std])", "Kernel-side eBPF programs. Phase 2.1: one no-op XDP `xdp_pass` + `LruHashMap<u32,u64>` packet counter. Compiles to ELF object at `target/bpf/overdrive_bpf.o`.")
    Container(dataplane, "overdrive-dataplane  [NEW]", "Rust crate (class: adapter-host)", "Userspace BPF loader. EbpfDataplane impl of Dataplane trait. Embeds BPF object via include_bytes!. Stub method bodies (Ok(())/empty Vec) deferred to #24/#25/#27.")
  }

  ContainerDb(redb_file, "redb file", "On-disk ACID KV")
  ContainerDb(bpf_obj, "BPF object", "ELF at target/bpf/overdrive_bpf.o")
  System_Ext(kernel, "Linux kernel BPF subsystem", "/sys/fs/bpf, bpf(2) syscalls, XDP hook on `lo`")
  System_Ext(ci, "CI pipeline")

  Rel(engineer, xtask, "Runs `cargo xtask bpf-build / bpf-unit / integration-test vm`")
  Rel(engineer, cli, "Runs `overdrive ...`")
  Rel(ci, xtask, "Invokes per-PR (incl. NEW bpf-build + bpf-unit + integration-test vm latest)")

  Rel(xtask, bpf, "Compiles via `cargo build --target bpfel-unknown-none`; copies ELF to stable path")
  Rel(xtask, bpf_obj, "Writes (bpf-build); reads (integration-test vm)")
  Rel(xtask, dataplane, "Runs `cargo nextest run -p overdrive-dataplane` for host-side tests")

  Rel(dataplane, core, "Implements Dataplane port from")
  Rel(dataplane, bpf_obj, "Reads at compile time via include_bytes! (build.rs guards artifact presence)")
  Rel(dataplane, kernel, "Loads BPF programs; attaches XDP to `lo`; reads BPF maps via bpftool / aya map API")

  Rel(ctrl, core, "Implements handlers against ports")
  Rel(ctrl, store_local, "Reads/writes intent + observation")
  Rel(worker, kernel, "ExecDriver + cgroup mgmt")
  Rel(host, core, "Implements Clock/Entropy/Transport ports")
  Rel(scheduler, core, "Pure-fn helper for JobLifecycle reconciler")
  Rel(store_local, redb_file, "ACID transactions to")

  Rel(cli, ctrl, "Composition root: instantiates control plane (when role includes control-plane)")
  Rel(cli, worker, "Composition root: instantiates worker (when role includes worker)")
  Rel(cli, dataplane, "Composition root: future — `EbpfDataplane::new` instantiated alongside worker; #24+ wires Arc<dyn Dataplane> into control plane")
```

L3 (component diagram) is intentionally skipped for Phase 2.1 — the
loader is a single struct with three trait methods (two no-ops) and
component decomposition would not add information. L3 becomes
warranted around #25 (SERVICE_MAP) when the loader gains map-update,
flow-event-consumer, and attachment-state components.

---

## Phase 2.2 — Dataplane component diagram (Mermaid)

**Source:** `docs/feature/phase-2-xdp-service-map/design/architecture.md`
**ADRs:** ADR-0040 (three-map split + HASH_OF_MAPS), ADR-0041
(weighted Maglev + REVERSE_NAT + endianness), ADR-0042
(`ServiceMapHydrator` reconciler).
**Date:** 2026-05-05

C4 Level 1 (System Context) and Level 2 (Container) are unchanged
from Phase 2.1 — `overdrive-bpf` and `overdrive-dataplane` are
already on the L2 from #23 (ADR-0038); no new crates ship in this
phase.

L3 becomes warranted now: the loader gains real-program
attachment, four typed BPF map handles, the HASH_OF_MAPS atomic
swap primitive, and the userspace Maglev permutation generator.
The hydrator reconciler is a new component on the control-plane
side that drives the dataplane port body via a new typed Action.

### C4 Level 3 — Dataplane subsystem (Phase 2.2)

```mermaid
C4Component
  title Component Diagram — Dataplane subsystem (Phase 2.2)

  Container_Boundary(ctrl, "overdrive-control-plane (adapter-host)") {
    Component(hydrator, "ServiceMapHydrator", "Reconciler impl (NEW — ADR-0042)", "sync `reconcile`; per-target keying on ServiceId; View persists RetryMemory inputs (attempts, last_failure_seen_at) NOT deadlines per development.md")
    Component(hydrate, "AnyReconciler::hydrate_desired/_actual", "async fn (ADR-0036)", "hydrate_desired reads `service_backends` rows; hydrate_actual reads the programmed-map fingerprint through ProgrammedServiceView (ADR-0324)")
    Component(svc_shim, "action_shim::dataplane_update_service::dispatch", "async fn (ADR-0042)", "Consumes Action::DataplaneUpdateService; calls Dataplane::update_service; on failure logs dataplane.update_service.failed; writes no row")
  }

  Container_Boundary(dataplane, "overdrive-dataplane (adapter-host)") {
    Component(ebpf_dp, "EbpfDataplane", "impl Dataplane (Phase 2.1 stubs → real impl)", "update_service(service_id, vip, backends) — Q-Sig=A three explicit args")
    Component(loader, "loader (aya::Bpf)", "Rust module", "Loads ELF; XDP attach for xdp_service_map; TC egress attach for tc_reverse_nat (Q2=A)")
    Component(swap, "swap.rs", "Rust module (NEW — Slice 03)", "Atomic HASH_OF_MAPS outer-map fd replacement — zero-drop primitive (ASR-2.2-01)")
    Component(maglev_userspace, "maglev/{permutation,table}", "Rust modules (NEW — Slice 04)", "Eisenbud permutation + weighted multiplicity expansion in deterministic BTreeMap order")
    Component(svc_handle, "ServiceMapHandle", "typed map handle (NEW — Slice 02)", "BPF_MAP_TYPE_HASH_OF_MAPS; outer key (ServiceVip, u16 port)")
    Component(backend_handle, "BackendMapHandle", "typed map handle", "BPF_MAP_TYPE_HASH; key BackendId; max_entries=65_536")
    Component(maglev_handle, "MaglevMapHandle", "typed map handle", "BPF_MAP_TYPE_HASH_OF_MAPS; outer key ServiceId; inner ARRAY size=MaglevTableSize")
    Component(reverse_handle, "ReverseNatMapHandle", "typed map handle", "BPF_MAP_TYPE_HASH; key ReverseKey; value OriginalDest; max_entries=1_048_576")
    Component(drop_handle, "DropCounterHandle", "typed map handle", "BPF_MAP_TYPE_PERCPU_ARRAY; index DropClass; 6 slots (Q7=B)")
  }

  Container_Boundary(bpf, "overdrive-bpf (binary, target bpfel-unknown-none, #![no_std])") {
    Component(xdp_prog, "xdp_service_map", "XDP program", "Forward path: sanity prologue → SERVICE_MAP → MAGLEV_MAP → BACKEND_MAP → DNAT → REVERSE_NAT_MAP write")
    Component(tc_prog, "tc_reverse_nat", "TC egress program (NEW — Slice 05)", "Reverse path: REVERSE_NAT_MAP lookup → DNAT rewrite + checksum recompute")
    Component(sanity, "shared::sanity", "#[inline(always)] helpers (NEW — Slice 06; Q3=C)", "Pre-SERVICE_MAP packet-shape checks; reverse_key_from_packet / original_dest_to_wire (endianness conversion site — ADR-0041)")
  }

  Container(core, "overdrive-core::reconciler", "Reconciler trait (ADR-0035); AnyReconciler/AnyState extended with ServiceMapHydrator variant; Action enum extended with DataplaneUpdateService variant (NEW)")
  Container(core_id, "overdrive-core::id + overdrive-core::dataplane", "Newtypes: ServiceVip, ServiceId, BackendId (NEW); MaglevTableSize, DropClass (NEW dataplane/ module)")
  Container(intent, "IntentStore (LocalIntentStore)", "redb-backed; service-related intent keys")
  Container(obs, "ObservationStore (LocalObservationStore)", "redb-backed; service_backends rows")
  Container(view_redb, "ViewStore redb file", "<data_dir>/reconcilers/memory.redb; service-map-hydrator table; CBOR blob via ciborium")
  System_Ext(kernel, "Linux kernel BPF subsystem", "bpf(2) syscalls; XDP hook on iface; TC egress qdisc; HASH_OF_MAPS atomic outer-fd replace")

  Rel(hydrate, obs, "Reads service_backends rows")
  Rel(hydrator, core, "Implements Reconciler trait against; emits Action::DataplaneUpdateService (NEW variant)")
  Rel(hydrator, core_id, "Uses ServiceVip / ServiceId / BackendId / MaglevTableSize / DropClass newtypes")
  Rel(hydrator, view_redb, "Runtime persists ServiceMapHydratorView (RetryMemory inputs) via RedbViewStore (ADR-0035)")
  Rel(svc_shim, ebpf_dp, "Calls update_service(service_id, vip, backends) on Arc<dyn Dataplane>")

  Rel(ebpf_dp, loader, "Owns aya::Bpf loader; attaches XDP + TC programs")
  Rel(ebpf_dp, swap, "Calls atomic HASH_OF_MAPS swap on backend-set change")
  Rel(ebpf_dp, maglev_userspace, "Generates Maglev permutation table for new MAGLEV_MAP inner array")
  Rel(ebpf_dp, svc_handle, "Writes inner-map fd to SERVICE_MAP outer (atomic)")
  Rel(ebpf_dp, backend_handle, "Inserts/removes BackendEntry rows")
  Rel(ebpf_dp, maglev_handle, "Writes inner-map fd to MAGLEV_MAP outer (atomic)")
  Rel(ebpf_dp, reverse_handle, "Read-only from userspace (kernel-side write only); cleanup on service teardown")
  Rel(ebpf_dp, drop_handle, "Read-only from userspace (kernel-side increments only); userspace sums per-CPU at read time")

  Rel(loader, kernel, "bpf(2) syscalls; XDP attach to iface; TC egress qdisc attach")
  Rel(xdp_prog, sanity, "Calls reverse_key_from_packet (endianness conversion); calls sanity-prologue helpers")
  Rel(xdp_prog, svc_handle, "Looks up (vip, port) → inner_map_fd")
  Rel(xdp_prog, maglev_handle, "Looks up ServiceId → MaglevTableSize-sized BackendId array")
  Rel(xdp_prog, backend_handle, "Looks up BackendId → BackendEntry")
  Rel(xdp_prog, reverse_handle, "Writes ReverseKey → OriginalDest on forward path")
  Rel(xdp_prog, drop_handle, "Increments per-class counter on drop")
  Rel(tc_prog, reverse_handle, "Looks up ReverseKey → OriginalDest on reverse path")
  Rel(tc_prog, sanity, "Calls original_dest_to_wire (endianness conversion)")
```

The diagram makes three architectural properties visually explicit:

1. **Hydrator → Action → shim → Dataplane → programmed map → next
   tick** — the convergence loop closes by reading the programmed
   service map back through `ProgrammedServiceView` (ADR-0324), NOT
   via deriving `actual` from the last-emitted action. A failed
   dispatch is a `dataplane.update_service.failed` log event; there
   is no result row.
2. **Three keyed maps, three typed handles, three different keys**
   — `(ServiceVip, u16 port)` for SERVICE_MAP, `ServiceId` for
   MAGLEV_MAP, `BackendId` for BACKEND_MAP (Drift 3 correction per
   ADR-0040). No type confusion at compile time.
3. **One conversion site for endianness** — wire packets go through
   `shared::sanity::reverse_key_from_packet` and back through
   `original_dest_to_wire`; map storage is host-order everywhere
   else (per ADR-0041). Tier 2 BPF unit roundtrip + userspace
   proptest gate the contract.

---

## Phase 1 — Service VIP Allocator component diagram (Mermaid)

**Source:** `docs/feature/service-vip-allocator/design/wave-decisions.md` + ADR-0049
**ADR:** ADR-0049 (relates to ADR-0046, ADR-0042, ADR-0047, ADR-0048, ADR-0019, ADR-0013)
**Date:** 2026-05-14

System Context (L1) and Container (L2) inherit from prior phases
unchanged — the allocator introduces no new external actors and no
new containers (the primitive is internal to `overdrive-dataplane`).
Only L3 is new here.

### C4 Level 3 — Service VIP Allocator subsystem (Phase 1)

```mermaid
C4Component
  title Component Diagram — Service VIP Allocator subsystem (Phase 1)

  Person(operator, "Platform Engineer (Maya)", "Submits Service specs via `overdrive job submit`")

  Container_Boundary(ctrl, "overdrive-control-plane (adapter-host)") {
    Component(admit, "Admission Handler", "axum handler (EXTENDED — §64, §66)", "Operator-supplied `vip` is rejected at TOML parse via #[serde(deny_unknown_fields)] with named guidance (Listener has no vip field per §66 — 2026-05-14 amendment). Admission handler computes spec_digest over the operator-input ServiceSpec, calls ServiceVipAllocator::allocate(spec_digest), and writes the spec AS-IS (no listener.vip projection — allocator memo is the durable record per §67a).")
    Component(wl_recon, "WorkloadLifecycle reconciler", "Reconciler impl (EXTENDED — §65)", "sync `reconcile` (ADR-0035 contract); View gains `released_for_terminal: BTreeSet<ServiceSpecDigest>` (input — past emissions); emits Action::ReleaseServiceVip on terminal-state observation.")
    Component(vip_shim, "action_shim::release_service_vip::dispatch", "fn (NEW — §70)", "Consumes Action::ReleaseServiceVip; calls ServiceVipAllocator::release(&spec_digest); idempotent.")
    Component(boot_probe, "Composition root", "fn (EXTENDED — §71)", "Wires Arc<ServiceVipAllocator>; calls bulk_load() → probe() → use. Refuses to start on AllocatorBootError → health.startup.refused.")
  }

  Container_Boundary(dp, "overdrive-dataplane (adapter-host)") {
    Boundary(allocs, "allocators/ (NEW module — §63; post 2026-05-14 amendment: two concrete allocators, no shared trait)") {
      Component(backend_alloc, "BackendIdAllocator", "Concrete struct (RELOCATED from src/allocator.rs — body untouched)", "ADR-0046 primitive. Process-local, no persistence — re-hydrated by ServiceMapHydrator (ADR-0042). API signature-stable from old location. Memo + monotonic counter; no slot reuse on release.")
      Component(vip_alloc, "ServiceVipAllocator", "Concrete struct (NEW — NOT generic)", "In-memory: BTreeMap<ServiceSpecDigest, ServiceVip> memo + monotonic counter + VipRange. Same shape as BackendIdAllocator (no slot reuse on release) but no shared trait. Returns ServiceVipAllocatorError::Exhausted on capacity.")
      Component(shim, "PersistentServiceVipAllocator", "Concrete struct (NEW — wraps ServiceVipAllocator)", "parking_lot::Mutex<ServiceVipAllocator> + Arc<dyn IntentStore>. Write-through fsync-then-memory (ADR-0035 § Step ordering 7→8). bulk_load() + probe() at boot (§71). AC-02 persistence.")
      Component(vip_range, "VipRange", "struct (NEW — §68)", "Ipv4Net CIDR list + BTreeSet<Ipv4Addr> reserved. Built from `[dataplane.vip_allocator]` TOML at boot. capacity() validated > 0 by probe.")
    }
    Component(hydrator, "ServiceMapHydrator", "Reconciler impl (input source updated — §67a)", "Reads allocated VIP via ServiceVipAllocator::get(&spec_digest) (post 2026-05-14 amendment: not from spec.listener.vip — that field is removed; allocator memo IS the source of truth). Passes to Dataplane::update_service. NOT a writer of allocator state — downstream consumer only. ADR-0042's contract unchanged.")
  }

  Container_Boundary(corebox, "overdrive-core") {
    Component(vip_newtype, "id::ServiceVip(Ipv4Addr)", "Newtype (CONSOLIDATED — §67)", "IPv4-only canonical declaration; duplicate at aggregate/workload_spec.rs:360 deleted in same commit. Newtype completeness preserved.")
    Component(action, "reconciler::Action", "enum (EXTENDED — §70)", "New variant ReleaseServiceVip { spec_digest, correlation }. Exhaustive-match shape preserved (ADR-0023).")
    Component(envelope, "dataplane::ServiceVipAllocatorEntryEnvelope", "rkyv envelope (NEW — §69)", "Codec-internal per ADR-0048 § Layer 1; V1(ServiceVipAllocatorEntryV1) variant — ServiceVip-specific (BackendId never persists; no generic envelope). Codec module on ServiceVipAllocatorEntry: archive_for_store / from_store_bytes.")
    Component(intent_trait, "traits::IntentStore", "Port trait (REUSE AS-IS)", "Bytes-passthrough surface; new `allocator_entries` redb table used by PersistentServiceVipAllocator.")
  }

  ContainerDb(intent_db, "IntentStore redb file", "On-disk ACID KV; new `allocator_entries` table — key=spec_digest, value=ServiceVipAllocatorEntryEnvelope archived bytes (ServiceVip-only — BackendId does not persist)")
  Container(config, "Operator config (TOML)", "~/.overdrive/config + node config", "NEW [dataplane.vip_allocator] subsection: ranges = [CIDR list], reserved = [Ipv4Addr list] (§68). Required — boot fails with typed VipAllocatorConfigError::Missing if absent.")

  Rel(operator, admit, "POST /v1/jobs/{id} (Service spec)", "HTTPS")

  Rel(admit, vip_alloc, "Calls allocate(spec_digest) → ServiceVip", "SYNC at submit-time (§64)")
  Rel(admit, vip_alloc, "Calls get(&spec_digest) at submit-echo render time", "READ (§67a)")
  Rel(admit, intent_trait, "Writes admitted spec AS-IS via IntentStore.put (no vip projection per §66)")

  Rel(boot_probe, vip_alloc, "Wires Arc<ServiceVipAllocator> at composition root")
  Rel(boot_probe, config, "Deserialises [dataplane.vip_allocator] block")

  Rel(shim, vip_alloc, "Wraps under parking_lot::Mutex; delegates allocate/release/get")
  Rel(shim, intent_trait, "Write-through fsync-then-memory (§63)")
  Rel(shim, envelope, "Encodes/decodes persisted state via ServiceVipAllocatorEntry::archive_for_store / from_store_bytes")
  Rel(vip_alloc, vip_range, "Holds VipRange directly (no T::Range generic)")
  Rel(vip_range, vip_newtype, "Iterates Ipv4Addr → ServiceVip via VipRange::nth")

  Rel(wl_recon, action, "Emits Action::ReleaseServiceVip on terminal observation")
  Rel(vip_shim, action, "Consumes Action::ReleaseServiceVip")
  Rel(vip_shim, vip_alloc, "Calls release(&spec_digest)", "IDEMPOTENT (§65)")

  Rel(hydrator, vip_alloc, "Reads allocated VIP via get(&spec_digest) at hydrate time (§67a — post 2026-05-14 amendment)")
  Rel(hydrator, intent_trait, "Reads ServiceSpec (operator-input — no vip field per §66)")

  Rel(intent_trait, intent_db, "redb ACID transactions")
  Rel(config, boot_probe, "Parsed at boot")
```

The diagram makes five architectural properties visually explicit:

1. **Persistence is a structural boundary** *(amended 2026-05-14)* —
   `BackendIdAllocator` lives directly in `allocators/backend_id.rs`
   with no IntentStore edge (re-hydrates via ServiceMapHydrator);
   `ServiceVipAllocator` is wrapped by concrete
   `PersistentServiceVipAllocator` which holds the
   `Arc<dyn IntentStore>` edge. Persistence is enforced via concrete
   wrapping, not via a generic `IntentBackedAllocator<T>` shim — the
   prior generic shape was rejected during DELIVER step 01-01 (see
   ADR-0049 § Considered alternatives → Alt-0). The
   "compile-time-must-persist vs compile-time-cannot-persist"
   distinction remains a type-level shape: the wrapper exists OR it
   doesn't; the wrapping is concrete.
2. **Submit-time allocation is the single source of VIP truth** —
   the admission handler is the only writer of the allocator;
   the allocator's `allocator_entries` redb table IS the durable
   record of the assignment (post 2026-05-14 amendment — §67a:
   `Listener` has no `vip` field; the spec does not carry the
   assigned VIP). `ServiceMapHydrator` (downstream consumer) reads
   the allocated VIP via `ServiceVipAllocator::get(&spec_digest)`
   directly. The intent-vs-observation split is preserved
   (allocation IS intent — allocator memo lives in IntentStore).
3. **Reclamation rides the existing reconciler primitive** —
   `WorkloadLifecycle` emits `Action::ReleaseServiceVip`; the
   action-shim arm dispatches; no new orchestration surface. The
   reconciler View carries the *inputs* (`released_for_terminal`
   set of past emissions), not a derived deadline per
   `development.md` § "Persist inputs, not derived state".
4. **Earned Trust at composition root** — `bulk_load()` runs
   `probe()` before the allocator is exposed to any caller. Three
   enforcement layers per principle 12: subtype (`probe()` on the
   trait), structural (xtask AST scanner verifies probe-call
   ordering), behavioural (CI gold-test with
   CIDR-too-small-for-persisted-state fixture).
5. **One canonical `ServiceVip`** — the consolidation to
   `overdrive-core::id::ServiceVip(Ipv4Addr)` makes the `Token`
   impl unambiguous. The previously-duplicate declaration at
   `aggregate/workload_spec.rs:360` is deleted in the same commit.
   Post 2026-05-14 amendment, `Listener` no longer references
   `ServiceVip` at all (the `vip` field is removed entirely per
   §66 / ADR-0049 § 5); references narrow to the allocator codec,
   the kernel-side `Dataplane::update_service(_, vip: ServiceVip, _)`
   parameter, and the hydrator's allocator consult.

6. **Type-driven design — make invalid states unrepresentable**
   (added 2026-05-14 amendment). The operator-input spec
   structurally cannot carry an assigned VIP — `Listener` has no
   `vip` field; the aggregate has no `assigned_vip` field. The
   allocator's persisted memo is the only place the assignment
   exists. Operator-supplied `vip = "..."` fails at TOML deserialise
   with `unknown field`, never reaching admission. The prior
   admission-layer validator (`AdmissionError::VipNotOperatorAssignable`)
   is deleted per `.claude/rules/development.md` § "Deletion
   discipline".

## Phase 1 — Service Health-Check Probes component diagram (Mermaid)

**Source:** `docs/feature/service-health-check-probes/` DESIGN-wave
artifacts + ADR-0054..ADR-0059.
**ADRs:** ADR-0054 (ProbeRunner), ADR-0055
(ServiceLifecycleReconciler), ADR-0056 (ServiceSubmitEvent
evolution), ADR-0057 (TOML spec), ADR-0058 (default-probe
inference), ADR-0059 (exec-probe cgroup placement). Amendments to
ADR-0032 / ADR-0033 / ADR-0037 / ADR-0048 / ADR-0050.
**Date:** 2026-05-24.

System Context (L1) and Container (L2) inherit unchanged: no new
external actors, no new top-level containers. `overdrive-worker`
gains the ProbeRunner subsystem; `overdrive-control-plane` gains
the `ServiceLifecycleReconciler` (a sibling of `WorkloadLifecycle`
under the `reconcilers/` module).

### C4 Level 2 — Container annotation (Phase 1 service-health-check-probes)

```mermaid
C4Container
  title Container Diagram annotation — Phase 1 Service Health-Check Probes

  Person(operator, "Platform Engineer (Ana)", "Submits Service specs with [[health_check.*]] sections via `overdrive job submit`; inspects probe status via `overdrive workload describe <id>`")

  Container(cli, "overdrive-cli", "Rust binary", "Parses [[health_check.*]] TOML; submits ServiceSpec with probes to control plane via NDJSON; renders Probes section for Service kind")
  Container(ctrl, "overdrive-control-plane", "Rust crate", "EXTENDED — ServiceLifecycleReconciler (new sibling to WorkloadLifecycle); ServiceSubmitEvent V2 wire shape (Stable, Failed); action shim maps TerminalCondition to wire variant")
  Container(worker, "overdrive-worker", "Rust crate", "EXTENDED — ProbeRunner subsystem; per-alloc supervisor + per-probe tokio tasks; TcpProber/HttpProber/CgroupExecProber production bindings")
  ContainerDb(obs, "LocalObservationStore (redb)", "Single-writer ObservationStore", "NEW table — ProbeResultRow keyed (alloc_id, role, probe_idx) LWW; rkyv envelope V1 per ADR-0048")
  ContainerDb(intent, "LocalIntentStore (redb)", "IntentStore", "ServiceSpec V2 — gains startup_probes/readiness_probes/liveness_probes Vec fields; rkyv envelope V1→V2")

  Rel(operator, cli, "Submits Service spec with [[health_check.*]] TOML")
  Rel(cli, ctrl, "Streams ServiceSubmitEvent V2 (NDJSON) — Stable / Failed wire variants")
  Rel(ctrl, intent, "Persists ServiceSpec V2 with probe descriptors")
  Rel(ctrl, worker, "Delegates per-alloc lifecycle (ExecDriver.start signals ProbeRunner.start_alloc on Running)")
  Rel(worker, obs, "Writes ProbeResultRow per probe per tick (LWW)")
  Rel(ctrl, obs, "Reads probe_results on hydrate_actual into ServiceLifecycleState")
```

### C4 Level 3 — ProbeRunner subsystem topology

This is the load-bearing new component diagram for the feature.
See `brief.md` § 86 for the canonical embedding; reproduced here
for cross-reference.

```mermaid
C4Component
  title Component Diagram — ProbeRunner subsystem (Phase 1 service-health-check-probes)

  Container_Boundary(worker, "overdrive-worker (adapter-host)") {
    Component(runner, "ProbeRunner", "Rust struct (Arc-shared per node)", "start_alloc / stop_alloc / probe() Earned Trust gate; holds CancellationTokens per alloc")
    Component(supervisor, "Per-alloc supervisor", "root + per-role CancellationTokens (no JoinSet)", "Spawns N detached per-probe tasks; cancels root on alloc terminal, one role token on Stable (ADR-0080 D4)")
    Component(probe_task, "Per-probe-instance task", "tokio::task", "Loops: select(cancel, sleep(interval)) → probe.probe() → write ProbeResultRow → repeat")
    Component(tcp_prober, "TokioTcpProber", "production binding of TcpProber", "tokio::net::TcpStream::connect + tokio::time::timeout")
    Component(http_prober, "HyperHttpProber", "production binding of HttpProber", "hyper::client + connection pool + per-request timeout")
    Component(exec_prober, "CgroupExecProber", "production binding of ExecProber", "Command::spawn + cgroup placement (see note below the diagram) + cgroup.kill on timeout (ADR-0059)")
    Component(cgmgr, "cgroup_manager (existing per ADR-0026)", "module", "cgroup_kill; reused by ExecProber")
  }

  Container_Boundary(ctrl, "overdrive-control-plane (adapter-host)") {
    Component(reconciler_runtime, "ReconcilerRuntime (existing per ADR-0035)", "Reads probe_results on hydrate_actual; projects them into actual.allocs as ServiceAllocFact.latest_startup/readiness/liveness_probe; dispatches to ServiceLifecycleReconciler")
    Component(service_reconciler, "ServiceLifecycleReconciler", "Pure sync reconcile (per development.md § Reconciler I/O)", "Consumes ProbeResultRow via actual; emits Stable/Failed (startup gate) / WriteServiceBackendRow (readiness) / RestartAllocation (liveness)")
    Component(action_shim, "action_shim (existing per ADR-0023, EXTENDED)", "Action dispatch", "New: maps TerminalCondition::Stable | Failed onto ServiceSubmitEvent::Stable | Failed (V2 wire); preserves ADR-0037 §4 byte-equality contract")
    Component(streaming, "streaming.rs (existing per ADR-0032, EXTENDED)", "NDJSON broadcast subscriber", "Routes Service-kind LifecycleEvent.terminal to ServiceSubmitEvent V2 wire variants")
  }

  Container_Boundary(core, "overdrive-core") {
    Component(core_traits, "traits::prober (NEW module)", "TcpProber / HttpProber / ExecProber port traits with rustdoc preconditions, postconditions, edge cases, observable invariants per development.md")
    Component(core_obs, "observation::probe_result_row (NEW module)", "ProbeResultRow + ProbeResultRowEnvelope::V1 per ADR-0048")
    Component(core_tc, "transition_reason (EXTENDED)", "TerminalCondition gains Stable, Failed variants; ServiceFailureReason enum NEW")
    Component(core_spec, "aggregate::ServiceSpec (EXTENDED)", "Gains startup_probes / readiness_probes / liveness_probes Vec<ProbeDescriptor>; rkyv envelope V2")
  }

  ContainerDb(obs_store, "LocalObservationStore (redb)", "EXTENDED — write_probe_result + list_probe_results_for_alloc methods on trait; new redb table for ProbeResultRow keyed (alloc_id, role, probe_idx) LWW")
  Container(exec_driver, "ExecDriver (existing per ADR-0030)", "Per-alloc supervisor signals ProbeRunner on alloc Running and terminal")

  Rel(exec_driver, runner, "on_alloc_running(alloc_id, probe_descriptors) / on_alloc_terminal(alloc_id)")
  Rel(runner, supervisor, "spawn per-alloc supervisor task; pass CancellationToken")
  Rel(supervisor, probe_task, "spawn N detached per-probe tasks, each under a child of its role token")
  Rel(probe_task, tcp_prober, "TcpProber::probe (TCP mechanic)")
  Rel(probe_task, http_prober, "HttpProber::probe (HTTP mechanic)")
  Rel(probe_task, exec_prober, "ExecProber::probe (Exec mechanic)")
  Rel(exec_prober, cgmgr, "cgroup_kill")
  Rel(probe_task, obs_store, "ObservationStore::write_probe_result(ProbeResultRow) — LWW per (alloc_id, role, probe_idx)")
  Rel(reconciler_runtime, obs_store, "list_probe_results_for_alloc on hydrate_actual")
  Rel(reconciler_runtime, service_reconciler, "reconcile(desired, actual, view, tick) → (Vec<Action>, View)")
  Rel(service_reconciler, action_shim, "Emits Stable/Failed Action::SetTerminalCondition + WriteServiceBackendRow + RestartAllocation")
  Rel(action_shim, streaming, "Single write site — row write + broadcast write byte-equal per ADR-0037 §4")
  Rel(core_traits, runner, "Trait surface (Arc<dyn TcpProber/HttpProber/ExecProber>)")
  Rel(core_obs, obs_store, "Row shape; rkyv envelope V1")
```

**Note 2026-11-25**: `place_pid_in_scope` no longer exists. The VMM is now
created directly inside its allocation's scope with `clone3`
`CLONE_INTO_CGROUP` (ADR-0352), so the cgroup manager's placement method
was deleted. The exec prober's placement step is therefore not drawn here;
ADR-0059's placement mechanism is not yet implemented in the code.

The diagram makes six architectural properties visually explicit:

1. **Reconciler is a pure consumer of observation rows** (per
   `.claude/rules/development.md` § "Reconciler I/O"). The
   `ServiceLifecycleReconciler` has no edge to `ProbeRunner`,
   `TcpProber`, `HttpProber`, or `ExecProber` — it reads only the
   per-alloc probe facts the runtime projects into `actual.allocs`
   (`ServiceAllocFact.latest_{startup,readiness,liveness}_probe`).
   Probe execution is observation production; the reconciler is the
   pure decision boundary.
2. **Per-alloc-per-probe failure isolation** (per ADR-0054 §2 +
   feature-delta Risk #1). Each per-probe-instance task owns its
   own `clock.sleep(interval)` and `probe.probe()` call; no
   shared scheduler, no head-of-line blocking across probes.
   Shutdown is bounded cooperatively, not by abort: the
   supervisor holds no `JoinSet` and the spawned handles are
   detached, so cancelling a token is what drains its tasks —
   each body observes the token in a biased `select!` arm and
   returns on the next async yield. The token graph is two
   levels deep (`root → per-role → per-task`, ADR-0080 § D4), so
   a root cancel tears the whole supervisor down atomically while
   a role cancel retires exactly one role — the mechanism behind
   `Stable` stopping startup probing only.
3. **Three port traits, three production adapters, three sim
   adapters** (per ADR-0054 §3). Each trait carries explicit
   rustdoc preconditions, postconditions, edge cases. DST
   equivalence harnesses drive each pair independently per
   `.claude/rules/development.md` § "Trait definitions specify
   behavior, not just signature".
4. **Cgroup-aware exec via reused cgroup-manager primitives**
   (per ADR-0059). `CgroupExecProber` reuses `cgroup_kill` from
   `ExecDriver`'s existing module; bounded new code in the
   exec-probe path. Its placement step is covered by the note above.
5. **LWW observation, not append-mode** (per ADR-0054 §5 as
   amended by ADR-0080 § D2 +
   `.claude/rules/development.md` § "Persist inputs, not derived
   state"). Composite primary key `(alloc_id, role, probe_idx)`;
   `redb::insert` semantics give LWW structurally; no merge
   logic. `role` is load-bearing: `probe_idx` is 0-indexed within
   its own role array (ADR-0080 § D1), so a two-part key would
   make `(alloc, Startup, 0)`, `(alloc, Readiness, 0)` and
   `(alloc, Liveness, 0)` collide and clobber one another under
   LWW — silent durable data loss, rejected in ADR-0080 § A2.
   Operational history (consecutive failures,
   last_observed_at) is the reconciler's recomputation at read
   time, not a persisted derived field.
6. **`Stable` non-terminal semantics encoded structurally** (per
   ADR-0055 §2 / §4). The `ServiceLifecycleView::stable_announced`
   `BTreeSet<AllocationId>` is the publication-side dedup gate;
   `TerminalCondition::Stable` carries no `is_terminal: bool`
   flag because the dedup lives in the reconciler View. ADR-0037
   layering rule preserved verbatim — streaming forwards
   `LifecycleEvent.terminal` without re-deriving.

---

## UDP service support — `ServiceFrontend` on `update_service` (Mermaid)

**Source:** `docs/feature/udp-service-support/` DESIGN-wave artifacts.
**ADR:** ADR-0060. Extends Phase 2.2 (ADR-0040..0042).
**Date:** 2026-06-02. **GH:** #163.

### C4 Level 1 — System Context

System Context inherits unchanged from Phase 2.1/2.2: no new external
actors, no new external systems. The operator (Ana) submits a Service-kind
workload with a `protocol = "udp"` listener; the Linux kernel's BPF
subsystem is the enforcement boundary. Reproduced for self-containment.

```mermaid
C4Context
  title System Context — Overdrive (UDP service support, GH #163)

  Person(operator, "Platform Engineer (Ana)", "Submits a Service with a udp listener via `overdrive job submit`; verifies the reverse path with a wire capture")
  System(overdrive, "Overdrive node", "Single binary — control plane + worker + dataplane; per-service L4 protocol now threaded to the dataplane boundary")
  System_Ext(kernel, "Linux kernel (BPF)", "XDP/TC hooks; REVERSE_NAT_MAP; xdp_reverse_nat_lookup rewrites a backend response source back to the VIP per (ip,port,proto)")
  System_Ext(ci, "CI", "Runs the three-tier ReverseNatLockstep gate: cargo dst (T1) + cargo xtask bpf-unit (T2) + cargo xtask lima run integration (T3)")

  Rel(operator, overdrive, "Submits a udp Service; sends a UDP datagram to the VIP")
  Rel(overdrive, kernel, "Installs REVERSE_NAT_MAP (backend_ip, port, proto) → vip via update_service(frontend, backends)")
  Rel(kernel, operator, "UDP response source-rewritten to the VIP (was: backend IP — the #163 defect)")
  Rel(ci, overdrive, "Gates Sim≡Ebpf REVERSE_NAT key-set equality per declared proto")
```

### C4 Level 2 — Container annotation

Container topology inherits unchanged: no new container. `overdrive-core`
gains the `ServiceFrontend` newtype + the protocol dimension on the Action
and the desired projection; `overdrive-dataplane` (Ebpf) and `overdrive-sim`
(Sim) gain the per-proto REVERSE_NAT fan-out; `overdrive-control-plane`'s
action-shim builds the frontend (and is the operator-visible IPv6-rejection
site).

The desired projection's NEW protocol dimension is sourced from a
listener-bearing fact — `ListenerRow` / the `BackendDiscoveryBridge`
per-listener projection — **NOT** from `service_backends` (which carries no
port/proto). This is distinct from `hydrate_desired` reading `service_backends`
rows for VIP/backends today (line 122): the proto comes from the listener fact,
never that row, and never a silent `Proto::Tcp` default (C3). See ADR-0060.

```mermaid
C4Container
  title Container Diagram annotation — UDP service support

  Person(operator, "Platform Engineer (Ana)", "Submits a udp Service; verifies VIP-source reverse path")

  Container(cli, "overdrive-cli", "Rust binary", "Unchanged — submits Service spec with a udp Listener (shipped #164)")
  Container(ctrl, "overdrive-control-plane", "Rust crate", "EXTENDED — action-shim builds ServiceFrontend::new (IPv6-reject site, logs dataplane.update_service.failed); ServiceMapHydrator desired projection + Action gain the protocol dimension")
  Container(core, "overdrive-core", "Rust crate", "EXTENDED — NEW ServiceFrontend newtype (dataplane/service_frontend.rs); Dataplane::update_service(frontend, backends); Action::DataplaneUpdateService + ServiceDesired gain proto")
  Container(dp, "overdrive-dataplane", "adapter-host (Ebpf)", "EXTENDED — EbpfDataplane::update_service Step 4b installs REVERSE_NAT entries per frontend.proto (US-02)")
  Container(sim, "overdrive-sim", "adapter-sim", "EXTENDED — reverse_nat_keys_for narrows [Tcp,Udp]→frontend.proto; ReverseNatLockstep asserts the per-proto set (Tier 1)")
  ContainerDb(obs, "LocalObservationStore (redb)", "ObservationStore", "service_backends (desired source)")
  System_Ext(kernel, "Linux kernel (BPF)", "REVERSE_NAT_MAP keyed BackendKey{ip,port,proto}")

  Rel(operator, cli, "overdrive job submit dns-resolver.toml (udp/5353)")
  Rel(cli, ctrl, "ServiceSubmitEvent (NDJSON)")
  Rel(ctrl, obs, "Reads service_backends → ServiceDesired{vip, port, proto, backends}")
  Rel(ctrl, core, "Emits Action::DataplaneUpdateService (+ proto); action-shim builds ServiceFrontend::new(vip, port, proto)")
  Rel(ctrl, dp, "update_service(frontend, backends) [production]")
  Rel(ctrl, sim, "update_service(frontend, backends) [tests/DST]")
  Rel(dp, kernel, "Installs REVERSE_NAT (backend_ip, port, frontend.proto) → vip_v4")
  Rel(ctrl, ctrl, "Logs dataplane.update_service.failed for an IPv6 VIP or a failed update")
```

### C4 Level 3 — `update_service` call-path fan-out (the 8-site blast radius)

The component diagram makes the true blast radius (ADR-0060 D6) visually
explicit: the protocol dimension is plumbed end-to-end (C3), so it touches
the Action and the desired projection, not only the trait.

```mermaid
C4Component
  title Component Diagram — ServiceFrontend update_service call path

  Container_Boundary(core, "overdrive-core") {
    Component(frontend, "ServiceFrontend (NEW)", "newtype — dataplane/service_frontend.rs", "(ServiceVip V4-by-construction, NonZeroU16 port, Proto); new() validates IPv4; vip_v4() narrows infallibly; derives Debug,Clone,Copy,PartialEq,Eq")
    Component(trait_dp, "Dataplane trait (EXTENDED)", "traits/dataplane.rs:101", "update_service(frontend, backends) — contract pins per-proto REVERSE_NAT set + per-proto purge + cross-adapter equality")
    Component(action, "Action::DataplaneUpdateService (EXTENDED)", "reconcilers/mod.rs:440", "+ protocol dimension; service_id + correlation stay (action-routing, NOT a dataplane key)")
    Component(desired, "ServiceDesired + obs→desired (EXTENDED)", "reconcilers/service_map_hydrator.rs:40,235,263", "+ protocol dimension carried from observed Listener; emits proto, never defaults to Tcp (C3)")
    Component(backend_key, "BackendKey (REUSE)", "dataplane/backend_key.rs:137", "REVERSE_NAT key {ip, port, proto}; Proto reused by ServiceFrontend")
  }

  Container_Boundary(ctrl, "overdrive-control-plane") {
    Component(shim, "action_shim::dataplane_update_service (EXTENDED)", "action_shim/dataplane_update_service.rs:100,130,160", "Builds ServiceFrontend::new — the operator-visible IPv6-reject site (Failed row); calls update_service(frontend, backends)")
  }

  Container_Boundary(dp, "overdrive-dataplane (adapter-host)") {
    Component(ebpf, "EbpfDataplane::update_service (EXTENDED)", "overdrive-dataplane/src/lib.rs", "Step 4b installs REVERSE_NAT per frontend.proto (US-02); narrows infallibly via vip_v4()")
  }

  Container_Boundary(sim, "overdrive-sim (adapter-sim)") {
    Component(simdp, "SimDataplane + reverse_nat_keys_for (EXTENDED)", "overdrive-sim/src/adapters/dataplane.rs:266,289", "[Tcp,Udp] hardcode → frontend.proto; per-proto purge via prior.difference(new) ∖ live_keys")
    Component(lockstep, "ReverseNatLockstep invariant (EXTENDED)", "overdrive-sim/src/invariants/reverse_nat_lockstep.rs", "Tier 1: asserts Sim installs exactly the declared-proto BTreeSet<BackendKey>")
  }

  Rel(desired, action, "Emits with proto dimension")
  Rel(action, shim, "Dispatched (destructure service_id, correlation, vip, +proto)")
  Rel(shim, frontend, "ServiceFrontend::new(vip, port, proto) — IPv6 → Failed row")
  Rel(shim, trait_dp, "update_service(frontend, backends)")
  Rel(trait_dp, ebpf, "production binding")
  Rel(trait_dp, simdp, "test/DST binding")
  Rel(ebpf, backend_key, "Derives REVERSE_NAT key per frontend.proto")
  Rel(simdp, backend_key, "Derives REVERSE_NAT key per frontend.proto")
  Rel(lockstep, simdp, "Drives + asserts per-proto set equality")
  Rel(frontend, backend_key, "Reuses Proto; port→u16 via .get()")
```

Four properties the diagram makes explicit:

1. **The protocol is plumbed end-to-end, never defaulted** (C3). The
   `ServiceDesired` → `Action` → `ServiceFrontend` chain carries `proto`
   from the observed `Listener`; there is no edge on which `Proto::Tcp` is
   synthesised as a default. This is the correction to the DISCUSS "hydrator
   unchanged" claim.
2. **`service_id`/`correlation` are NOT in the dataplane key.** They stay on
   `Action::DataplaneUpdateService` (action-routing); `ServiceFrontend`
   carries only `(vip, port, proto)`. The trait surface has no `service_id`
   edge.
3. **IPv6 rejection stays operator-visible.** The only construction site for
   `ServiceFrontend` is the action-shim's `new()`, which is the existing
   `ipv4_from_vip` rejection point (Failed observation row). Adapters narrow
   infallibly — no late opaque `DataplaneError`.
4. **The three-tier gate is the equivalence guard.** `ReverseNatLockstep`
   (Tier 1, Sim) + the Ebpf `bpftool` acceptance (Tier 3) + the
   `BPF_PROG_TEST_RUN` triptych (Tier 2) meet at the shared `BackendKey`
   set; there is no single-process two-adapter DST because the real adapter
   needs a kernel + bpffs.

---

## Phase 1 — Workflow Primitive (Mermaid)

**Source:** `docs/feature/workflow-primitive/` DESIGN-wave artifacts.
**ADR:** ADR-0066 (journal), ADR-0064 (trait+ctx+engine). Extends ADR-0035
(reconciler memory / `ViewStore`) + ADR-0023 (action-shim).
**Date:** 2026-06-05. **GH:** #39 (roadmap [3.2]). Architecture locked to B′.

### C4 Level 1 — System Context

```mermaid
C4Context
  title System Context — Overdrive (Workflow primitive, GH #39)

  Person(devon, "Platform Engineer (Devon)", "Authors a durable sequence as `impl Workflow { async fn run(ctx) }`; runs `cargo dst --only replay_equivalence_provision_record`")
  Person(ana, "Operator (Ana)", "Observes a running/terminal instance via ObservationStore rows + lifecycle events. NO `overdrive workflow` CLI verb (#206)")
  System(overdrive, "Overdrive node", "Single binary — control plane hosts the workflow engine + redb journal; runs durable-async sequences to a terminal WorkflowResult, crash-resumable on the same node")
  System_Ext(fs, "Local filesystem (redb)", "ONE redb file `<data_dir>/reconcilers/memory.redb` — reconciler View tables + the `__wf_journal__` append-only journal table (second layout, same store)")
  System_Ext(ci, "CI", "Runs `cargo dst` incl. the K4 `replay_equivalence_provision_record` SimInvariant on the critical path, seed-reproducible")

  Rel(devon, overdrive, "Authors `impl Workflow`; the workflow-lifecycle reconciler brings the instance up via Action::StartWorkflow")
  Rel(ana, overdrive, "Reads ObservationStore terminal-result row (keyed by CorrelationKey) + structured lifecycle events")
  Rel(overdrive, fs, "Appends journal checkpoints (fsync-before-suspend); replays on resume")
  Rel(ci, overdrive, "Gates replay-equivalence + bounded-progress (K4)")
```

### C4 Level 2 — Container

```mermaid
C4Container
  title Container Diagram — Workflow primitive

  Person(devon, "Platform Engineer (Devon)")

  Container_Boundary(workspace, "Overdrive workspace") {
    Container(core, "overdrive-core", "Rust crate (class: core)", "NEW `workflow` module: Workflow trait, WorkflowCtx type, WorkflowResult, concrete WorkflowStart. NO tokio (injected ports + async_trait). EXTENDED: Action::StartWorkflow made live.")
    Container(ctrl, "overdrive-control-plane", "Rust crate (class: adapter-host)", "NEW WorkflowEngine (workflow_runtime) + JournalStore port + RedbJournalStore (journal). EXTENDED: action-shim StartWorkflow arm → engine.start; workflow-lifecycle reconciler (pure-sync).")
    Container(sim, "overdrive-sim", "Rust crate (class: adapter-sim)", "NEW SimJournalStore. GRADUATED: replay_equivalence_provision_record (was ReplayEquivalentEmptyWorkflow placeholder) + WorkflowJournalWriteOrdering + WorkflowExactlyOnceEffectOnResume invariants.")
    Container(cli, "overdrive-cli", "Rust binary (class: binary)", "Unchanged — NO `overdrive workflow` verb (#206); engine composed in `serve` boot.")
  }

  ContainerDb(redb_file, "redb file `memory.redb`", "On-disk ACID KV", "Shared store: reconciler View tables + `__wf_journal__` append-only journal table. ONE Arc<Database> handle.")
  ContainerDb(obs, "LocalObservationStore (redb)", "ObservationStore", "Terminal-result rows (keyed by CorrelationKey) + typed signal rows (slice 03)")

  Rel(devon, core, "impl Workflow for ProvisionRecord")
  Rel(ctrl, core, "Drives Workflow::run; reads WorkflowStart from Action::StartWorkflow")
  Rel(ctrl, redb_file, "JournalStore::append (fsync) / load_journal; ViewStore on the same file")
  Rel(ctrl, obs, "Engine writes terminal-result row; reconciler observes it; signals (slice 03)")
  Rel(sim, ctrl, "DST drives the engine with SimJournalStore + Sim* ports")
```

### C4 Level 3 — Workflow engine + journal + replay subsystem

```mermaid
C4Component
  title Component Diagram — Workflow engine, journal, and replay

  Container_Boundary(core, "overdrive-core (class: core)") {
    Component(wf_trait, "Workflow trait + WorkflowCtx (NEW)", "workflow/ — async_trait", "async fn run(&self, ctx) -> WorkflowResult. WorkflowCtx bundles Arc<dyn Clock/Transport/Entropy> + journal cursor. The workflow analogue of TickContext. No tokio.")
    Component(wf_result, "WorkflowResult + WorkflowStart (NEW)", "workflow/", "WorkflowResult = Success | Failed{reason} | Cancelled (#[non_exhaustive], distinct from TerminalCondition). WorkflowStart replaces the reconcilers/mod.rs:562 placeholder.")
    Component(action_sw, "Action::StartWorkflow (EXTENDED)", "reconcilers/mod.rs:373", "spec + correlation — already the locked shape; the reconciler→workflow lifecycle trigger.")
    Component(corr, "CorrelationKey (REUSE)", "id.rs:538", "derive(target, spec_hash, purpose); keys the terminal-result observation row.")
  }

  Container_Boundary(ctrl, "overdrive-control-plane (class: adapter-host)") {
    Component(wf_lifecycle, "workflow-lifecycle reconciler (NEW, pure-sync)", "reconcilers + runtime registration", "ADR-0035 pure reconcile: desired = spec(s) that should run; actual = instance states; emits Action::StartWorkflow, observes terminal rows. NEVER .await.")
    Component(shim, "action-shim StartWorkflow arm (EXTENDED)", "action_shim/mod.rs:446", "Was no-op Ok(()). Now: hands the workflow-start to WorkflowEngine::start — the async boundary (ADR-0023), exactly as StartAllocation→Driver::start.")
    Component(engine, "WorkflowEngine (NEW, async)", "workflow_runtime", "Drives run() as a tracked tokio::task; owns the per-instance journal cursor; performs check-then-record replay; on terminal writes the ObservationStore terminal-result row.")
    Component(journal_port, "JournalStore port (NEW)", "journal/mod.rs", "append(id, entry) [fsync] / load_journal(id) -> Vec<JournalEntry> / probe(). Distinct from ViewStore — append-only-ordered, NOT single-blob-overwrite.")
    Component(redb_journal, "RedbJournalStore (NEW)", "journal/redb.rs", "Table `__wf_journal__` key (WorkflowId, u32 step), CBOR JournalEntry. Shares the RedbViewStore Arc<Database>. fsync-then-suspend; Earned-Trust probe.")
  }

  Container_Boundary(sim, "overdrive-sim (class: adapter-sim)") {
    Component(sim_journal, "SimJournalStore (NEW)", "adapters/journal", "In-memory BTreeMap<(WorkflowId,u32),Vec<u8>> + injectable fsync-failure. Mirrors SimViewStore.")
    Component(inv, "replay_equivalence_provision_record (GRADUATED)", "invariants/", "Uninterrupted vs crash-resumed trajectory byte-equality + assert_eventually!(is_terminal). K4, CI critical path. Replaces the ReplayEquivalentEmptyWorkflow two-SimEntropy placeholder.")
  }

  ContainerDb(redb_file, "redb file (shared store)", "ACID KV", "ViewStore tables + __wf_journal__ table, one Database handle")

  Rel(wf_lifecycle, action_sw, "Emits StartWorkflow{start, correlation}")
  Rel(action_sw, shim, "Committed Action dispatched")
  Rel(shim, engine, "WorkflowEngine::start(spec, correlation)")
  Rel(engine, wf_trait, "Calls run(&ctx).await; ctx.* are check-then-record points")
  Rel(engine, journal_port, "append (live: fsync before suspend) / load_journal (resume: replay)")
  Rel(journal_port, redb_journal, "production binding")
  Rel(journal_port, sim_journal, "test/DST binding")
  Rel(redb_journal, redb_file, "Writes __wf_journal__ table; shares Arc<Database> with ViewStore")
  Rel(engine, corr, "Keys terminal-result row by CorrelationKey")
  Rel(inv, engine, "Drives uninterrupted + crash-resumed runs; asserts replay-equivalence + bounded progress")
```

Five properties the diagram makes explicit:

1. **`reconcile` stays pure.** The workflow-lifecycle reconciler only emits
   `StartWorkflow` and observes terminal rows; all `.await` lives in the
   engine off the shim (ADR-0023's sanctioned async boundary). The
   `ReconcilerIsPure` invariant is untouched.
2. **The journal is a *second table layout on the same redb file*.** The
   `RedbJournalStore` shares the `RedbViewStore`'s `Arc<Database>`; the
   `__wf_journal__` append-only table coexists with the reconciler-`View`
   tables. One durable-memory story (O6/K5); no libSQL.
3. **Replay is structural.** Every `ctx.*` await is check-then-record: on
   replay it returns the recorded result without re-firing the effect
   (exactly-once, K1); live it performs the effect, appends with fsync
   before suspend, advances the cursor. All non-determinism through `ctx` ⇒
   bit-identical replay (K4).
4. **The K4 invariant graduates the placeholder.** The existing
   `ReplayEquivalentEmptyWorkflow` two-SimEntropy stand-in becomes a real
   journal replay against the engine + `SimJournalStore`, renamed
   `replay_equivalence_provision_record`.
5. **Cross-node resume is not precluded.** The journal is `WorkflowId`-keyed
   node-independent CBOR behind a `JournalStore` trait — a Phase-2 HA
   adapter slots in where `RedbJournalStore` is, exactly as `ViewStore`
   leaves room for a `RaftStore`-shaped successor (#205).

---

## Unconnected-UDP sendmsg4 + recvmsg4 (GH #200, ADR-0053 rev 2026-06-05)

> **Superseded (ADR-0322, 2026-11-15).** The same-host local-backend path
> shown in this section (connect4/sendmsg4/recvmsg4 service hooks,
> `LOCAL_BACKEND_MAP`, `REVERSE_LOCAL_MAP`) is removed. The diagram below is
> historical.

**Source:** `docs/feature/unconnected-udp-sendmsg4/`. **ADR:** ADR-0053
revision 2026-06-05. Adds two cgroup hooks + the `REVERSE_LOCAL_MAP`
reply store to the same-host cgroup path; the XDP SERVICE_MAP/REVERSE_NAT
wire path (above) is untouched and remains distinct.

### C4 Level 1 — System Context

**Unchanged.** No new external actor, no new external system. Ana (the
platform engineer) and the Linux kernel (BPF) are the same actors as the
shipped same-host path; the only delta is two additional cgroup hook
types and one additional kernel map, all inside the existing
`overdrive` ↔ `kernel` relationship. No L1 diagram is reproduced —
adding one would be redundant noise (the same posture the 2026-06-03
proto-keying revision took).

### C4 Level 2 — Container delta

Container topology inherits unchanged (no new container). The delta is
internal to `overdrive-bpf` (two new programs + a shared helper),
`overdrive-dataplane` (the new `REVERSE_LOCAL_MAP` handle + dual-write +
miss counter), `overdrive-sim` (the reply mirror), and the kernel (the
new map + two hook types). The diagram below makes the **same-host
cgroup path distinct from the XDP SERVICE_MAP/REVERSE_NAT wire path**.

```mermaid
C4Container
  title Container Diagram delta — Unconnected-UDP sendmsg4 + recvmsg4

  Person(ana, "Platform Engineer (Ana)", "Deploys a same-host UDP DNS service; runs an unconnected `dig @<vip>`")

  Container(cli, "overdrive-cli", "Rust binary", "Unchanged — `overdrive deploy dns-resolver.toml` (udp listener)")
  Container(ctrl, "overdrive-control-plane", "Rust crate", "Unchanged shape — ServiceMapHydrator emits RegisterLocalBackend (proto-carrying, ADR-0053 Amd 3); the dual-write is an adapter-internal consequence")
  Container(core, "overdrive-core", "Rust crate", "EXTEND — Dataplane::register_local_backend contract amended (reverse entry + observable invariant); REVERSE_LOCAL_MISS_COUNTER reason; BackendKey REUSED as the reverse key")
  Container(dp, "overdrive-dataplane", "adapter-host (Ebpf)", "EXTEND — NEW ReverseLocalMapHandle; register_local_backend writes REVERSE_LOCAL_MAP reverse-first then LOCAL_BACKEND_MAP; probe attaches both new hooks")
  Container(bpf, "overdrive-bpf", "no_std BPF", "EXTEND — NEW cgroup_sendmsg4_service + cgroup_recvmsg4_service; NEW shared build_local_service_key #[inline(always)] helper (key-build + NBO only; per-hook lookup + rewrite stay in each program; connect4 refactored to call it)")
  Container(sim, "overdrive-sim", "adapter-sim", "EXTEND — reply mirror BTreeMap<BackendKey, Ipv4Addr> under the same mutex as local_backends; reply_source_for() test accessor; Tier-1 reply-path equivalence invariant")

  System_Boundary(kern, "Linux kernel (BPF), overdrive.slice cgroup") {
    Container(connect4, "cgroup/connect4 hook", "BPF_CGROUP_INET4_CONNECT (shipped, REFACTORED)", "TCP + connected-UDP connect-time forward dst rewrite; key built via shared helper, own LOCAL_BACKEND_MAP lookup")
    Container(sendmsg4, "cgroup/sendmsg4 hook", "BPF_CGROUP_UDP4_SENDMSG (NEW, >=4.18)", "Unconnected sendto: forward dst rewrite VIP->backend; key built via shared helper, own LOCAL_BACKEND_MAP lookup")
    Container(recvmsg4, "cgroup/recvmsg4 hook", "BPF_CGROUP_UDP4_RECVMSG (NEW, >=4.20)", "Reply src rewrite backend->VIP over REVERSE_LOCAL_MAP; verifier [1,1] cannot-deny; miss -> sentinel 192.0.2.1 + counter")
    ContainerDb(fwdmap, "LOCAL_BACKEND_MAP", "BPF_MAP_TYPE_HASH (shipped)", "(vip, vip_port, proto) -> backend; forward")
    ContainerDb(revmap, "REVERSE_LOCAL_MAP", "BPF_MAP_TYPE_HASH (NEW)", "BackendKey(backend_ip, backend_port, proto) -> VIP; reply")
    ContainerDb(svcmap, "SERVICE_MAP / REVERSE_NAT", "BPF maps (shipped, XDP path)", "DISTINCT wire-boundary path for remote/connected backends — untouched")
  }

  Rel(ana, cli, "overdrive deploy dns-resolver.toml")
  Rel(cli, ctrl, "ServiceSubmitEvent")
  Rel(ctrl, dp, "register_local_backend(vip, vip_port, proto, backend)")
  Rel(dp, revmap, "1. upsert BackendKey->VIP (reverse-FIRST)")
  Rel(dp, fwdmap, "2. upsert (vip,port,proto)->backend (forward)")
  Rel(ana, sendmsg4, "Unconnected sendto(VIP:53) [no connect]")
  Rel(sendmsg4, fwdmap, "build key via shared helper -> own lookup (vip,port,proto) -> forward dst rewrite")
  Rel(recvmsg4, revmap, "build key via shared helper -> own lookup BackendKey -> reverse src rewrite to VIP (or sentinel on miss)")
  Rel(connect4, fwdmap, "build key via shared helper -> own lookup (REFACTORED)")
  Rel(dp, bpf, "Loads + attaches connect4 + sendmsg4 + recvmsg4 (one orchestration); probes both new hooks")
  Rel(ctrl, sim, "register_local_backend [tests/DST] -> reply mirror under one lock")
```

Three properties the diagram makes explicit:

1. **The cgroup same-host path and the XDP wire path are disjoint.**
   `REVERSE_LOCAL_MAP` (cgroup recvmsg4) and `REVERSE_NAT` (XDP) are
   different maps on different hooks for different backend classes
   (same-host vs remote/connected). The diagram keeps them in separate
   boxes to defuse the wrong-map-on-wrong-hook trap the sibling-journey
   decision named.
2. **The dual-write is reverse-first.** Edge "1." (reverse) precedes
   edge "2." (forward) — the reply path is never ahead of the request
   path; no observer sees a forward entry without its reverse.
3. **recvmsg4 cannot deny.** The hook box pins the verifier `[1,1]`
   constraint; the miss path is a sentinel substitution + counter, not a
   drop. This is the application-sockaddr-layer guarantee — wire-level
   no-leak is the XDP box's concern, not recvmsg4's.

### C4 Level 3

No new L3 component diagram is warranted. The cgroup path's internal
decomposition is the three hooks + the shared helper + two maps already
shown at L2; an L3 would restate the L2 boxes at finer grain without new
signal. The shared-helper call graph (connect4 + sendmsg4 + recvmsg4 →
`build_local_service_key`; each hook then does its own map lookup —
`LOCAL_BACKEND_MAP` for connect4/sendmsg4, `REVERSE_LOCAL_MAP` for
recvmsg4 — and its own rewrite direction) is captured in
`feature-delta.md` § DESIGN component decomposition.

---

## Built-in CA — `Ca` port trait + 3-tier hierarchy (Mermaid)

**Source:** `docs/feature/built-in-ca/` DESIGN-wave artifacts.
**ADR:** ADR-0063. Supersedes ADR-0010 for *workload identity* only.
**Date:** 2026-06-05. **GH:** #28 [2.6]. Single-node.

### C4 Level 1 — System Context

The platform IS the CA — no external PKI (SPIRE / cert-manager / Vault).
The new external boundaries are the **Linux kernel keyring** (holds the KEK
in kernel space) and **systemd-creds** (delivers the KEK at boot,
host-key/TPM-backed). Sam (platform/security engineer) verifies the chain
with `openssl verify`, not by trusting the platform's word.

```mermaid
C4Context
  title System Context — Overdrive built-in CA (GH #28)

  Person(sam, "Platform/Security Engineer (Sam)", "Builds + operates the identity layer; verifies the chain with `openssl verify`; threat-models by default")
  System(overdrive, "Overdrive node", "Single binary — control plane + worker; now mints a persistent Root → Node-Intermediate → Workload-SVID hierarchy behind a `Ca` port trait")
  System_Ext(keyring, "Linux kernel keyring", "Holds the 256-bit KEK in kernel space (add_key/keyctl); volatile across reboots")
  System_Ext(systemd_creds, "systemd-creds", "LoadCredentialEncrypted — host-key/TPM-backed; delivers the KEK to the service at each boot")
  System_Ext(ci, "CI", "Runs `openssl verify` over real rcgen output (Tier-3, integration-tests via Lima) + seeded DST equivalence (Tier-1)")

  Rel(sam, overdrive, "Runs a workload (overdrive deploy); reads the issued_certificates audit row; verifies chains")
  Rel(overdrive, systemd_creds, "Loads the encrypted KEK credential at boot")
  Rel(overdrive, keyring, "Loads KEK into the keyring; reads it back to derive the root-key encryption subkey")
  Rel(ci, overdrive, "Gates: 100% of SVIDs chain-verify (K1); single-URI-SAN (K2); no plaintext key at rest (K3); DST determinism (K5)")
```

### C4 Level 2 — Container

`overdrive-core` gains the pure `Ca` trait + `CertSpec` builder + the two
rkyv envelopes + the `Kek` provider port — **no rcgen, no aws-lc-rs** (dst-lint
boundary). `overdrive-host` gains `RcgenCa` (all rcgen/aws-lc-rs/HKDF/AEAD usage)
+ `SystemdCredsKeyring`. `overdrive-sim` gains `SimCa` (fixture keys) for DST.
The Root-CA key persists as intent (IntentStore/redb); the
`issued_certificates` audit row is observation.

```mermaid
C4Container
  title Container Diagram — Overdrive built-in CA

  Person(sam, "Platform/Security Engineer (Sam)", "Runs workloads; verifies + audits issuance")

  Container(cli, "overdrive-cli", "Rust binary", "Composition root — wires RcgenCa + SystemdCredsKeyring (prod) or SimCa (tests); probes the CA before serving (wire→probe→use)")
  Container(ctrl, "overdrive-control-plane", "Rust crate", "Boot path triggers Ca::root() (generate-or-load); workload-start path triggers Ca::issue_svid(); writes the issued_certificates audit row")
  Container(worker, "overdrive-worker", "adapter-host", "Node bootstrap path triggers Ca::issue_intermediate(node) — single-node, one intermediate")
  Container(core, "overdrive-core", "Rust crate (class core)", "NEW Ca trait + CertSpec builder + RootCaKeyEnvelope + IssuedCertificateRowEnvelope + Kek provider port. NO rcgen/aws-lc-rs (dst-lint). Reuses SpiffeId/CertSerial/NodeId/Entropy/VersionedEnvelope")
  Container(host, "overdrive-host", "adapter-host", "NEW RcgenCa (all rcgen + aws-lc-rs + HKDF + AES-256-GCM) + SystemdCredsKeyring (KEK provider). The explicit opt-in to real crypto/FFI/keyring")
  Container(sim, "overdrive-sim", "adapter-sim", "NEW SimCa (fixture P-256 keys via PEM) + fixture Kek; serials via SeededEntropy → DST-deterministic")
  ContainerDb(intent, "LocalStore (redb)", "IntentStore", "Root-CA key as RootCaKeyEnvelope (AES-256-GCM ciphertext + HKDF params + kek_id). Linearizable. NEVER observation")
  ContainerDb(obs, "LocalObservationStore (redb)", "ObservationStore", "issued_certificates row (serial, spiffe_id, issuer_serial, not_before, not_after, node_id, issued_at). Gossiped when #36 lands")
  System_Ext(keyring, "Linux kernel keyring", "KEK in kernel space")
  System_Ext(systemd_creds, "systemd-creds", "KEK delivery at boot")

  Rel(sam, cli, "overdrive deploy <spec>")
  Rel(cli, ctrl, "Boots control plane; injects Arc<dyn Ca>")
  Rel(cli, host, "Instantiates RcgenCa + SystemdCredsKeyring; calls Ca probe")
  Rel(cli, sim, "Instantiates SimCa [tests/DST]")
  Rel(ctrl, core, "Ca::root() / Ca::issue_svid(req) — speaks SpiffeId/CertSerial + CertSpec")
  Rel(worker, core, "Ca::issue_intermediate(node)")
  Rel(host, keyring, "Reads KEK; HKDF-derives subkey")
  Rel(host, systemd_creds, "LoadCredentialEncrypted at boot")
  Rel(ctrl, intent, "Persists/reads RootCaKeyEnvelope (intent fail-fast on decode failure)")
  Rel(ctrl, obs, "Writes issued_certificates per issuance (no silent issuance)")
```

### C4 Level 3 — CA subsystem component decomposition

Warranted by the complexity (trait → host/sim adapters → IntentStore /
ObservationStore / keyring / Entropy). Makes the two reconciliation
decisions explicit: **(B)** the pure `CertSpec` builder lives in core and the
host adapter translates it to `rcgen::CertificateParams`; **(A)** the
`RcgenCa` HKDF-derives a subkey from the keyring KEK before AES-256-GCM.

```mermaid
C4Component
  title Component Diagram — built-in CA subsystem

  Container_Boundary(core, "overdrive-core (class core — no rcgen)") {
    Component(ca_trait, "Ca trait (NEW)", "traits/ca.rs", "root() / issue_intermediate(node) / issue_svid(req) / trust_bundle(). Rustdoc pins pre/post/edge/invariants; speaks newtypes + typed PEM/DER byte newtypes")
    Component(certspec, "CertSpec builder (NEW)", "ca/cert_spec.rs", "Pure policy: CertRole {Root, Intermediate{path_len}, Svid}; svid() ENFORCES single-URI-SAN (rejects 0 or ≥2) + CA:FALSE + keyUsage=digitalSignature critical. DST-testable")
    Component(rootenv, "RootCaKeyEnvelope (NEW)", "ca/root_key.rs", "rkyv versioned envelope (ADR-0048). RootCaKeyRecordV1 {kek_id, salt, info, nonce, ciphertext, aead_tag}. Persists INPUTS not derived. archive_for_store/from_store_bytes co-located")
    Component(auditenv, "IssuedCertificateRowEnvelope (NEW)", "traits/observation_store.rs", "rkyv envelope mirroring AllocStatusRow. {serial, spiffe_id, issuer_serial, not_before, not_after, node_id, issued_at}")
    Component(kekport, "Kek provider port (NEW)", "traits/kek.rs", "kek() -> Result<KekBytes, KekError>. The pluggable KEK-source seam (env → systemd-creds → future HSM)")
    Component(ids, "SpiffeId / CertSerial / NodeId (REUSE)", "id.rs", "Existing newtypes — subject, serial, issuer identity. No change")
    Component(entropy, "Entropy port (REUSE)", "traits/entropy.rs", "fill() for ≥64-bit CSPRNG serials. OsEntropy prod / SeededEntropy DST. No change")
  }

  Container_Boundary(host, "overdrive-host (adapter-host)") {
    Component(rcgenca, "RcgenCa (NEW)", "ca/rcgen_ca.rs", "Implements Ca. Translates CertSpec → rcgen::CertificateParams (B); KeyPair::generate (backend CSPRNG, NOT injectable); self_signed/signed_by; holds root+intermediate signing keys in memory")
    Component(aead, "Root-key AEAD codec (NEW)", "ca/aead.rs", "HKDF-SHA256-derive subkey from keyring KEK (A) → AES-256-GCM seal/open root key DER; aad = kek_id; distinct tampered-vs-wrong-KEK errors")
    Component(keyringkek, "SystemdCredsKeyring (NEW)", "ca/keyring.rs", "Kek provider — LoadCredentialEncrypted → add_key into kernel keyring → read back; OVERDRIVE_CA_KEK dev-only fallback")
  }

  Container_Boundary(sim, "overdrive-sim (adapter-sim)") {
    Component(simca, "SimCa (NEW)", "adapters/ca.rs", "Implements Ca via fixture P-256 keys (KeyPair::from_pem); shares CertSpec policy with host; serials via SeededEntropy → bit-identical at a seed")
    Component(simkek, "fixture Kek (NEW)", "adapters/ca.rs", "Deterministic fixture KEK for DST")
  }

  ContainerDb(intent, "IntentStore (redb)", "LocalStore", "RootCaKeyEnvelope")
  ContainerDb(obs, "ObservationStore (redb)", "LocalObservationStore", "issued_certificates")
  System_Ext(keyring, "Linux kernel keyring", "KEK")

  Rel(ca_trait, certspec, "issue_* builds a CertSpec (policy decision)")
  Rel(certspec, ids, "Speaks SpiffeId/CertSerial")
  Rel(certspec, entropy, "Serial drawn via Entropy::fill")
  Rel(rcgenca, ca_trait, "implements")
  Rel(simca, ca_trait, "implements")
  Rel(rcgenca, certspec, "Translates CertSpec → rcgen::CertificateParams (B)")
  Rel(simca, certspec, "Shares the same CertSpec policy surface")
  Rel(rcgenca, aead, "Seals/opens the root key")
  Rel(aead, keyringkek, "Gets KEK bytes")
  Rel(keyringkek, kekport, "implements")
  Rel(keyringkek, keyring, "add_key / keyctl read")
  Rel(rcgenca, rootenv, "Wraps sealed root key via RootCaKeyEnvelope::latest")
  Rel(rootenv, intent, "Persisted / read (intent fail-fast on decode failure)")
  Rel(rcgenca, auditenv, "Writes issued_certificates per issuance")
  Rel(auditenv, obs, "Persisted (no silent issuance)")
```

Five properties the diagrams make explicit:

1. **rcgen/aws-lc-rs never touch `overdrive-core`** (dst-lint boundary). The
   trait speaks newtypes + typed byte newtypes; `CertSpec` is pure policy; the
   `RcgenCa` adapter is the sole rcgen site. (B resolved.)
2. **The single-URI-SAN rejection is in core** (`CertSpec::svid`), so it is
   DST-testable and the sim adapter shares the exact policy — the highest-value
   invariant (K2) is not a host-adapter shortcut.
3. **CA material is intent; the audit is observation.** `RootCaKeyEnvelope` →
   IntentStore (linearizable, fail-fast); `issued_certificates` →
   ObservationStore (gossiped when #36 lands). They never merge (whitepaper §4).
4. **The KEK lives in kernel space** (keyring), delivered by systemd-creds at
   boot; the root key is HKDF+AES-256-GCM-sealed under it (A resolved). The dev
   `OVERDRIVE_CA_KEK` fallback is gated dev-only.
5. **Earned Trust: wire → probe → use.** The composition root probes KEK
   presence + envelope-decrypt before the control plane serves; a probe failure
   refuses startup (`health.startup.refused`), distinct errors for tampered vs
   wrong-KEK.

## Workload Identity Manager — `SvidLifecycle` reconciler + `IdentityMgr` holder (Mermaid)

**Source:** `docs/feature/workload-identity-manager/` DESIGN-wave artifacts.
**ADR:** ADR-0067. Builds on ADR-0063 (built-in CA) — ADR-0063 *mints*,
this *holds/reads/drops*. **Date:** 2026-06-08. **GH:** #35 [2.13]. Single-node.

### C4 Level 1 — System Context

The platform binds a live SVID to the running set, holds it where the
dataplane can read it, and drops it on stop — sidecarless (whitepaper §7), so
the credential's lifecycle is driven from the allocation lifecycle the control
plane already owns. #35 is a FOUNDATION feature: its observable proof is
TEST-tier (`openssl verify` the held chain + ObservationStore readback of the
`issued_certificates` row + the DST `assert_eventually!` convergence
invariant). The **operator** `workload describe` render is **#215's** (blocked on
#35); the dataplane **consumer** is **#26's** (sockops/kTLS).

```mermaid
C4Context
  title System Context — Overdrive Workload Identity Manager (GH #35)

  Person(sam, "Platform/Security Engineer (Sam)", "Operates the running set; verifies the held chain with `openssl verify`; defends the identity story to a security reviewer")
  System(overdrive, "Overdrive node", "Single binary — control plane + worker; now BINDS a held SVID to each Running allocation, exposes it behind an IdentityRead port, and drops it on stop")
  System_Ext(ca, "Built-in CA (#28, ADR-0063)", "Mints the SVID + audit row via ca_issuance::issue_and_audit; supplies the trust bundle. This feature HOLDS what it mints")
  System_Ext(consumer, "Dataplane consumer (#26, future)", "sockops/kTLS mTLS + L7 gateway + telemetry — read the held SVID + trust bundle via IdentityRead; fail closed on absence. OUT OF SCOPE this phase")
  System_Ext(ci, "CI", "Gates: 100% Running allocs hold a valid SVID (K1); no leak on stop (K2); bounded audited restart re-issue, no stale credential (K3, rev 2); no silent issuance (K4); DST determinism (K5)")

  Rel(sam, overdrive, "Runs a workload (overdrive deploy); verifies the held leaf chain; reads the issued_certificates audit row (test-tier)")
  Rel(overdrive, ca, "issue_and_audit (mint + audit + refuse-on-audit-failure); trust_bundle (hydrate at boot + refresh per issuance)")
  Rel(consumer, overdrive, "Reads svid_for(alloc) + current_bundle() through the IdentityRead port (in-process, no re-issue)")
  Rel(ci, overdrive, "assert_eventually!(running allocs hold a valid SVID); drop-on-stop; identity_read_equivalence; openssl verify at the test tier")
```

### C4 Level 2 — Container

`overdrive-core` gains the pure `SvidLifecycle` reconciler + its View + the two
`Action` variants + `SpiffeId::for_workload` / `workload_id` + the `IdentityRead` port — **no
CA handle, no `.await`** (dst-lint boundary). `overdrive-control-plane` gains
`IdentityMgr` (the in-process `RwLock<BTreeMap>` holder) + the
`action_shim/issue_svid.rs` executor (the sole CA-I/O site) + the two
`AppState` fields. `overdrive-sim` gains `SimIdentityRead`. The held
`SvidMaterial` is in-process runtime state (never persisted) and **IS the
reconciler's `actual`** (rev 2 — the runtime's `hydrate_actual` projects a
held-snapshot in, mirroring `WorkflowEngine::live_instances()`); the View carries
**retry memory** (not issuance success facts); the `issued_certificates` row is
observation (ADR-0063). `SvidLifecycle` is triggered by an explicit
`Action::EnqueueEvaluation` handoff from `WorkloadLifecycle` + the exit observer
(rev 2).

```mermaid
C4Container
  title Container Diagram — Overdrive Workload Identity Manager

  Person(sam, "Platform/Security Engineer (Sam)", "Runs workloads; verifies the held chain; audits issuance")

  Container(cli, "overdrive-cli", "Rust binary", "Composition root — composes Arc<dyn Ca> (ca_boot, lib.rs:50) + IdentityMgr::new(Some(Ca::trust_bundle())); wires both into AppState")
  Container(ctrl, "overdrive-control-plane", "Rust crate (adapter-host)", "NEW IdentityMgr (RwLock<BTreeMap<AllocationId, SvidMaterial>> + Option<TrustBundle>) + action_shim/issue_svid.rs executor (the only CA-I/O site). AppState gains ca + identity")
  Container(core, "overdrive-core", "Rust crate (class core)", "NEW SvidLifecycle reconciler (pure) + SvidLifecycleView + Action::IssueSvid/DropSvid + SpiffeId::for_workload/workload_id + IdentityRead port. NO Ca handle, NO .await (dst-lint). Reuses SvidMaterial/TrustBundle/CorrelationKey/AllocationId/NodeId/WorkloadId/CertSerial")
  Container(ca, "Built-in CA (#28)", "Ca port + ca_issuance::issue_and_audit", "Mints the leaf, writes the audit row, refuses issuance on audit-write failure; supplies trust_bundle(). REUSED AS-IS (ADR-0063)")
  Container(sim, "overdrive-sim", "adapter-sim", "NEW SimIdentityRead (preloaded BTreeMap + Option<TrustBundle>); the identity_read_equivalence DST test drives it vs IdentityMgr")
  ContainerDb(view, "RedbViewStore (redb)", "ViewStore (reconciler memory)", "SvidLifecycleView — RETRY MEMORY only (attempts, last_failure_seen_at). NO serial/issued_at success facts, NO derived expires_at. Runtime owns persistence")
  ContainerDb(obs, "LocalObservationStore (redb)", "ObservationStore", "issued_certificates row — written INSIDE issue_and_audit (ADR-0063 D6). Read back at the test tier")

  Rel(sam, cli, "overdrive deploy <spec>")
  Rel(cli, ctrl, "Boots control plane; injects Arc<dyn Ca> + Arc<IdentityMgr> into AppState")
  Rel(cli, ca, "Ca::trust_bundle() → IdentityMgr::new(Some(bundle)) at boot")
  Rel(ctrl, core, "Registers SvidLifecycle; dispatch_single routes IssueSvid/DropSvid")
  Rel(core, view, "reconcile() returns NextView; runtime write-throughs retry memory (fsync-then-memory)")
  Rel(ctrl, ca, "issue_and_audit(ca, observation, clock, node, request); trust_bundle() to refresh the held bundle")
  Rel(ctrl, obs, "issued_certificates written inside issue_and_audit (no silent issuance)")
  Rel(sim, core, "SimIdentityRead implements IdentityRead [tests/DST]")
```

### C4 Level 3 — Identity subsystem component decomposition

Warranted by the complexity (enqueue handoff → broker → hydrate-actual → pure
reconciler → action → executor → in-process holder → read port → CA). Makes the
load-bearing decisions explicit: **the held set IS `actual`** (rev 2 — projected
by `hydrate_actual` via `held_snapshot`, the `WorkflowLifecycle`/`live_instances()`
precedent); **`SvidLifecycle` is level-triggered** by `EnqueueEvaluation` from
`WorkloadLifecycle` (`:181`) + the exit observer (`:230-256`); **the reconciler
builds the `SpiffeId` (pure)**, CA I/O stays in the executor; the held map is
`RwLock<BTreeMap>` (sync lock, deterministic iteration); the View is **retry
memory** (not success facts); the bundle is **hydrated** into `IdentityMgr` (zero
CA I/O on read); the #40 rotation seam is pre-wired but **emit-gated**, keyed off
`actual.not_after`.

```mermaid
C4Component
  title Component Diagram — Workload Identity subsystem

  Container_Boundary(core, "overdrive-core (class core — no Ca handle, no .await)") {
    Component(recon, "SvidLifecycle reconciler (NEW)", "reconcilers/svid_lifecycle.rs", "Pure reconcile(): converges desired=running allocs vs actual=IdentityMgr HELD SET. running∧¬held→IssueSvid (incl. restart re-issue), ¬running∧held→DropSvid, running∧held(valid)→Noop. BUILDS the SpiffeId (pure). #40 near-expiry branch (running∧held(near-expiry)) pre-wired, emit GATED (ROTATION_ENABLED=false), keyed off actual.not_after")
    Component(view, "SvidLifecycleView + IssueRetry (NEW)", "reconcilers/svid_lifecycle.rs", "retry: BTreeMap<AllocationId, IssueRetry{attempts, last_failure_seen_at}>. RETRY MEMORY only — a failed IssueSvid backs off. NO serial/issued_at/spiffe_id success facts (held-ness is actual; success is the issued_certificates row). 6 derive bounds (+Eq); manual Default")
    Component(actions, "Action::IssueSvid / DropSvid (NEW)", "reconcilers/mod.rs", "IssueSvid{alloc_id, spiffe_id, node_id, correlation} / DropSvid{alloc_id, correlation}. Plain enum +2 variants; +3 dispatch-enum variants (AnyState/AnyReconciler/AnyReconcilerView). correlation = CorrelationKey::derive(svid-lifecycle/<alloc>, spec_hash, issue-svid)")
    Component(spiffe, "SpiffeId::for_workload / workload_id (impl)", "id.rs", "Infallible for_workload(&WorkloadId) -> Self; #[must_use]; trust-domain overdrive.local; builds spiffe://overdrive.local/workload/<wl>, shared by all the workload's allocations; workload_id inverts it; validates via new with unwrap_or_else(|| unreachable!(…))")
    Component(readport, "IdentityRead port (NEW)", "traits/identity_read.rs", "svid_for(&AllocationId) -> Option<SvidMaterial> + current_bundle() -> Option<TrustBundle>. Sync, owned clones. 5 rustdoc clauses: no-issue, no-mutate, None=absent, owned-clone, post-drop None")
    Component(svidmat, "SvidMaterial / TrustBundle (REUSE)", "traits/ca.rs", "Existing — cert + node-held leaf_key (redacted Debug, ADR-0063 D9); trust bundle. No change")
    Component(corr, "CorrelationKey::derive (REUSE)", "id.rs", "Existing derive(target, spec_hash, purpose). No change")
  }

  Container_Boundary(ctrl, "overdrive-control-plane (adapter-host)") {
    Component(mgr, "IdentityMgr (NEW)", "identity_mgr.rs", "parking_lot::RwLock<IdentityState{held: BTreeMap<AllocationId, SvidMaterial>, bundle: Option<TrustBundle>}>. new(bundle); hold/drop_svid/set_bundle; impl IdentityRead; held_snapshot()→BTreeMap<AllocationId, HeldSvidFacts{spiffe_id, not_after}> (sync actual-projection, mirrors WorkflowEngine::live_instances()). All reads/writes read-or-write-lock→clone/mutate→drop, NEVER across .await. BTreeMap MANDATORY")
    Component(exec, "action_shim/issue_svid.rs executor (NEW)", "action_shim/issue_svid.rs", "IssueSvid → issue_and_audit → identity.hold → identity.set_bundle(ca.trust_bundle()?). DropSvid → identity.drop_svid. The ONE CA-I/O site (mirrors dataplane_update_service.rs)")
    Component(appstate, "AppState + shim signature (EXTEND)", "lib.rs", "Gains ca: Arc<dyn Ca> (required) + identity: Arc<IdentityMgr>; threads ca/clock/identity into dispatch/dispatch_single. Prod composes Arc<dyn Ca> as an EPHEMERAL workload RcgenCa built in run_server (ADR-0067 D3 rev 4) -- NOT ca_boot (lib.rs:50 is a bare module decl). Persistent KEK-backed root + operator surface = #215")
  }

  Container_Boundary(sim, "overdrive-sim (adapter-sim)") {
    Component(simread, "SimIdentityRead (NEW)", "adapters/identity_read.rs", "Implements IdentityRead over a preloaded BTreeMap + Option<TrustBundle>. identity_read_equivalence DST test drives it vs IdentityMgr")
  }

  Container(ca, "Built-in CA (#28, REUSE)", "Ca port + issue_and_audit", "Mints leaf, writes issued_certificates, refuses on audit-write failure; trust_bundle()")
  ContainerDb(view_db, "ViewStore (redb)", "RedbViewStore", "SvidLifecycleView — RETRY MEMORY (attempts, last_failure_seen_at)")
  ContainerDb(obs, "ObservationStore (redb)", "LocalObservationStore", "alloc_status (→ desired) + issued_certificates (written inside issue_and_audit) + workload_svid_issue_status (failed-issue count + last failure, ADR-0275)")

  Container_Boundary(runtime, "Reconciler runtime + broker (REUSE) — the enqueue/handoff + hydrate-actual wiring (rev 2)") {
    Component(broker, "EvaluationBroker (REUSE)", "reconciler_runtime.rs", "LWW at (ReconcilerName, TargetResource). Drains evaluations → run_convergence_tick. Dedups duplicate EnqueueEvaluation for job/<workload_id>")
    Component(hydrate, "hydrate_actual SvidLifecycle arm (NEW arm)", "reconciler_runtime.rs:2190", "Reads state.identity.held_snapshot() (sync, in-process) → SvidLifecycleState{desired: running allocs (alloc_status), actual: held set}. IDENTICAL shape to the WorkflowLifecycle arm (:2206-2209 → live_instances():2166). FEASIBLE — one new match arm")
    Component(wll, "WorkloadLifecycle::reconcile (EXTEND)", "reconcilers/workload_lifecycle.rs:181", "On is_alloc_mutating_action (Start/Restart/Stop/Finalize): pushes a THIRD EnqueueEvaluation → svid-lifecycle, target job/<wl>, ungated by kind")
    Component(exobs, "exit observer (EXTEND)", "worker/exit_observer.rs:230-256", "On observed exit (Running→Failed/Stopped): broker().submit a sibling Evaluation → svid-lifecycle (drops leaf key on exit, not only operator StopAllocation)")
  }

  Rel(recon, actions, "Emits IssueSvid/DropSvid (the desired-vs-actual diff)")
  Rel(recon, spiffe, "Builds the SpiffeId per allocation (PURE)")
  Rel(recon, view, "Returns NextView (retry memory); GC non-Running entries")
  Rel(view, view_db, "Runtime write-through (fsync-then-memory)")
  Rel(actions, exec, "dispatch_single routes the 2 arms to the executor")
  Rel(exec, appstate, "Reads ca + identity (+ node_id) from AppState")
  Rel(exec, ca, "issue_and_audit (mint + audit + refuse); trust_bundle() to refresh bundle")
  Rel(exec, obs, "issued_certificates written inside issue_and_audit")
  Rel(exec, obs, "Records a failed issuance (count + last cause) on workload_svid_issue_status")
  Rel(exec, mgr, "identity.hold / drop_svid / set_bundle")
  Rel(mgr, readport, "implements (sync getters, owned clones)")
  Rel(mgr, svidmat, "Holds SvidMaterial + TrustBundle")
  Rel(simread, readport, "implements [tests/DST]")
  Rel(actions, corr, "correlation via CorrelationKey::derive")
  Rel(wll, broker, "EnqueueEvaluation → svid-lifecycle (job/<wl>) [handoff]")
  Rel(exobs, broker, "submit Evaluation → svid-lifecycle (job/<wl>) [on exit]")
  Rel(broker, hydrate, "Drains → run_convergence_tick → hydrate_actual")
  Rel(hydrate, mgr, "held_snapshot() — projects the HELD SET into actual (sync, in-process)")
  Rel(hydrate, obs, "alloc_status_rows() — projects RUNNING allocs into desired")
  Rel(hydrate, recon, "Calls reconcile(desired, actual, view, tick)")
```

Eight properties the diagrams make explicit (rev 2):

1. **The reconciler is pure — CA I/O is the executor's.** `SvidLifecycle`
   builds the `SpiffeId` and emits the actions with NO `Ca` handle and NO
   `.await` (dst-lint boundary); `issue_and_audit` runs only in
   `action_shim/issue_svid.rs`. (Purity is a CORRECTNESS constraint — DIVERGE
   D-WIM-3 / ADR-0067 D1.)
2. **The held set IS the reconciler's `actual` (rev 2).** `hydrate_actual` reads
   `state.identity.held_snapshot()` (sync, in-process) into `actual`, exactly as
   the `WorkflowLifecycle` arm reads `live_instances()` into `actual.has_live_task`
   (`reconciler_runtime.rs:2206-2209`/`:2166`). The convergence is `desired`
   (running allocs) vs `actual` (held set); on restart `actual = ∅` → re-issue all
   running (RECOVERY). (ADR-0067 D1 / D4 — FEASIBLE, one new match arm.)
3. **The held map is `RwLock<BTreeMap>`, iterated by the North-Star invariant.**
   `parking_lot::RwLock` (sync — the guard never crosses `.await`); `BTreeMap`
   mandatory so `assert_eventually!("running allocs hold a valid SVID")` and
   `held_snapshot` walk a deterministic order across seeds (K5). (ADR-0067 D4.)
4. **The View is RETRY MEMORY, not success facts (rev 2).** `IssueRetry{attempts,
   last_failure_seen_at}` — a failed `IssueSvid` backs off. NO `serial`/`issued_at`
   (serial is a post-dispatch output; `next_view` persists BEFORE dispatch,
   `reconciler_runtime.rs:1222-1226` vs `:1324`); held-ness is `actual`, success is
   the `issued_certificates` row. 6 derive bounds (+`Eq`). (ADR-0067 D8.)
5. **`SvidLifecycle` is level-triggered via `EnqueueEvaluation` (rev 2).**
   `WorkloadLifecycle::reconcile` (`:181`) + the exit observer (`:230-256`) emit/
   submit to the broker for `job/<workload_id>`; broker LWW dedups. Without the
   handoff the reconciler builds but never ticks. (ADR-0067 D5b.)
6. **The trust bundle is HYDRATED — zero CA I/O on the read hot path.** Set at
   boot (`Ca::trust_bundle()` → `IdentityMgr::new`), refreshed by the executor
   (`set_bundle(ca.trust_bundle()?)`), pushed by #40 via the same `set_bundle`
   seam; `current_bundle()` reads in-process. (O3 / ADR-0067 D6.)
7. **No silent issuance — the audit row is bound to issuance.** `issue_and_audit`
   writes `issued_certificates` and refuses the issuance on audit-write failure
   (ADR-0063 D6) — no unaudited `SvidMaterial` reaches the held map. (O5.)
8. **The #40 rotation seam is pre-wired but EMIT-GATED.** The near-expiry branch
   (`running ∧ held(near-expiry)`) exists, keyed off the held cert's real
   `not_after` from `actual` (NOT a View field — rev 2); the
   `StartWorkflow(cert_rotation)` emit is suppressed until #40 registers the kind —
   production wires an empty-registry engine, so a naïve emit would raise
   `UnknownWorkflow` every tick. Restart re-issue (`¬held → IssueSvid`) is RECOVERY,
   a *distinct* branch from this gated rotation. (ADR-0067 D8 / D1.)

---

## Backend instance replacement — `overdrive workload restart` + generation precursor (Mermaid)

**Source:** `docs/feature/backend-instance-replacement/feature-delta.md` (DESIGN) + `design/wave-decisions.md`
**ADR:** ADR-0073
**Date:** 2026-06-29

### C4 Level 1 — System Context

```mermaid
C4Context
  title System Context — Backend instance replacement (GH #249)

  Person(ana, "Ana (platform engineer)", "Rolls a declared workload's instance; trusts `workload describe` as the source of truth")
  Person(peer, "Mesh peer", "Dials `<job>.svc.overdrive.local`; must keep landing the live backend across a cycle")
  System(overdrive, "Overdrive node", "Single binary — control plane + worker + dataplane. Adds `overdrive workload restart <id>`")
  System_Ext(fs, "Local filesystem (redb)", "IntentStore (workloads/<id>, /stop, /generation) + ObservationStore (alloc_status)")
  System_Ext(kernel, "Linux kernel", "netns/veth per /30 backend; dial-by-name responder + intercept (mesh reachability)")

  Rel(ana, overdrive, "Runs `overdrive workload restart <id>` (NEW); confirms via `overdrive workload describe <id>`")
  Rel(peer, overdrive, "Re-resolves the stable F; next connect lands the NEW backend")
  Rel(overdrive, fs, "Atomically increments workloads/<id>/generation + clears /stop (one txn: IncrementU64 + Delete); reconciler reads + places")
  Rel(overdrive, kernel, "Reconciler places a fresh instance (new AllocationId + new workload_addr); F-binding byte-stable")
```

### C4 Level 2 — Container

```mermaid
C4Container
  title Container — `overdrive workload restart` cycle (single node, Phase 2)

  Person(ana, "Ana (operator)")
  Container(cli, "overdrive CLI", "Rust/clap", "NEW `workload restart <id>` → ApiClient::restart_workload → POST /v1/jobs/:id/restart")
  Container(handler, "restart_workload handler", "Rust/axum", "NEW. Parse→404-check (+ /stop read for outcome label)→atomic bump+clear (txn: IncrementU64 + Delete)→enqueue eval→200 {workload_id, outcome}")
  ContainerDb(intent, "IntentStore", "redb (LocalStore)", "workloads/<id> (aggregate) · /stop (sentinel) · /generation (NEW, u64 BE; bumped via NEW TxnOp::IncrementU64)")
  Container(runtime, "Reconciler runtime + broker", "Rust", "hydrate_desired reads generation; drains eval → WorkloadLifecycle::reconcile")
  Container(recon, "WorkloadLifecycle reconciler", "Rust (pure-sync)", "EXTEND. Gates line-520 veto on observed_generation < generation AND scopes it to the current instance (current_alloc, never any-row); places fresh instance; stamps observed_generation; a fresh-instance crash converges (not wedged on a superseded operator-stop row)")
  Container(shim, "action-shim + worker", "Rust", "Executes StopAllocation / StartAllocation → Driver; mints payments-1 (new /30)")
  ContainerDb(obs, "ObservationStore", "redb", "alloc_status rows (A1 Terminated/Operator → A2 Running)")

  Rel(ana, cli, "workload restart <id>")
  Rel(cli, handler, "POST /v1/jobs/:id/restart (empty body)")
  Rel(handler, intent, "get workloads/<id> (404) + get /stop (label); txn[IncrementU64 /generation, Delete /stop]")
  Rel(handler, runtime, "enqueue_workload_lifecycle_eval")
  Rel(runtime, intent, "hydrate_desired: read job + /stop + /generation")
  Rel(runtime, recon, "reconcile(desired{generation}, actual{allocs}, view{observed_generation}, tick)")
  Rel(recon, shim, "Emits StopAllocation (running-origin) then StartAllocation (fresh placement)")
  Rel(shim, obs, "Writes Terminated then new Running row")
  Rel(runtime, obs, "hydrate_actual: read alloc_status")
```

### C4 Level 3 — Component (restart-handler ↔ IntentStore ↔ WorkloadLifecycle)

```mermaid
C4Component
  title Component — generation-gated, current-instance-scoped placement (the line-520 edit)

  Container_Boundary(cp, "overdrive-control-plane") {
    Component(h, "restart_workload (NEW)", "handlers.rs", "parse_workload_id_path → get(for_workload) else NotFound{workloads/<id>} + get(for_workload_stop) for outcome label → txn[IncrementU64 for_workload_generation, Delete for_workload_stop] (Committed; no read-current-gen, no Conflict retry) → enqueue → 200")
    Component(hy, "hydrate_desired arm (EXTEND)", "reconciler_runtime.rs:1659", "Adds read_workload_generation sibling to stop_intent_present; stamps desired.generation")
  }
  Container_Boundary(core, "overdrive-core") {
    Component(ik, "IntentKey::for_workload_generation (EXTEND)", "aggregate/mod.rs:1181", "workloads/<id>/generation — sibling of /stop, /kind")
    Component(st, "WorkloadLifecycleState.generation (EXTEND)", "workload_lifecycle.rs:1038", "u64 hydrated input")
    Component(vw, "WorkloadLifecycleView.observed_generation (EXTEND)", "workload_lifecycle.rs:1179", "u64 #[serde(default)] persisted input")
    Component(rc, "reconcile_inner Run branch (EXTEND)", "workload_lifecycle.rs:485,520,725", "restart_pending = view.observed_generation < desired.generation. veto = !restart_pending && current_alloc(&allocs_vec).is_some_and(is_operator_stopped) — scoped to the CURRENT instance, NOT any(...) across history (superseded operator-stop rows never veto). Current operator-stop ⇒ veto stands (Bug 3). Current crash + stale superseded operator-stop row ⇒ NO veto ⇒ is_restartable crash-restart (R1-crash). restart_pending + Running ⇒ StopAllocation. restart_pending + no-Running ⇒ first_fit_place + stamp observed_generation = desired.generation")
    Component(ca, "current_alloc (NEW, pure)", "workload_lifecycle.rs:863 (next to mint_alloc_id)", "latest-placed alloc = numeric max of mint_alloc_id suffix (NOT BTreeMap/.values() order, which is lexical). No new per-row state; no rkyv AllocStatusRow change")
    Component(mint, "mint_alloc_id (REUSE)", "workload_lifecycle.rs:863", "Exec placement keeps row-count attempt; VM placement uses next_vm_attempt over retained rows + fsynced issued-ID reservation keys, then reserves before dispatch (ADR-0104)")
  }
  ContainerDb(intent, "IntentStore (redb)", "LocalStore", "txn / get — NEW TxnOp::IncrementU64 variant (atomic monotonic bump, read-modify inside the write txn); carries trait contract + concurrency acceptance test")

  Rel(h, ik, "Derives /generation key")
  Rel(h, intent, "get(for_workload) [404] + get(for_workload_stop) [label]; txn[IncrementU64 gen, Delete stop]")
  Rel(hy, ik, "Reads /generation → desired.generation")
  Rel(hy, st, "Populates generation")
  Rel(rc, st, "Reads desired.generation")
  Rel(rc, vw, "Reads + stamps observed_generation")
  Rel(rc, ca, "Scopes the veto to the current instance")
  Rel(rc, mint, "Fresh placement mints payments-1")
```

Six properties the diagrams make explicit:

1. **Clearing the sentinel alone is necessary-but-not-sufficient.** The observed
   `payments-0` Terminated/Operator row persists and the line-520 veto keeps
   firing after the sentinel clear — so the reconciler edit (the generation gate)
   is mandatory, not optional. (ADR-0073 § Context.)
2. **Placement is driven by intent generation, not by reading a past observation
   as a standing veto.** `restart_pending = observed_generation < generation`
   supersedes the stale operator-stop observation-veto. (DDD-3 / DDD-6.)
3. **Bug 3 is preserved by construction.** Only `restart` bumps `/generation`;
   `deploy` never does → after a same-spec deploy `observed == desired`, and the
   workload's **current** instance is the operator-stopped row, so the
   current-instance-scoped veto fires and the workload stays stopped. (DDD-7.)
4. **TOCTOU-safe + monotonic (atomicity Critical resolved).** The bump + clear is
   one `IntentStore::txn` commit carrying the NEW `TxnOp::IncrementU64`
   (read-modify-write *inside* the write txn) + `Delete` — no `get`-then-`Put`
   window, no reliance on an unproduced `Conflict`. redb serializes writers, so
   concurrent restarts queue: two restarts advance `generation` by exactly 2,
   never lose a bump, never step backwards. (DDD-9; ADR-0073 item 4.)
5. **The seam is THIN and reused by #64/#253/#254.** Only `generation` /
   `observed_generation`; no revision rows / RevisionId / retention (those stay
   deferred to #180). The generation value is a standalone sibling key (8-byte
   BE), so no ADR-0048 envelope bump. (DDD-4 / DDD-5.)
6. **The veto is scoped to the CURRENT instance, never all history
   (iteration-3 fix).** `veto = !restart_pending &&
   current_alloc(&allocs_vec).is_some_and(is_operator_stopped)`. A superseded
   prior-generation `payments-0 / Operator` row that `mint_alloc_id` retains (to
   achieve `A1 ≠ A2`) is NEVER the current instance, so it can never re-arm the
   veto. A fresh instance's later crash therefore converges via the existing
   `is_restartable` branch (R1-crash) instead of wedging — the post-iteration-2
   blocking bug fixed. `current_alloc` uses the numeric `mint_alloc_id`-suffix max
   (the `BTreeMap` order is lexical), needs no per-row `generation` field, and so
   adds no rkyv `AllocStatusRow` change / no ADR-0048 envelope bump. (DDD-13;
   ADR-0073 § 5 → "Why the veto must be scoped to the current instance".)

---

## Service-kind VM workload health (GH #257, ADR-0090/0091; proposed ADR-0092)

### C4 Level 1 — System Context

```mermaid
C4Context
  title System Context — Service-kind VM workload health

  Person(ana, "Ana (platform engineer)", "Deploys and diagnoses long-running VM Services")
  Person(peer, "Mesh client", "Sends requests only to eligible Service backends")
  System(overdrive, "Overdrive node", "Admits Service intent, runs VM allocations, probes guest HTTP/TCP, and converges eligibility")
  System_Ext(guest, "VM guest workload", "Cloud Hypervisor guest serving the declared TCP/HTTP endpoint")
  System_Ext(kernel, "Linux VM networking", "Guest address on the guest's dummy device; vsock attachment to the host (GH #295, ADR-0145)")

  Rel(ana, overdrive, "Deploys and describes a VM Service through")
  Rel(peer, overdrive, "Connects to the healthy Service through")
  Rel(overdrive, kernel, "Leases the guest address and attaches the VM over vsock through")
  Rel(overdrive, guest, "Runs and probes HTTP/TCP endpoints on")
  Rel(guest, kernel, "Sends and receives Service traffic through")
```

### C4 Level 2 — Container

```mermaid
C4Container
  title Container — Existing components composed for VM Service health

  Person(ana, "Ana (platform engineer)")
  Person(peer, "Mesh client")

  Container(cli, "overdrive CLI", "Rust / clap", "Parses Service TOML, rejects VM Exec probes locally, submits and describes workloads")
  Container(core, "Typed contracts", "overdrive-core / Rust", "ServiceSpec V3, driver unions, authoritative Service admission, allocation/probe contracts")
  Container(cp, "Control plane + action shim", "Rust / axum", "Persists intent, provisions VM networking, dispatches drivers, commits lifecycle observations")
  Container(worker, "Worker", "Rust / Tokio / Hyper", "VmDriver and shared ProbeRunner execute guest-targeted HTTP/TCP probes; private HTTP connector marks non-loopback dials")
  Container(recon, "Reconcilers", "Rust", "ServiceLifecycle owns startup/readiness and liveness termination; WorkloadLifecycle alone decides restart versus finalization")
  ContainerDb(intent, "IntentStore", "redb / rkyv", "Stores validated ServiceV2 with existing WorkloadDriverV2 union")
  ContainerDb(obs, "ObservationStore", "redb observation adapter", "Stores allocation, probe-result, and backend rows")
  System_Ext(guest, "VM guest", "Cloud Hypervisor guest", "Runs the operator command and serves declared endpoints on workload_addr")
  System_Ext(kernel, "Linux kernel networking", "vsock + Aya forwarding (GH #295)", "Carries host-dialled probes and Service traffic to the guest over vsock")

  Rel(ana, cli, "Runs deploy and workload describe via")
  Rel(cli, core, "Parses and validates the selected driver with")
  Rel(cli, cp, "Submits validated Service intent to")
  Rel(cp, core, "Projects Service intent into allocation contracts from")
  Rel(cp, intent, "Commits admitted Service intent into")
  Rel(cp, kernel, "Leases workload_addr and attaches the VM over vsock through")
  Rel(cp, worker, "Starts the VM and registers probes after Running through")
  Rel(worker, guest, "Runs the declared command inside")
  Rel(worker, kernel, "Dials VM HTTP/TCP probes through the guest-flow owner's GuestStreamDial (ADR-0173) over")
  Rel(worker, obs, "Writes unchanged ProbeResultRow outcomes into")
  Rel(recon, obs, "Reads probe/terminal observations and writes lifecycle, backend, termination, and sole-authority restart outcomes through")
  Rel(peer, kernel, "Sends eligible Service traffic through")
  Rel(kernel, guest, "Delivers probes and Service requests to")
```

The diagram adds no deployment unit. “Containers” are C4 logical containers
inside the existing single `overdrive` binary, plus its existing local stores
and the external guest and kernel networking. Target projection occurs after VM network
provisioning and Running registration; it does not gate Running. Proposed
ADR-0092 changes only the worker's private HTTP socket effect. Proposed
ADR-0096 changes only the existing `ServiceLifecycle` relationship from its
terminal startup decision to the existing backend-row health value: it
constructs the ineligible-row action before the terminal action. The existing
action shim may continue after a row-write error, so this does not establish a
durable terminal-before-withdrawal guarantee on that error path. Neither adds a
container, port, route, lifecycle owner, or persistence boundary.

---

## MicroVM-only workload execution after Exec removal (GH #293)

**Status: all P-293-1 through P-293-6 decisions user-approved on 2026-09-14;
the corrected DESIGN was independently `APPROVED` after overall review
iteration 4 on 2026-09-14 and is authoritative for the complete #293 DESIGN
bundle.**

### C4 Level 1 — System Context

```mermaid
C4Context
  title System Context — MicroVM-only workload execution

  Person(operator, "Platform operator", "Declares, observes, stops, and replaces workloads")
  System(overdrive, "Overdrive node", "Accepts VM/microVM workload intent and converges it through driver-neutral allocation lifecycle")
  System_Ext(guest, "MicroVM guest workload", "Runs the operator command behind the existing guest-honest lifecycle boundary")
  System_Ext(hosthv, "Linux + Cloud Hypervisor host", "Provides KVM, cgroups, and the VM network path (the vsock attachment of GH #295)")

  Rel(operator, overdrive, "Deploys [vm] intent and observes workload lifecycle through")
  Rel(overdrive, guest, "Starts, supervises, probes, stops, and replaces")
  Rel(overdrive, hosthv, "Probes and uses VM execution/network capabilities from")
  Rel(guest, hosthv, "Runs and exchanges traffic through")
```

The removed `[exec]` table is outside the context because it is not part of the
live grammar, DTO, wire, or runtime model; there is no dedicated rejection path,
external Exec workload system, or compatibility adapter. Unsupported/missing
driver input follows the parser's existing ordinary generic failure. The Linux
network path is the vsock microVM attachment of GH #295.

### C4 Level 2 — Container

```mermaid
C4Container
  title Container — Live path after legacy Exec removal

  Person(operator, "Platform operator")

  Container(cli, "overdrive CLI", "Rust / clap", "Parses the sole [vm] driver grammar; ordinary generic errors handle unsupported or missing driver input")
  Container(core, "Typed contracts", "overdrive-core / Rust", "VM-only driver unions, forward-only V1 envelopes, Driver port and DriverRegistry")
  Container(cp, "Control plane + action shim", "Rust / axum", "Persists intent, dispatches driver-neutral allocation actions, and sequences current VM network/mTLS effects")
  Container(recon, "Reconcilers", "Rust", "Own workload policy, fresh allocation identity, replacement handoff, Service health, and reclamation")
  Container(worker, "Worker", "Rust / Tokio", "VmDriver, HTTP/TCP ProbeRunner, and current transparent-mTLS owner")
  Container(host, "Host adapters", "overdrive-host / Rust", "CloudHypervisorVmm, cgroup, store, and Linux capability adapters")
  ContainerDb(intent, "IntentStore", "redb / rkyv", "Writes and reads only the new VM-only WorkloadIntent V1")
  ContainerDb(obs, "ObservationStore", "redb observation adapter", "Stores only new V1 lifecycle rows and occurrences with no Exec reason/source")
  System_Ext(guest, "MicroVM guest", "Cloud Hypervisor guest", "Runs the declared command and reports guest-honest ready/exit")
  System_Ext(network, "Current VM network path", "Linux netns / veth / TAP / nft", "Temporary VM path retained until GH #295")

  Rel(operator, cli, "Runs deploy, stop, restart, and describe through")
  Rel(cli, core, "Parses and validates VM-only live contracts with")
  Rel(cli, cp, "Submits validated workload requests to")
  Rel(cp, intent, "Commits admitted VM workload intent into")
  Rel(cp, recon, "Drives hydrated workload evaluations through")
  Rel(recon, cp, "Returns existing driver-neutral allocation actions to")
  Rel(cp, core, "Routes action payloads through DriverRegistry from")
  Rel(cp, worker, "Starts and stops exact VM allocations through")
  Rel(worker, host, "Creates and terminates VMM processes through")
  Rel(host, guest, "Boots and controls")
  Rel(cp, network, "Provisions and tears down the current VM path through")
  Rel(worker, network, "Installs and serves current VM transparent mTLS through")
  Rel(cp, obs, "Publishes allocation lifecycle and reads prior state from")
  Rel(recon, obs, "Hydrates lifecycle and health facts from")
```

The C4 containers are logical components inside the existing single Overdrive
binary and current local stores. No container is created by #293. The absence
of `ExecDriver` is deliberate; `DriverRegistry` remains because routing,
stop/finalize ownership, exit observation, and future microVM-family capability
composition already depend on it. The `network` container is explicitly the
current production VM path and must not be read as the selected #295 design.
The relationship order is current VM network provision → guest-ready driver
start → accepted `Running` row → transparent-mTLS intercept install → VM guest
command release. Intercept success does not gate the already-accepted Running
row; failure produces the existing later dominating `Failed` result and
withholds the guest command.

## vsock microVM attachment (GH #295)

**Status: Accepted**, with the decision dates stated in
[brief.md § *vsock microVM attachment (GH #295)*](brief.md#vsock-microvm-attachment-gh-295).
GW-LOCAL (only the guest gateway is host-local in the guest prefix,
ADR-0152), PROBE-NOSAMPLE (a VM probe refused by node capacity or quiescence
records no sample, ADR-0187), LEGB-DIAL (leg-B marks and binds `127.0.0.1`
for a peer inside the guest prefix, ADR-0190), PROBE-RUN-COUNT (every
probe run counts once, its streak recorded by the probe runner and the
threshold applied by ServiceLifecycle at read time, with D-1 retrying a
failed liveness stop on the next row still past the threshold, ADR-0191)
and PROBE-NOSAMPLE-EVENT (a probe run that writes no row emits one
not-sampled event, ADR-0192) were approved by the user on 2026-10-13;
the DNS path below uses GW-LOCAL and same-node mesh leg-B to a VM uses
LEGB-DIAL. Exact contracts live in the
[#295 feature delta](../../feature/netns-density-295/feature-delta.md). The
shared-bridge diagrams this section replaces are superseded by ADR-0145.

### C4 Level 1 — System Context

```mermaid
C4Context
  title System Context — VM guest transport over vsock (#295)

  Person(op, "Platform operator", "Deploys and observes workloads")
  System(node, "Overdrive node", "overdrive serve on the appliance OS")
  System_Boundary(vm, "MicroVM allocation") {
    System(guest, "Guest workload", "Unmodified application; no NIC; workload address on a dummy device")
  }
  System_Ext(peer, "Remote mesh peer", "Workload on another node")
  System_Ext(ext, "Non-mesh destination", "External address")

  Rel(op, node, "Deploys workloads to", "overdrive deploy")
  Rel(node, guest, "Launches, probes and opens inbound flows to", "virtio-vsock, kernel vhost")
  Rel(guest, node, "Requests outbound flows and reports READY to", "virtio-vsock")
  Rel(peer, node, "Connects with mTLS to", "TCP + kTLS")
  Rel(node, peer, "Originates mTLS to", "TCP + kTLS")
  Rel(node, ext, "Forwards non-mesh guest traffic to", "TCP / UDP, kernel-forwarded")
```

### C4 Level 2 — Container

```mermaid
C4Container
  title Container — guest transport on one node (#295)

  Person(op, "Platform operator")
  Container(cli, "overdrive CLI", "Rust", "overdrive deploy")
  Container(cp, "Guest-flow owner", "Rust, overdrive-control-plane::guest_network", "Leases, CIDs, launch tokens, flow and control listeners, control sessions, pairing, GuestStreamDial")
  Container(fwd, "Host flow forwarder", "C kernel module ovd_fwd via overdrive-fwd (ADR-0197)", "Event-driven pair forwarding: peek, send, consume only the accepted bytes; vsock end classification; one end record per pair")
  Container(mtls, "mTLS worker and enforcement", "Rust, overdrive-worker + overdrive-dataplane", "leg-F (registered mesh flows), leg-C; the enforcement dials and relays leg-S (LEGS-DIAL)")
  Container(probe, "VM probe runner", "Rust, overdrive-worker", "TCP and HTTP probes of VM services")
  Container(drv, "VmDriver", "Rust, overdrive-worker", "Beacon listener on the node beacon port (default 1234); VMM lifecycle")
  Container(resolve, "Mesh resolution", "Rust, ServiceBackendsResolve", "Classifies TCP destinations by frontend, VIP and backend")
  Container(dns, "DnsResponder", "Rust", "Node DNS, wildcard bind on port 53")
  Container(nft, "Host firewall", "nftables, constant rules", "Diverts to leg-C; refuses other guest-prefix traffic; rejects marked owner sockets to host-internal destinations")
  Container(vmm, "Cloud Hypervisor fork", "VMM, backend=vhost-kernel", "Opens its own vhost-vsock device; exits on guest reset because the launcher passes --guest-reset-action exit-vmm (ADR-0182)")
  Container(init, "overdrive-init", "Rust, guest PID 1", "Guest network configuration, guest flow owner, control session, beacon")
  Container(gfwd, "Guest capture and forwarder", "Aya eBPF capture + C module ovd_fwd in the guest kernel", "Captures ordinary sockets; forwards each pair; classifies vsock ends")
  System_Ext(peer, "Remote mesh peer")
  System_Ext(ext, "Non-mesh destination")

  Rel(op, cli, "Runs deploy through")
  Rel(cli, cp, "Submits workload intent that provisions leases in")
  Rel(drv, vmm, "Launches with CID, launch token and the node's bound vsock ports")
  Rel(vmm, gfwd, "Carries guest virtqueues for")
  Rel(init, drv, "Reports READY and exit status to", "vsock beacon port (default 1234)")
  Rel(init, cp, "Holds its control session with", "vsock control port (default 1243)")
  Rel(init, cp, "Opens outbound flows to", "vsock stream port (default 1240)")
  Rel(cp, init, "Opens host-initiated flows to", "vsock 1242")
  Rel(init, gfwd, "Loads capture programs and attaches pairs in", "bpf links; /dev/ovd_fwd")
  Rel(cp, fwd, "Attaches, watches and aborts pairs in, and reads end records from", "/dev/ovd_fwd")
  Rel(cp, resolve, "Classifies guest TCP destinations through", "MtlsResolve")
  Rel(cp, mtls, "Registers resolved mesh flows with", "in-process call")
  Rel(fwd, mtls, "Forwards guest mesh TCP to", "loopback TCP to leg-F")
  Rel(mtls, peer, "Originates mTLS to", "leg-B")
  Rel(mtls, nft, "Dials same-node leg-B to a VM through", "SO_MARK 0x1, bound 127.0.0.1, fwmark table 100 to leg-C on lo")
  Rel(peer, nft, "Sends inbound mTLS through")
  Rel(nft, mtls, "Diverts inbound guest-prefix TCP to", "TPROXY to leg-C")
  Rel(mtls, cp, "Dials VM backends for leg-S through", "GuestStreamDial")
  Rel(probe, cp, "Dials VM service ports through", "GuestStreamDial")
  Rel(fwd, ext, "Forwards non-mesh guest traffic to", "owner TCP / UDP socket")
  Rel(fwd, dns, "Delivers guest DNS datagrams to", "UDP to gateway:53 on lo, GW-LOCAL")
```

Every container above that runs inside `overdrive serve` is composed over
driven adapters the `serve` composition root passes to `run_server` as one
required bundle per boot (ADR-0219), the persistent stores and the
workload-identity CA's factory included; the three vsock ports are a field
of the server's configuration value (ADR-0218; a node configuration file
that sets them is GH #327).

leg-S's use of `GuestStreamDial` is a userspace kTLS↔vsock relay
([ADR-0186](adr-0186-leg-s-reaches-vm-backends-through-a-temporary-vsock-relay-until-303.md))
and is deleted when [GH #303](https://github.com/overdrive-sh/overdrive/issues/303)
lands; the host then forwards ciphertext through the in-kernel forwarder
([ADR-0197](adr-0197-guest-flows-are-forwarded-by-an-event-driven-in-kernel-forwarder.md);
its module, control interface, end classification and datagram mode are
ADR-0198 to ADR-0206). The host side is guest-neutral
([ADR-0207](adr-0207-the-host-side-guest-flow-protocol-is-guest-neutral.md));
the guest components drawn here are those of a Linux guest, and a guest that
runs no Linux kernel is [GH #321](https://github.com/overdrive-sh/overdrive/issues/321). A VM probe
dial stands outside the allocation's flow quota, and one refused for node
capacity or quiescence records no sample
([ADR-0187](adr-0187-a-vm-probe-refused-by-node-capacity-or-quiescence-records-no-sample.md));
each written probe run counts once toward its threshold
([ADR-0191](adr-0191-the-probe-runner-records-each-runs-streak-and-servicelifecycle-applies-thresholds-at-read.md)).
Same-node leg-B to a VM sets the intercept mark `0x1` and binds `127.0.0.1`,
so the existing `fwmark 0x1 → table 100` rule delivers it on `lo` and TPROXY
assigns it to leg-C, with no route covering the prefix except the gateway
`/32`
([ADR-0190](adr-0190-leg-b-marks-and-loopback-binds-same-node-vm-dials.md));
a marked dial to an unregistered tuple is refused by the constant
guest-prefix rules (ADR-0172). This holds while Overdrive is single-node
([#317](https://github.com/overdrive-sh/overdrive/issues/317)). Exec and
process workloads keep leg-S's and the probe runner's plaintext TCP connect to
`workload_addr:port`.

### C4 Level 3 — Component (guest-flow owner)

```mermaid
C4Component
  title Component — guest-flow owner inside overdrive serve (#295)

  Container_Boundary(owner, "overdrive-control-plane::guest_network") {
    Component(pool, "Guest lease pool", "Rust", "Assigns address, CID and launch token; releases after VMM exit")
    Component(sessions, "Control sessions", "Rust", "One live session per CID, claimed on a matching live token")
    Component(flows, "Flow table and pairing", "Rust", "Admits flows against node capacity and the allocation quota; pairs out of band")
    Component(dial, "GuestStreamDial", "Rust", "Resolves a target to an Active VM lease and declared port; opens a host-initiated flow")
    Component(ends, "Flow-end dispatch", "Rust", "Reads the forwarder's end records; releases each flow's quota place and node slot and closes its sockets")
    Component(quiesce, "Quiescence", "Rust", "Counted move-only holds; reopens admission at zero")
  }
  Container(fwd, "Host flow forwarder", "ovd_fwd via overdrive-fwd")
  Container(sup, "Recovery supervisor", "ADR-0124")
  Container(mtls, "Inbound mTLS enforcement", "overdrive-dataplane HostMtlsEnforcement, leg-S")
  Container(probe, "VM probe runner")

  Rel(mtls, dial, "Requests a guest stream from")
  Rel(probe, dial, "Requests a guest stream from")
  Rel(dial, pool, "Looks up the Active lease and declared ports in")
  Rel(dial, sessions, "Awaits the pairing reply of its host-initiated flow on")
  Rel(flows, sessions, "Receives pairing replies through")
  Rel(flows, fwd, "Attaches and aborts pairs through")
  Rel(dial, fwd, "Watches each dialled vsock through")
  Rel(fwd, ends, "Delivers one end record per pair to")
  Rel(sup, quiesce, "Takes and restores holds on")
  Rel(quiesce, flows, "Closes and reopens admission of")
```

### Dynamic sequence — deploy and activation

```mermaid
sequenceDiagram
    participant CP as Action shim
    participant Pool as Guest lease pool
    participant Drv as VmDriver
    participant VMM as CH fork
    participant Init as overdrive-init
    participant Own as Guest-flow owner
    participant M as mTLS lifecycle
    CP->>Pool: assigns address, CID and launch token
    CP->>Own: provisions the CID
    CP->>Drv: starts the allocation
    Drv->>VMM: launches with --vsock cid=N,backend=vhost-kernel and the token
    VMM->>VMM: opens /dev/vhost-vsock and sets the CID
    Init->>Own: opens the control session with the launch token
    Init->>Drv: sends READY with the launch token
    Drv->>CP: reports READY
    CP->>CP: writes the Running row
    CP->>M: makes the allocation intercept-live
    CP->>Own: activates the allocation (requires the control session)
    CP->>Drv: releases EXEC
```

### Dynamic sequence — host platform client dials a VM port

```mermaid
sequenceDiagram
    participant S as leg-S or VM probe runner
    participant Own as Guest-flow owner
    participant G as overdrive-init
    participant App as Guest application
    S->>Own: dials workload_addr:port
    Own->>Own: checks Active lease, declared port, live session, admission
    Own->>G: opens a vsock flow to port 1242 with TcpAccept (peer gateway:0, launch token)
    G->>App: connects from the gateway, bounded by GUEST_INBOUND_CONNECT_TIMEOUT
    App-->>G: accepts the connection
    G->>Own: replies Paired on the control session
    Own-->>S: returns the guest stream
    S->>G: relays bytes over the stream
    G->>App: forwards bytes in the guest kernel
    Note over Own,S: Refused / TimedOut from the guest, or no reply before GUEST_DIAL_PAIRING_DEADLINE, returns a typed dial error
```

### Dynamic sequence — guest outbound flow and its end

```mermaid
sequenceDiagram
    participant App as Guest application
    participant GF as Guest forwarder
    participant G as overdrive-init
    participant Own as Guest-flow owner
    participant F as Host forwarder
    participant D as Destination (leg-F or non-mesh)
    App->>G: connects to a destination (captured to the guest intake)
    Note over App,GF: early bytes wait in the intake child's receive queue
    G->>Own: opens a flow vsock with the request and launch token
    Own->>Own: applies policy, resolves mesh once, admits against the quota
    Own->>D: connects the host-facing socket
    Own->>F: attaches the pair once the connect completed
    Own->>G: sends Paired on the control session
    G->>GF: attaches the intake child to its flow vsock
    GF->>F: forwards payload through the flow vsock
    F->>D: forwards payload in the host kernel
    App->>GF: half-closes its write side
    GF->>F: sends vsock SHUTDOWN with SEND only after the last byte
    F->>D: classifies a clean half-close and shuts down the write side after the last accepted byte
    F->>Own: queues the pair's end record once both directions ended
```

### Dynamic sequence — guest reset ends the VMM

```mermaid
sequenceDiagram
    participant Guest as Guest kernel
    participant VMM as CH fork
    participant K as Host kernel vhost-vsock
    participant Own as Guest-flow owner
    participant Drv as VmDriver
    participant Pool as Teardown and lease pool
    Guest->>Guest: panics on a PID-1 crash and resets
    Guest->>VMM: signals reset
    VMM->>VMM: exits instead of rebooting in place
    VMM->>K: closes its vhost-vsock descriptor
    K->>K: resets every host vsock of that guest (orphan sweep)
    K->>Own: the host forwarder aborts each pair and queues its end record
    VMM-->>Drv: reports VMM exit
    Drv->>Pool: reports the ended launch
    Note over Pool: the lease is released only after the VMM has exited
```

The VMM step "exits instead of rebooting in place" is upstream's
`--guest-reset-action exit-vmm`, which the launcher passes on every launch
(ADR-0182, amended 2026-11-20); the fork carries no reset change. The driver classifies the exit as a crash because the guest sent
no exit report.

On a `serve` restart, boot reclamation ends every VM the new process does not
supervise before any lease is assigned; VMs do not survive a restart
([GH #312](https://github.com/overdrive-sh/overdrive/issues/312)).

<a id="public-ingress-gateway-route-domain-context"></a>

## Public ingress gateway Route/domain context map (GH #54; Route ADR-0221; Domain ADR-0223, 0225, 0228, 0241)

Proposed — reconstructed on main 549d78fa6, pending independent review
(2026-11-01). This map records domain ownership and Published Language only.
Exact contracts remain in the
[public-ingress feature delta](../../feature/public-ingress-gateway/feature-delta.md).

```mermaid
flowchart LR
    OP["Operator<br/>Route + manual Public Certified Key"]

    subgraph Core["Core subdomains"]
        PI["Public Ingress<br/>Public Route Set · GatewayApplicationOwner<br/>Public Listener"]
        SL["Workload Orchestration / Service Lifecycle<br/>Service Listener · Backend Eligibility"]
        SD["Service Dataplane<br/>ordinary Service-map programming · cgroup-BPF receipt<br/>XDP wire path unchanged"]
    end

    subgraph Supporting["Supporting subdomains"]
        CK["Public Certified-Key Custody<br/>Public Certificate · Origin Private Key<br/>Certified Key Generation"]
        WI["Workload Identity<br/>Gateway Identity Slot/Lifecycle<br/>gateway-client exact-peer mTLS"]
    end

    OP -->|"Published Language — Route deployment"| PI
    OP -->|"Published Language — Install/Replace Certified Key"| CK
    PI -->|"Service Listener Reference → exact frontend; prepared upstream socket + ServiceKey"| SD
    SL -->|"Published Language — ServiceBackendRow; gateway is not a consumer"| SD
    SD -->|"BPF Selection Receipt + exact applied Backend.workload_identity"| PI
    PI -->|"connected socket + receipt-selected identity"| WI
    CK -->|"opaque usable resolver snapshot"| PI
    WI -->|"gateway-SVID exact-peer authenticated upstream stream"| PI
```

Public Ingress and Public Certified-Key Custody are new. Service Dataplane and
Workload Identity are extended at their existing selection and trust boundaries.
The gateway connector owns the connect call; the dataplane adapter prepares the
socket and owns receipt and identity state; Workload Identity owns the SVID and
peer authentication. Receipt ownership is
[ADR-0228](adr-0228-dataplane-selection-receipt-ownership.md); Applied Backend
Identity Association ownership is
[ADR-0347](adr-0347-dataplane-backend-identity-association-carries-the-workload-identity.md)
(the association carries the workload identity and follows the workload programmed at the endpoint).

---

<a id="public-ingress-gateway-canonical-c4"></a>

## Public ingress gateway canonical System and Application C4 (GH #54; System ADR-0220, 0223, 0224, 0229, 0230, 0234; Application ADR-0222, 0226, 0227, 0231–0240, 0242, 0243, 0248; data path ADR-0244–0247, 0249–0254)

Proposed — pending independent review. Decision sources: placement
[ADR-0220](adr-0220-embed-single-node-public-ingress-in-overdrive-serve.md),
admission [ADR-0222](adr-0222-public-ingress-route-and-gateway-application-owner.md),
status [ADR-0227](adr-0227-redacted-operator-gateway-status.md), custody
[ADR-0223](adr-0223-producer-neutral-public-certified-key-custody.md) and
[ADR-0231](adr-0231-preserve-last-usable-public-certified-key-replacement.md),
selection and packet entry [ADR-0224](adr-0224-existing-cgroup-bpf-gateway-backend-selection.md),
socket preparation [ADR-0243](adr-0243-gateway-upstream-sockets-are-prepared-by-the-dataplane-adapter.md),
receipt [ADR-0232](adr-0232-gateway-connect-selected-backend-receipt.md),
identity publication [ADR-0233](adr-0233-commit-gated-backend-identity-publication.md),
availability [ADR-0242](adr-0242-backend-unavailability-is-a-typed-outcome-at-the-gateway-consuming-port.md),
Gateway SVID [ADR-0225](adr-0225-dedicated-gateway-svid-identity-lifecycle.md) and
exact-peer mTLS [ADR-0234](adr-0234-exact-peer-gateway-client-mtls.md), public
protocol [ADR-0226](adr-0226-public-listener-tls13-only.md),
[0235](adr-0235-public-http11-only.md)–[0240](adr-0240-single-upstream-attempt-per-public-request.md);
data path: kernel TLS after a userspace handshake
[ADR-0244](adr-0244-gateway-legs-use-kernel-tls-after-a-userspace-rustls-handshake.md),
gateway-owned head parsing and framing
[ADR-0245](adr-0245-gateway-parses-http11-heads-and-owns-message-framing.md), pipe
invariant [ADR-0246](adr-0246-relay-splices-into-an-empty-private-pipe-of-at-least-64-kib.md),
full-duplex exchange
[ADR-0247](adr-0247-gateway-exchange-is-full-duplex.md)
and lingering close [ADR-0254](adr-0254-gateway-ends-an-early-response-with-a-lingering-close.md);
ledger order [ADR-0248](adr-0248-connector-reserves-its-cleanup-ledger-slot-before-preparation.md);
cipher set [ADR-0249](adr-0249-gateway-legs-offer-only-aes-gcm-tls13-suites.md); no KeyUpdate
origination [ADR-0250](adr-0250-gateway-never-originates-a-tls-keyupdate.md); framing rejection,
interim responses and close-delimited responses
[ADR-0251](adr-0251-gateway-rejects-ambiguous-http-framing.md),
[0252](adr-0252-gateway-forwards-interim-100-and-expect.md),
[0253](adr-0253-gateway-supports-close-delimited-and-http10-length-responses.md).
Shutdown order is in the feature delta, D5 section (c).

The upstream path is: gateway socket (prepared by the dataplane adapter in the
`serve` task) → registered `cgroup/connect4` selection → marked, loopback-bound
dial through table 100 → TPROXY to leg-C → rustls server handshake and kTLS →
`GuestStreamDial` over vsock → guest. There is no veth, TAP or per-workload
network namespace. XDP wire ingress is unchanged and backend enumeration and
selection remain outside the gateway. The boot sentinel proves the
registered-connect, hook and receipt edge by consuming a canonical `NoBackend`
before any gateway identity use, on a sentinel `ServiceKey` rather than the
Route's Service. The gate makes no connect to the Route's Service, so no Service
property (reachability, backends, health, authentication) gates the bind.
Exact-peer mTLS runs per request only.

### C4 Level 1 — System Context

```mermaid
C4Context
  title Public ingress gateway — system context

  Person(user, "External application user", "Trusts public Web PKI; holds no SPIFFE identity")
  Person(operator, "Overdrive operator", "Starts the node and deploys Service + Route intent")

  System(overdrive, "Overdrive node", "One overdrive process: operator control plane, public gateway and existing allocation identity/Service dataplane owners")
  System_Ext(dns, "Public DNS/network", "Delivers the exact hostname to this node on TCP/443")
  System_Ext(files, "Operator-managed certified-key files", "Public chain + matching PKCS#8 origin key")
  System_Ext(workload, "Service workload", "Identity-unaware application in a microVM behind the existing Service dataplane and leg-C mTLS termination")

  Rel(operator, overdrive, "Runs serve and deploys Service/Route through", "operator mTLS API")
  Rel(operator, files, "Atomically supplies/rotates")
  Rel(overdrive, files, "Reads, validates, protects and consumes")
  Rel(user, dns, "Resolves hostname through", "DNS")
  Rel(user, overdrive, "Sends public request to", "TLS 1.3 + HTTP/1.1 TCP/443")
  Rel(overdrive, workload, "Routes through cgroup-BPF selection, leg-C and vsock with gateway-SVID exact-peer mTLS to")
```

### C4 Level 2 — Container

```mermaid
C4Container
  title Public ingress gateway — logical containers in one overdrive process

  Person(user, "External application user")
  Person(operator, "Overdrive operator")
  System_Ext(files, "Manual certified-key files")
  System_Ext(workload, "Service workload (guest)")

  Container_Boundary(process, "overdrive serve — one process") {
    Container(cliapi, "Operator control plane", "overdrive-cli + overdrive-control-plane / axum", "Route deploy, gateway config/status, sole process lifecycle owner")
    Container(gateway, "Public gateway library", "overdrive-gateway", "Route/key owner, current/draining application, dynamic public TLS/HTTP and connector")
    Container(hostcrypto, "Host adapters", "overdrive-host", "Distinct PublicCertifiedKeyAeadCodec over the node KEK")
    Container(service, "Service convergence", "ServiceLifecycle + ServiceMapHydrator", "Publishes eligibility and programs Service maps on the ordinary path")
    Container(dataplane, "Service dataplane", "EbpfDataplane + cgroup-BPF", "Prepares gateway upstream sockets; owns selection receipt and immutable selected identity; XDP unchanged")
    Container(mtls, "Gateway-client mTLS, kernel-TLS relay and leg-C", "overdrive-dataplane mtls + gateway_relay", "Exact-peer client over the prepared socket; kernel-TLS relay for both gateway legs (userspace rustls handshake, kTLS record layer, spliced bodies); node-shared leg-C terminates mTLS, arms kTLS and relays")
    Container(flowowner, "Guest-flow owner", "overdrive-control-plane guest_network", "Opens the vsock flow to the guest (GuestStreamDial)")
  }

  ContainerDb(intent, "IntentStore", "redb + rkyv", "Public Route Set, protected certified key, workload/VIP inputs")
  ContainerDb(obs, "ObservationStore", "redb + rkyv", "Certified-key/application status, existing hydration and issuance audit")

  Rel(operator, cliapi, "Configures serve and deploys Service/Route through", "operator mTLS")
  Rel(cliapi, intent, "Commits typed Route/workload intent into")
  Rel(cliapi, gateway, "Composes, queries and drains")
  Rel(files, gateway, "Supplies manual chain/key to")
  Rel(gateway, intent, "Persists protected key and reads Route/target inputs from")
  Rel(gateway, hostcrypto, "Seals/opens the protected origin key through")
  Rel(gateway, obs, "Publishes custody/application status to")
  Rel(user, gateway, "Sends HTTPS request to", "TLS 1.3 HTTP/1.1")
  Rel(service, obs, "Publishes/reads Service backend and hydration rows through")
  Rel(service, dataplane, "Applies current eligible backend projection to")
  Rel(gateway, dataplane, "Obtains a prepared registered socket and the receipt-selected identity from")
  Rel(gateway, mtls, "Requests exact-peer mTLS over the connected socket from")
  Rel(mtls, flowowner, "After leg-C termination, relays plaintext through")
  Rel(flowowner, workload, "Delivers the stream over vsock to")
```

### C4 Level 3 — `overdrive-gateway` and adjacent owners

```mermaid
C4Component
  title Public ingress gateway — active application and BPF-owned selection

  Person(user, "External application user")
  Person(operator, "Overdrive operator")
  System_Ext(files, "Manual certified-key files")
  System_Ext(workload, "Service workload (guest)")

  Container_Boundary(cp, "overdrive-control-plane") {
    Component(routeapi, "Route API + deploy dispatch", "axum + typed wire", "POST/DELETE Route and GET gateway status")
    Component(serve, "serve composition + ServerHandle", "Tokio owner", "Constructs the gateway from BootAdapters.gateway; runs the gateway stage first in shutdown")
    Component(appstate, "AppState.gateway: GatewayAppStateComposition", "Clone-safe Arc/handle bundle", "Identity reads/actions and optional GatewayRouteCommands and GatewayStatusReads; no backend input")
    Component(dispatch, "Dataplane action dispatch", "action_shim", "Executes DataplaneUpdateService (unchanged) and Gateway SVID actions")
    Component(svidexec, "Gateway SVID actions", "action shim", "Issue/audit/epoch-checked hold; no drop action (disable clears the slot synchronously)")
  }

  Container_Boundary(host, "overdrive-host") {
    Component(keycodec, "PublicCertifiedKeyAeadCodec", "host crypto adapter", "Distinct HKDF/AES-GCM public-origin-key domain over the existing Kek")
  }

  Container_Boundary(gw, "overdrive-gateway") {
    Component(builder, "UnboundGatewayBuilder → GatewayBuilder", "typestate composition", "Validates config, opens Route and custody, then starts the gateway tasks")
    Component(handle, "GatewayHandle task tree + shutdown", "cancellation + JoinHandle/JoinSet", "Owns every gateway task; drains, sweeps intents and retires identity")
    Component(control, "GatewayRouteCommands + GatewayStatusReads", "two cloneable capabilities (R-25)", "The Route write handle, and the ID-scoped application/certified-key status reads; a status-only caller cannot reach the write handle; owns no task")
    Component(routeset, "PublicRouteSetOwner", "bounded single-owner task", "Serializes singleton apply/withdraw and persists before reply")
    Component(source, "ManualCertifiedKeySource", "read-only host adapter", "Reads bounded protected files and produces a validated candidate")
    Component(custody, "PublicCertifiedKeyCustody", "bounded single-owner task", "Validates/builds usable candidate, seals/persists, publishes opaque Current, then writes status")
    Component(frontend, "IntentServiceFrontendResolver", "ServiceFrontendResolve adapter", "Joins exact WorkloadIntent listener with allocator-issued VIP")
    Component(app, "GatewayApplicationOwner", "ArcSwapOption + generation leases", "Promotes Current; counts connections/requests; owns dynamic listener/status")
    Component(connector, "GatewayUpstreamConnector", "prepared socket + cleanup guard", "Connects the prepared socket, consumes the receipt, never selects a backend")
    Component(runtime, "Public Gateway Runtime", "gateway-owned HTTP/1.1 head parser + exchange driver", "Snapshots Current before TLS; parses only message heads and framing lines; drives two concurrent halves per request over the relay port")
  }

  Container_Boundary(recon, "overdrive-reconcilers") {
    Component(hydrator, "ServiceMapHydrator", "existing Reconciler", "Programs SERVICE_MAP/BACKEND_MAP/REVERSE_NAT_MAP for VM backends; unchanged")
    Component(svid, "GatewaySvidLifecycle", "pure sibling Reconciler", "Carries checked desired epoch through the Issue Gateway SVID action; disable is a synchronous slot clear")
  }

  Container_Boundary(dp, "dataplane / mTLS owners") {
    Component(prep, "Upstream socket preparation", "EbpfDataplane", "Creates the socket in the serve task, marks it, binds 127.0.0.1, reads SO_COOKIE and registers (cookie, ServiceKey)")
    Component(registry, "Gateway Connect Registry + gateway selection cgroup/connect4 program", "EbpfDataplane + BPF (separate gateway program; the cgroup_connect4_service it sat beside is removed, ADR-0322)", "Registered sockets select via Maglev (BACKEND_MAP.healthy is not read) and record Selected BackendId or NoBackend")
    Component(assoc, "Service-map commit guard + Applied Backend Identity", "EbpfDataplane", "Outer-map commit publishes selection before the BackendId-to-applied-Backend.workload_identity association (the workload most recently programmed at the endpoint) becomes readable")
    Component(slot, "Gateway Identity Slot + ClientIdentityAccess", "dedicated holder/capability", "Owns desired epoch + audited SVID + the process-local issuance-failure record the owner projects onto the status row (ADR-0274); only crate-private clock-checked client use may borrow material")
    Component(gmtls, "HostGatewayClientMtls", "rustls client", "Presents leaf+intermediate, roots at the bundle anchor, pins the exact selected SPIFFE peer, then arms kernel TLS through the relay")
    Component(relay, "HostGatewayRelay", "overdrive-dataplane gateway_relay; rustls KernelConnection + kTLS + splice", "Completes the public TLS 1.3 handshake and arms kTLS; reads heads through their terminator; handles KeyUpdate, NewSessionTicket and close_notify per leg; splices body octets between the two kTLS sockets through a private 64 KiB pipe; Earned-Trust probe before bind")
    Component(legc, "leg-C enforcement", "overdrive-dataplane mtls inbound", "TPROXY-accepted; rustls server handshake, kTLS, relay through GuestStreamDial")
    Component(xdp, "XDP wire programs", "existing owner", "Unchanged")
  }

  ContainerDb(intent, "IntentStore", "redb/rkyv", "Route set, protected key, workload/VIP inputs")
  ContainerDb(obs, "ObservationStore", "redb/rkyv", "Independent custody/application status and audit rows")

  Rel(operator, routeapi, "Deploys/withdraws Route and reads status through")
  Rel(serve, builder, "Composes and starts")
  Rel(builder, handle, "Transfers every started gateway task into")
  Rel(serve, handle, "Runs the first shutdown stage through")
  Rel(builder, appstate, "Installs one gateway composition in")
  Rel(builder, control, "Returns the non-owning control capability with")
  Rel(routeapi, control, "Submits Route commands and reads redacted gateway status through")
  Rel(control, routeset, "Obtains the typed Route command handle from")
  Rel(control, obs, "Point-reads ID-scoped application/certified-key status from")
  Rel(routeset, intent, "Persists complete Public Route Set into")
  Rel(handle, routeset, "Cancels and joins after connection drain")
  Rel(files, source, "Supplies chain/key to")
  Rel(source, custody, "Submits a bounded candidate through the producer-neutral install command")
  Rel(handle, source, "Cancels and joins after connection drain")
  Rel(handle, custody, "Cancels and joins after source")
  Rel(custody, keycodec, "Seals/opens protected origin key through")
  Rel(custody, intent, "Persists the already validated protected generation into")
  Rel(custody, app, "After persistence, publishes the prebuilt opaque usable generation to")
  Rel(intent, app, "Wakes authoritative Route/target resolution in")
  Rel(app, frontend, "Resolves exact stable Service Listener Reference through")
  Rel(handle, app, "Cancels and joins after every generation retires")
  Rel(app, runtime, "Publishes Current connection-admission object to")
  Rel(handle, runtime, "Stops listener then drains/force-joins every connection in")
  Rel(user, runtime, "Sends public requests over TLS 1.3 HTTP/1.1 TCP/443 to")
  Rel(custody, obs, "After opaque publication, writes/repairs redacted custody status to")
  Rel(app, obs, "Writes active lifecycle status and the SVID issuance-failure occurrence record (ADR-0274) to")
  Rel(hydrator, dispatch, "Emits DataplaneUpdateService to")
  Rel(dispatch, assoc, "Serializes BACKEND/inner/reverse staging, outer swap and Applied publication through")
  Rel(runtime, connector, "Requests upstream for retained frontend")
  Rel(connector, prep, "Obtains a prepared registered socket from")
  Rel(prep, registry, "Registers cookie/ServiceKey in")
  Rel(connector, registry, "Connects through and consumes the receipt from")
  Rel(registry, assoc, "After receipt, resolves selected BackendId through the same read guard in")
  Rel(connector, gmtls, "Passes connected fd + exact selected SpiffeId to")
  Rel(svid, svidexec, "Emits Issue Gateway SVID")
  Rel(svidexec, slot, "Holds/replaces audited material under the exact desired epoch, and records each confirmed issuance failure, in")
  Rel(app, slot, "Reads the held identity and the issuance-failure record from")
  Rel(gmtls, slot, "Uses the closed clock-checked identity capability; receives no raw getter from")
  Rel(gmtls, legc, "Handshakes with the allocation SVID presented by")
  Rel(legc, workload, "Relays plaintext over vsock to")
  Rel(gmtls, relay, "Arms the authenticated socket as kernel TLS through")
  Rel(gmtls, runtime, "Returns the opaque sealed authenticated kernel-TLS upstream leg to")
  Rel(runtime, relay, "Reads heads, writes heads and framing, and relays body octets through")
  Rel(user, relay, "Completes the public TLS 1.3 handshake with, then sends kernel-TLS records to")
  Rel(relay, legc, "Relays request body octets by splice to the kernel-TLS upstream socket of")
```

Architecture enforcement keeps
`control-plane -> {gateway,dataplane,reconcilers} -> core`,
`dataplane -> gateway` only for connect and mTLS port contracts, and
`gateway -> host -> core` acyclic. `dst-lint` applies only its existing
crate-class rules; by review rule (no lint clause) gateway code does not import
`ServiceBackendRow`/raw map symbols or allocation IdentityRead/
InterceptedConnection in gateway-client modules, and the upstream
socket preparation operation is called only by the gateway connector. BPF POD tests pin receipt
layout; XDP wire programs remain unchanged.


## Metal run isolation proposed

**PROPOSED, 2026-11-08.** [Exact contract, evidence and approval decisions](../../feature/metal-run-isolation/feature-delta.md#wave-design--ref-status-and-authority). No new service, scheduler, product runtime port or outer guest per whole invocation is introduced.

### System context

```mermaid
C4Context
    title Metal run isolation — proposed system context
    Person(engineer, "Marcus / coding agent", "Verifies independent Git worktrees")
    System(tooling, "Existing Metal verification tooling", "Owns checkout identity, invocation execution and retained results")
    System_Ext(worktrees, "Git worktrees", "Independent source and build owners")
    System_Ext(physical, "Qualified physical Metal host", "Native x86_64/KVM and existing systemd")
    System_Ext(guests, "Existing fresh isolation-group guests", "Actual kernel subjects for selected bodies")
    Rel(engineer, tooling, "Invokes existing commands or proposed explicit exclusive mode")
    Rel(tooling, worktrees, "Reads identity and transfers selected source")
    Rel(tooling, physical, "Qualifies and supervises invocation-owned execution", "SSH / rsync")
    Rel(physical, guests, "Launches and ends existing groups", "Production CloudHypervisorVmm")
    Rel(tooling, engineer, "Returns source-matched logs and actual results")
```

### Container view

```mermaid
C4Container
    title Metal run isolation — proposed containers
    Person(engineer, "Marcus / coding agent")
    System_Boundary(tooling, "Metal verification tooling") {
        Container(local, "Existing local xtask / bootstrap", "Rust / Bash", "Resolves identity, admits structured commands and transfers source")
        Container(service, "Existing durable run service and finalizer", "Bash / systemd", "Owns admission, checkout exclusion and completion")
        Container(command, "Selected verification coordinator", "Existing nextest or explicit suite", "Owns selection, retries, reports and command result")
        Boundary(context, "Invocation-owned native launcher context") {
            Container(adapter, "Existing group / native launcher", "Rust / thin exec adapter", "Reads declared placement; holds anonymous local-mode vsock resources")
        }
        Container(guest, "Existing disposable isolation-group guest", "Linux / existing test program", "Executes the exact selected kernel body; named nested cells retain their claims")
        ContainerDb(checkout, "Bound remote checkout and target", "Filesystem", "Source and artifacts for one Git-worktree identity")
        ContainerDb(records, "Existing invocation records", "Filesystem", "Source binding, log, actual terminal and proposed completion receipt")
    }
    Rel(engineer, local, "Invokes developer commands")
    Rel(local, service, "Registers and sends one START", "SSH")
    Rel(local, checkout, "Syncs or pulls under checkout ownership", "rsync")
    Rel(service, checkout, "Holds source and build exclusion")
    Rel(service, command, "Executes the admitted command")
    Rel(command, adapter, "Invokes the exact selected attempt")
    Rel(adapter, guest, "Stages the actual binary and executes it", "Existing GuestPeer protocol")
    Rel(guest, adapter, "Returns actual status and serial evidence")
    Rel(adapter, command, "Returns the attempt result")
    Rel(service, records, "Publishes actual command result and owned cleanup outcome")
    Rel(local, records, "Collects repeatedly without mutation", "Existing read-only SSH helper")
```

Host pure/Sim bodies execute directly without the guest branch. Native-launcher
bodies remain direct on the physical KVM host; namespace confinement adds no
hypervisor. Existing nested correctness cells remain explicitly nested, and
never substitute for direct-native driver boot evidence. Physical maintenance
is exclusive and is recorded distinctly from ordinary verification.
