# Feature-Delta — operator-tcp-tunnel (DISCUSS)

> Status: DISCUSS authored 2026-11-29 by Luna (nw-product-owner). Lean density, Tier-1 `[REF]` sections. Slice briefs under `slices/`. DISCUSS owns WHAT; the five DESIGN questions in the source issue stay open (see `[REF] Open DESIGN questions`). The research's recommendations are recorded as inputs, not locked. Verb name `overdrive tunnel` is a working name only.

## Reading checklist

- ✓ `docs/product/jobs.yaml` (lines 1-895 of 1247 read: every active job through J-OPS-005 and the changelog head; J-OPS-003/004/005 and J-MESH-001 are the neighbours)
- ✓ `docs/product/vision.md` (principle 3 "security is structural", principle 4 "all workload types first class")
- ✓ `docs/product/personas/` listed (6); read `ana-platform-engineer`, `devon-platform-engineer`, `maya-agent-developer`. Ana fits (VM Service operator).
- ✓ `docs/product/journeys/run-a-vm-workload.yaml` (steps 1-1 read), `submit-a-service.yaml` (header/step 1 via grep; partial)
- ✓ `CLAUDE.md` § vertical slices, § deferrals, § implement-to-design; `.claude/rules/design.md` § surface decisions; `testing.md`, `verification.md`, `reconcilers.md` as loaded context
- ✓ `.context/operator-tunnel-issue.json` (title, acceptance, 5 DESIGN questions, scope boundaries)
- ✓ `docs/research/networking/operator-tcp-tunnel-comprehensive-research.md` (exec summary, Q-synthesis, validation items V1-V5)
- ✓ `docs/research/platform/herdr-dev-environment-in-microvm-research.md` (gaps 3-5, image/sshd prerequisite; grep-level read)
- ✓ `docs/feature/operator-tcp-tunnel/README.md` (user rulings)
- ✓ `docs/feature/backend-instance-replacement/feature-delta.md` (format reference)
- ⊘ `docs/research/networking/ssh-and-raw-tcp-access-to-workloads-comprehensive-research.md` — does not exist in this checkout (research Gap 1); issue text summarises it.
- ⊘ Live `gh issue view` for #81 / #269 / #317 / #259: no shell tool in this DISCUSS run. #81 is user-ruled open. Others are cited as named in the issue and repo docs and flagged for `gh issue view <N> --comments` verification at DESIGN (see `[REF] Scope limitations`).

## `[REF]` Persona

**Ana Moreno** (`docs/product/personas/ana-platform-engineer.yaml`), Overdrive platform engineer, now through a third lens: **operator who needs a shell inside a VM she deployed**. She runs a VM dev box (`herdr-box`, sshd + herdr + toolchain) as a Service. Today there is no `exec`/`attach`/`console` verb, the guest has no NIC, and public ingress is HTTPS-only. She will not open a public sshd port. She uses OpenSSH daily and edits `~/.ssh/config` once, then wants to forget the platform is between her and the box. Persona file extended with this entry point, trigger and related job (J-OPS-006).

## `[REF]` JTBD one-liner

New job **J-OPS-006** (minted; added to `docs/product/jobs.yaml`): *When I need to get into a VM Service I deployed (a shell, a file copy, a remote dev tool) and nothing is bound publicly and the guest has no NIC, I want a private, authenticated byte stream from my machine to a TCP listener the Service declares, carried over my existing operator connection and usable as an OpenSSH `ProxyCommand`, so I can work in the box with the tools I already use, without exposing a public port and without leaving state behind when it ends.*

Why minted, not elevated: the progress (a human reaches inside a running guest) and failure mode (no path in, or a public port as the only path) differ from J-OPS-003 (lifecycle honesty), J-OPS-004 (probe honesty), J-OPS-005 (guest reaches out by name) and J-MESH-001 (workload-to-workload by name). It `relates_to` J-OPS-003 and J-OPS-005 (the same dev-box arc: herdr research gaps 3-5 and 7).

Forces: **Push** no way into a guest; the only alternative today is a public raw-TCP port (#338, not built). **Pull** `ssh herdr-box` just works, nothing public. **Anxiety** "will this expose my sshd to anyone who can reach the node?"; "will a dropped tunnel leave something running?"; "will scp corrupt my file?" **Habit** `ProxyCommand` in ssh config, `fly proxy` / `northflank ssh --proxyOnly` mental model.

## `[REF]` Locked decisions

| ID | Decision | Source |
|---|---|---|
| D1 | Persona is Ana Moreno (extended), job is J-OPS-006 (minted). | Config + this wave |
| D2 | **Stdio mode is required**: one process invocation carries one connection on stdin/stdout, so it works as an OpenSSH `ProxyCommand`. stdout carries only tunnel bytes; diagnostics go to stderr; failure exits non-zero. A local-listener mode is not required by the job and is not locked either way. | Job (ProxyCommand) |
| D3 | The stream is **byte-exact in both directions, concurrently**, and preserves half-close (stdin EOF reaches the guest as a half-close, the guest's close reaches stdout EOF). `scp` of a file is byte-exact. | Issue acceptance |
| D4 | **No public listener** and no new listening socket on the node is created by the tunnel. The tunnel rides the existing operator connection to `overdrive serve`. | Issue acceptance |
| D5 | **Auth posture is today's.** The operator server does not verify client certificates (`tls_bootstrap.rs:538`, `with_no_client_auth()`); the tunnel ships with that posture. The issue line "Without a valid operator mTLS identity, the tunnel is refused" is **not delivered by this feature**; tracked limitation on #81. | User ruling |
| D6 | The target is a **declared TCP listener of a Running VM Service**. A tunnel to a port the Service does not declare, to a non-VM workload, or to a Service with no Running instance is refused with a clear error. (Whether *every* declared listener is tunnelable or only an opted-in one is open: DESIGN Q4.) | Issue |
| D7 | **Teardown is clean.** Service stop, a `serve` restart/shutdown, or the VM exiting ends the tunnel with a one-line classified error on stderr and non-zero exit. Nothing is persisted; there is nothing to clean up afterwards. | Issue acceptance |
| D8 | **Never the wrong guest.** A tunnel opened after an instance replacement (`overdrive workload restart`) lands on a current Running instance of the named Service, never on a stale address or another workload's VM. | Research Q5 hazard, requirement-level |
| D9 | **Driven only through production entry points**: real `overdrive serve`, real `overdrive deploy`, the new CLI verb. No test-installed rule, route, map entry or listener; a `Sim*` adapter at a port boundary is fine. | CLAUDE.md vertical-slice rule; issue |
| D10 | No mutation gate (project-wide disabled). The ProxyCommand-with-real-`ssh`/`scp`/`herdr` evidence is an EDD expectation capture (tests never spawn the `overdrive` binary); in-process conformance drives the CLI entry with injected stdio. | testing.md, verification.md |

## `[REF]` Scope limitations (each needs an issue number before DESIGN accepts)

| Limitation | Where pinned | Issue |
|---|---|---|
| Client-certificate verification absent; "refused without valid operator identity" not delivered | D5 | **#81** (open; user ruled; cite only) |
| Any operator who can reach the endpoint can tunnel into any Service (no per-service authorization) | issue scope boundary | **#269** (named by the source issue; verify with `gh issue view 269 --comments` at DESIGN) |
| Tunnel to a VM on a node other than the one the operator reaches | single-node Phase 1 | **#317** named by `brief.md` and herdr research as cross-node VM addressing; **unverified, see proposed issues in return** |
| Public exposure / private network access | out of scope | #338; #296, #77 (named by source issue) |

Not limitations (properties of the mechanism): one connection per CLI process; `Running` is not "sshd listening" (the signal is a refused connect); interactive exec without sshd is excluded by the issue.

## `[REF]` Premise grounding

The state under defence is real in production: `overdrive deploy` of a VM Service with a `[[listener]]` reaches `Running`; the default startup probe is a TCP connect to the listener from the host through the ADR-0173 guest stream dial (research Q3), so a Service with sshd declared on 22 reaches `Stable` only when sshd accepts connections. The missing production piece is the operator-facing consumer of that dial; adding it is this feature's job, not a test seam.

## `[REF]` Dependencies and pre-requisites

- **#348 node-local persistent volume**: **NOT landed.** `docs/feature/node-local-persistent-volume/deliver/.develop-progress.json` shows 23 of 28 steps complete (pending 07-01, 07-02, 08-01..08-03); no evolution record exists; recent commits are step 06-02. **Scope impact:** the tunnel works without it. Only the herdr acceptance "box disk survives restarts" depends on it; that part is verified when #348 lands, and is not a DoR blocker for any story here.
- **Guest image with sshd**: a BYO kernel/rootfs the operator builds (#259 image factory is open; research says manual build is possible). Pre-requisite of the operator, not delivered here. The `herdr --remote` check runs on such an image.
- **#382 guest public DNS** (J-OPS-005): landed per recent commits; not needed for the tunnel.
- **Existing**: operator HTTPS server, CLI client, ADR-0173 guest stream dial, `overdrive workload restart` (ADR-0073).

## `[REF]` Walking-skeleton strategy

Brownfield evaluation: `serve`, `deploy`, the operator HTTPS surface, the CLI HTTP client and the guest stream dial all exist and are driven in production today. Missing: the verb, the operator route and the server-side relay. **The walking skeleton is slice 01**, thin and live: `ssh` over the new verb as `ProxyCommand` to a deployed VM Service's sshd, through real `serve` + `deploy`. No horizontal prerequisite slice. Slices 02-04 each thicken one outcome on the same path.

## `[REF]` Driving ports

1. `overdrive serve` (composition root, `run_server`): hosts the operator surface the tunnel rides. 2. `overdrive deploy <SPEC>`: produces the Running VM Service. 3. The new CLI verb (working name `overdrive tunnel <service> <port>`) in stdio mode. 4. Existing `overdrive job stop <service>` / `overdrive workload restart <service>` as the causes of teardown and replacement. 5. The OS `ssh`/`scp` clients (EDD capture only). The exact operator API route, wire shape and ports are DESIGN's.

## `[REF]` Scope assessment: PASS

4 stories, 3 bounded contexts (operator CLI, operator HTTPS API, guest stream dial), 3-4 days of slices; no walking-skeleton need beyond slice 01. Cross-cutting but right-sized: no oversized signal (<10 stories, ≤3 contexts, 1 independent outcome).

## `[REF]` Slice map (outcome-ordered)

| # | Slice | Outcome | Story |
|---|---|---|---|
| 01 | `slices/slice-01-ssh-shell-over-stdio-tunnel.md` (walking skeleton) | Operator gets an interactive `ssh` shell, nothing public | US-OTT-1 |
| 02 | `slices/slice-02-byte-exact-bulk-and-concurrent.md` | `scp`/rsync byte-exact, concurrent sessions, herdr attach | US-OTT-2 |
| 03 | `slices/slice-03-clean-teardown.md` | Stop/restart/VM-exit ends the tunnel cleanly | US-OTT-3 |
| 04 | `slices/slice-04-right-instance-and-port.md` | Always the live instance, only declared ports | US-OTT-4 |

Priority: 01 first (walking skeleton, validates the riskiest assumption: operator HTTPS can carry a raw stream into the guest). 02 second (riskiest remaining assumption: duplex relay stalls on bulk transfer, research V1). 03 third (issue acceptance; trust). 04 last (hardening; independent of 02/03, may swap with 03).

## `[REF]` User stories

All trace to **J-OPS-006**. Persona Ana Moreno. Provisional verb `overdrive tunnel <service> <port>`; `ssh herdr-box` uses `ProxyCommand overdrive tunnel herdr-box 22`.

### US-OTT-1: Get an interactive shell in a VM Service without exposing a port

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** Ana has deployed `herdr-box` (sshd on 22) and has no way in: no exec/attach/console, no guest NIC, and the only path would be a public SSH port.
- **After:** Ana adds `ProxyCommand overdrive tunnel herdr-box 22` to `~/.ssh/config` and runs `ssh herdr-box`; she sees the sshd banner and a shell prompt `marcus@herdr-box:~$`, and `ss -ltn` on the node shows no new listener.
- **Decision enabled:** Ana decides the dev box is reachable and safe to work in, and proceeds to use it daily instead of building a public SSH ingress.

**Problem:** Ana Moreno deployed a VM dev box with `overdrive deploy herdr-box.toml`. Describe says `Running`/`Stable`, but she cannot log in. Opening a public port is something she refuses to do, and there is no operator verb into a guest.

**Who:** Platform operator, single-node dev host, OpenSSH user, edits ssh config once.

**Solution (behavior):** A CLI invocation that turns the operator's existing connection to `serve` into a private byte stream to the Service's declared listener, usable as `ProxyCommand` (D2).

**Domain examples:**
1. Happy: Ana runs `ssh herdr-box` (ProxyCommand to port 22), types `uname -r`, gets the guest kernel string, types `exit`; the session ends with exit code 0.
2. Unknown service: Ana typos `herdr-bxo`; `ssh` prints `overdrive tunnel: no service named "herdr-bxo" (declared services: herdr-box)` and fails with non-zero status; nothing is dialed.
3. Not accepting yet: Ana ran `ssh` while the VM still boots; she gets `overdrive tunnel: herdr-box is Running but nothing accepted a connection on port 22 (sshd not listening yet); retry in a few seconds` and ssh fails.

**UAT scenarios:**
```gherkin
Scenario: Ana gets a shell through ProxyCommand
  Given Ana deployed "herdr-box" with a declared TCP listener on 22 and it is Stable
  And her ssh config has ProxyCommand "overdrive tunnel herdr-box 22"
  When Ana runs "ssh herdr-box"
  Then she sees the sshd banner and a shell prompt
  And "uname -r" prints the guest kernel version

Scenario: Nothing public is created
  Given Ana has an open ssh session to "herdr-box"
  When she lists listening TCP sockets on the node
  Then the list equals the list before the session started

Scenario: Unknown service name is refused clearly
  Given no service named "herdr-bxo" is declared
  When Ana runs "overdrive tunnel herdr-bxo 22"
  Then stderr names the unknown service and lists declared services
  And the exit status is non-zero and stdout is empty

Scenario: Service not Running is refused clearly
  Given "herdr-box" is declared and stopped
  When Ana runs "overdrive tunnel herdr-box 22"
  Then stderr says the service has no running instance and names "overdrive workload restart herdr-box"
  And the exit status is non-zero

Scenario: Guest listener not accepting is reported as such
  Given "herdr-box" is Running and nothing accepts on port 22
  When Ana runs "overdrive tunnel herdr-box 22"
  Then stderr says the guest refused the connection, distinct from the unknown-service and not-running messages
  And the exit status is non-zero

Scenario: Session ends when ssh ends
  Given Ana has an open ssh session
  When she types "exit"
  Then the tunnel process exits with status 0 and no tunnel process remains
```

**Acceptance criteria:**
- [ ] With only the ProxyCommand line, `ssh` reaches an interactive shell on a VM Service deployed via `overdrive deploy` on a node started with `overdrive serve`.
- [ ] stdout carries only tunnel bytes; every diagnostic is on stderr; every failure exits non-zero (D2).
- [ ] The node's set of listening sockets is unchanged by a tunnel session (D4).
- [ ] Three refusal causes (unknown service, no running instance, guest refused) produce three distinguishable messages, each naming cause and next step.
- [ ] No test-installed rule/route/map/listener (D9).

**Technical notes:** Rides the operator endpoint; transport (HTTP/1.1 upgrade vs h2 connect), the dial purpose/quota and the verb shape are DESIGN. Research input: the CLI client must be HTTP/1.1-capable for an upgrade (V2).
**Dependencies:** none unmet. **KPIs:** K1, K4, K5.

### US-OTT-2: Copy files and attach remote tools byte-exactly, several at once

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** Even with a shell, Ana distrusts an unproven relay for real work: a corrupted `scp` or a stalled transfer would cost her the box's state.
- **After:** Ana runs `scp repo-snapshot.tar herdr-box:/work/` and `scp herdr-box:/work/out.tar .` through the same ssh config, then `herdr --remote herdr-box`; she sees matching `sha256sum` on both ends and herdr attached.
- **Decision enabled:** Ana decides the tunnel is trustworthy for bulk data and her real dev tooling, and moves her working repos into the box.

**Problem:** Ana Moreno moves a 512 MiB repo snapshot and runs herdr over ssh. A relay that stalls one direction while the other blocks, or drops the last bytes at EOF, would silently corrupt or hang.

**Domain examples:**
1. Upload+download simultaneously: `repo-snapshot.tar` (512 MiB) up while `out.tar` (512 MiB) down; both `sha256sum` match.
2. Two sessions: Ana keeps one `ssh herdr-box` shell open and starts a second `ssh herdr-box` for `rsync`; both work independently.
3. Half-close: `ssh herdr-box 'cat > /work/notes.txt' < notes.txt`; stdin EOF reaches the guest, the file is complete (size equals the source).

**UAT scenarios:**
```gherkin
Scenario: Bulk transfers in both directions are byte-exact
  Given an open path to "herdr-box"
  When Ana uploads a 512 MiB file and downloads a different 512 MiB file at the same time
  Then each file's sha256 on the receiving side equals the source's

Scenario: Half-close is preserved
  When Ana pipes "notes.txt" into "ssh herdr-box 'cat > /work/notes.txt'"
  Then the guest file is byte-identical and the command returns

Scenario: Concurrent sessions do not interfere
  Given Ana has one interactive session open
  When she starts a second session and runs a transfer in it
  Then the first session stays responsive and both complete

Scenario: Remote dev tool attaches
  Given the guest image contains herdr and sshd
  When Ana runs "herdr --remote herdr-box"
  Then herdr attaches and shows the remote server's pane list
```

**Acceptance criteria:**
- [ ] A ≥512 MiB file moves each way through `scp` byte-exact, with both directions active at once (D3).
- [ ] stdin EOF is a half-close that completes the guest-side command (D3).
- [ ] Two simultaneous sessions to one Service both work (each its own tunnel process/stream).
- [ ] `herdr --remote` attach is captured as an EDD expectation on a real image (D10); not a CI test.

**Technical notes:** research V1 (duplex stall of leg-S-style relay on real metal) is a contract-shaping DESIGN spike; a `GuestStream` split is a DESIGN decision. **Dependencies:** US-OTT-1. **KPIs:** K2, K6.

### US-OTT-3: See a clear end when the Service or the node goes away

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** If the box stops or `serve` restarts under an open ssh session, Ana fears a hung session, a stuck local process, or a half-open tunnel on the node.
- **After:** With `ssh herdr-box` open, Ana runs `overdrive job stop herdr-box` (or restarts `overdrive serve`); ssh exits with a one-line cause printed by the tunnel on stderr and a non-zero status, and `ps` shows no tunnel process.
- **Decision enabled:** Ana decides whether to restart the box or the node, based on the cause the tunnel names, and trusts that nothing needs cleaning up.

**Problem:** Ana Moreno stops and restarts things all day. A tunnel that hangs forever or leaves state would make her kill processes by hand.

**Domain examples:**
1. Service stop: session open, `overdrive job stop herdr-box`; ssh ends within seconds with `overdrive tunnel: herdr-box was stopped; connection closed`.
2. Serve restart: `overdrive serve` is restarted; ssh ends with `overdrive tunnel: lost the connection to overdrive serve`.
3. VM exit: the guest powers off (`sudo poweroff`) inside the session; ssh ends normally from sshd's side, tunnel exits 0 with no error (the guest closed, not a platform fault).

**UAT scenarios:**
```gherkin
Scenario: Stopping the Service ends the tunnel with a named cause
  Given Ana has an open ssh session to "herdr-box"
  When she runs "overdrive job stop herdr-box"
  Then the tunnel process exits non-zero within the bound
  And stderr states the service was stopped

Scenario: Restarting serve ends the tunnel with a named cause
  Given Ana has an open ssh session
  When "overdrive serve" on the node is shut down
  Then the tunnel process exits non-zero within the bound
  And stderr states the connection to serve was lost

Scenario: Guest-initiated close is not reported as a platform fault
  Given Ana has an open ssh session
  When she runs "sudo poweroff" in the guest
  Then the tunnel exits without a platform-fault message

Scenario: Nothing is left behind
  Given any of the three endings above
  Then no tunnel process, listener or retained tunnel record remains on the node or on Ana's machine
```

**Acceptance criteria:**
- [ ] Service stop and `serve` shutdown each end an open tunnel within a stated bound (proposed ≤10 s after the stop reaches Terminated / after shutdown begins; DESIGN confirms or justifies another value) with a classified stderr line and non-zero exit (D7).
- [ ] A guest-initiated close is not presented as a platform error.
- [ ] After teardown no state remains (D7); a new tunnel works after `workload restart` + `Stable`.
- [ ] Causes are distinguishable from the US-OTT-1 refusal messages.

**Technical notes:** research Q6 (cooperative cancellation; error reporting after the stream is established is a DESIGN choice, V2/V3). **Dependencies:** US-OTT-1. **KPIs:** K3, K5.

### US-OTT-4: Always land on the live instance, and only on a declared port

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** After rolling the box, Ana fears `ssh` lands on a dead address or someone else's VM, and that the tunnel could be pointed at any guest port.
- **After:** Ana runs `overdrive workload restart herdr-box`, waits for `Stable`, runs `ssh herdr-box` and sees the new instance (`cat /proc/sys/kernel/random/boot_id` differs from before); `overdrive tunnel herdr-box 5900` prints a refusal because 5900 is not declared.
- **Decision enabled:** Ana decides rolling the box is routine and the tunnel cannot be misused to reach undeclared guest ports.

**Problem:** Ana Moreno rolls instances (ADR-0073). Guest addresses are re-leased; a tunnel resolving by address alone could reach a stale or reassigned guest. Raw ports not declared by the Service must stay unreachable.

**Domain examples:**
1. Replaced instance: before `boot_id` 7f3a..., after restart 91c2...; `ssh` reaches the new one.
2. Undeclared port: `overdrive tunnel herdr-box 5900` with listeners {22} refused naming the declared ports.
3. Non-VM workload: `overdrive tunnel payments 8080` where `payments` is a process Service refused with "tunnel supports VM Services only".

**UAT scenarios:**
```gherkin
Scenario: A tunnel after replacement reaches the new instance
  Given Ana's "herdr-box" was replaced by "overdrive workload restart herdr-box" and is Stable
  When she opens a new ssh session
  Then the session is on the new instance and the old instance's boot_id is gone

Scenario: A port the Service does not declare is refused
  Given "herdr-box" declares only port 22
  When Ana runs "overdrive tunnel herdr-box 5900"
  Then stderr names the declared ports and the exit status is non-zero

Scenario: A non-VM workload is refused
  Given "payments" is a process Service
  When Ana runs "overdrive tunnel payments 8080"
  Then stderr says tunnels need a VM Service and the exit status is non-zero

Scenario: A Service with several Running instances lands on one of them deterministically
  Given "herdr-box" has two Running instances
  When Ana opens two sessions in a row
  Then each lands on a Running instance and the selection rule is stated in the verb's help
```

**Acceptance criteria:**
- [ ] A tunnel never reaches an instance that is not a current Running instance of the named Service (D8).
- [ ] Undeclared ports and non-VM workloads are refused with distinct messages (D6).
- [ ] With several Running instances the choice is deterministic and documented; the way an operator pins one is DESIGN Q5.

**Technical notes:** research V4 (address re-lease timing) is contract-shaping for DESIGN. Per-service authorization is #269. **Dependencies:** US-OTT-1; `workload restart` exists (ADR-0073). **KPIs:** K5, K7.

## `[REF]` Outcome KPIs

| ID | Who | Does what | By how much | Measured by | Baseline |
|---|---|---|---|---|---|
| K1 | Ana | Reaches an interactive shell in a deployed VM Service | With exactly one `ProxyCommand` line and 0 other setup commands | EDD capture of `ssh herdr-box` on `serve`+`deploy` on Linux 7.0 metal | No path exists |
| K2 | Ana | Moves a bulk file each way, concurrently | sha256 equal on both ends for 2 files of ≥512 MiB; 0 stalls | EDD capture + in-process conformance with injected duplex stdio | n/a |
| K3 | Ana | Sees a tunnel end after Service stop / `serve` shutdown | Within the proposed 10 s bound, 3 of 3 endings classified, 0 leftovers | In-process conformance on seeded sim + EDD capture | n/a |
| K4 | Security reviewer | Verifies no public exposure | 0 listening-socket delta on the node during a session | `ss -ltn` before/after in EDD capture | Raw-TCP ingress #338 would add 1 |
| K5 | Ana | Diagnoses a refusal from stderr alone | 6 failure classes (unknown service, not running, guest refused, undeclared port, non-VM, lost serve/stop) each with a distinct message naming cause and next step | Conformance assertions on stderr + exit status | n/a |
| K6 | Ana | Runs herdr remote against the box | `herdr --remote herdr-box` attaches | EDD capture on an image with herdr (#259/BYO) | n/a |
| K7 | Ana | Rolls the box and reconnects | 100% of post-restart tunnels land on the new instance | Conformance: instance identity differs across `workload restart` | n/a |

KPIs are point-in-time feature verification and conformance outcomes, not benchmarks (no latency percentile claimed).

## `[REF]` Open DESIGN questions (inputs recorded, nothing locked)

1. **Verb name/shape and stdio vs listener mode.** Input: `overdrive tunnel <workload> <port> [--alloc] [--listen]`, stdio default (research Q1). DISCUSS locks only stdio-capable (D2).
2. **Transport on the operator API.** Input: HTTP/1.1 Upgrade works on today's stack (axum-server 0.7.3), CLI needs `http1_only()`; server dials first so failures are real statuses; h2 extended CONNECT needs server opt-in (Q2, V2, V3).
3. **Dial purpose and quota.** Input: reuse `DialPurpose::Relay`, no new variant, shares the 4,096 relay quota with mesh (Q3). Whether sharing is acceptable is a DESIGN decision.
4. **Any declared listener vs opted-in.** Input: any declared TCP listener of a Running VM Service, no new spec field (Q4). Consequence to weigh: declaring port 22 for the tunnel also makes it a Service listener (frontend, probes).
5. **Allocation choice** with several replicas / during replacement. Input: deterministic Running pick, `--alloc` to pin, close the stale-address hazard first (Q5, V4).
6. (Surfaced, not asked by the issue) Error reporting after the stream is established: raw bytes vs framed (research open risk 4); `GuestStream` duplex split (V1).

Contract-shaping spikes V1-V5 from the research must run in DESIGN before the user is asked to accept the design (`design.md`).

## `[REF]` Definition of Done

All four stories' ACs pass in the right lane; slices 01-04 each drivable through real `serve` + `deploy` + the CLI verb; EDD expectations captured and reviewed by a different reviewer (K1, K4, K6, plus K2/K3 receipts); Service-listener and operator docs updated and a blog post written before FINALIZE (`.claude/rules/finalize.md`); limitations in this file cite issue numbers; no mutation gate.

## `[REF]` Out of scope

Public exposure (#338); private network access (#296, #77); per-project authorization (#269); client-certificate verification (#81); interactive exec without sshd; cross-node tunnels; image building (#259); disk persistence (#348 delivers it).

## `[REF]` DoR validation (9 items)

| Item | US-OTT-1 | US-OTT-2 | US-OTT-3 | US-OTT-4 |
|---|---|---|---|---|
| 1 Problem clear, domain language | PASS | PASS | PASS | PASS |
| 2 Persona specific (Ana Moreno) | PASS | PASS | PASS | PASS |
| 3 ≥3 domain examples, real data | PASS (3) | PASS (3) | PASS (3) | PASS (3) |
| 4 UAT 3-7 Given/When/Then | PASS (6) | PASS (4) | PASS (4) | PASS (4) |
| 5 AC derived from UAT | PASS | PASS | PASS | PASS |
| 6 Right-sized (1-3 days) | PASS | PASS | PASS | PASS |
| 7 Technical notes/constraints | PASS | PASS | PASS | PASS |
| 8 Dependencies resolved/tracked | PASS (none) | PASS (US-1) | PASS (US-1) | PASS (US-1; ADR-0073 live) |
| 9 Outcome KPIs measurable | PASS | PASS | PASS | PASS |
| JTBD `job_id` = J-OPS-006 in jobs.yaml | PASS | PASS | PASS | PASS |
| Elevator Pitch names real CLI | PASS | PASS | PASS | PASS |

**DoR: PASSED.** Caveats for DESIGN, not DoR failures: the 10 s teardown bound is a proposed number; #269 and #317 need `gh` verification; peer-review dispatch was not run in this DISCUSS invocation (orchestrator to dispatch `nw-product-owner-reviewer` if wanted).

## `[REF]` Wave-decisions summary

Minted J-OPS-006 (not elevated); persona Ana extended; walking skeleton = slice 01; auth limitation recorded on #81 per user ruling; #348 not landed and not blocking; stdio mode, byte-exactness, no public listener, clean teardown and right-instance locked as requirements (D2-D8); all five DESIGN questions left open with research recommendations recorded as inputs; no code touched, no issue created.
