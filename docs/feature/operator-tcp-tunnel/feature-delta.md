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

**Ana Moreno** (`docs/product/personas/ana-platform-engineer.yaml`), Overdrive platform engineer, now through a third lens: **operator who needs a shell inside a VM she deployed**. She runs a VM dev box (`herdr-box`, sshd + herdr + toolchain) as a Service. Today there is no `exec`/`attach`/`console` verb, the guest has no NIC, and public ingress is HTTPS-only. She will not open a public sshd port. She uses OpenSSH daily and edits `~/.ssh/config` once, then wants to forget the platform is between her and the box. Persona file extended with this entry point, trigger and related job (J-OPS-007).

## `[REF]` JTBD one-liner

New job **J-OPS-007** (minted; added to `docs/product/jobs.yaml`): *When I need to get into a VM Service I deployed (a shell, a file copy, a remote dev tool) and nothing is bound publicly and the guest has no NIC, I want a private byte stream (no public listener; not authenticated beyond today's posture, #81) from my machine to a TCP listener the Service declares, carried over my existing operator connection and usable as an OpenSSH `ProxyCommand`, so I can work in the box with the tools I already use, without exposing a public port and without leaving state behind when it ends.*

Why minted, not elevated: the progress (a human reaches inside a running guest) and failure mode (no path in, or a public port as the only path) differ from J-OPS-003 (lifecycle honesty), J-OPS-004 (probe honesty), J-OPS-005 (guest reaches out by name) and J-MESH-001 (workload-to-workload by name). It `relates_to` J-OPS-003 and J-OPS-005 (the same dev-box arc: herdr research gaps 3-5 and 7).

Forces: **Push** no way into a guest; the only alternative today is a public raw-TCP port (#338, not built). **Pull** `ssh herdr-box` just works, nothing public. **Anxiety** "will this expose my sshd to anyone who can reach the node?"; "will a dropped tunnel leave something running?"; "will scp corrupt my file?" **Habit** `ProxyCommand` in ssh config, `fly proxy` / `northflank ssh --proxyOnly` mental model.

## `[REF]` Locked decisions

| ID | Decision | Source |
|---|---|---|
| D1 | Persona is Ana Moreno (extended), job is J-OPS-007 (minted). | Config + this wave |
| D2 | **Stdio mode is required**: one process invocation carries one connection on stdin/stdout, so it works as an OpenSSH `ProxyCommand`. stdout carries only tunnel bytes; diagnostics go to stderr; failure exits non-zero. A local-listener mode is not required by the job; it is tracked as #391 (DESIGN DD-1 chose stdio only). | Job (ProxyCommand) |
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
| Any operator who can reach the endpoint can tunnel into any Service (no per-service authorization) | issue scope boundary | **#269** "Multi-tenancy primitives: project / environment / workspace hierarchy + dial-by-name scoping" (open) |
| Tunnel to a VM on a node other than the one the operator reaches | single-node Phase 1 | **#317** "Guest prefix is identical on every node — pin cross-node VM addressing before multi-node" (open) |
| Public exposure / private network access | out of scope | #338; #296, #77 (named by source issue) |
| Stdio only; no local-listener mode (`--listen`) for non-ssh clients (D2) | D2 | #391 |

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

Priority: 01 first (walking skeleton, validates the riskiest assumption: operator HTTPS can carry a stream into the guest; includes the DD-3 framing and DD-4 duplex split, since building the skeleton on a serial relay would be rework). 02 second (proof under load: byte-exact bulk both ways, half-close, concurrent sessions, herdr). 03 third (issue acceptance; trust). 04 last (hardening; independent of 02/03, may swap with 03).

## `[REF]` User stories

All trace to **J-OPS-007**. Persona Ana Moreno. Provisional verb `overdrive tunnel <service> <port>`; `ssh herdr-box` uses `ProxyCommand overdrive tunnel herdr-box 22`.

### US-OTT-1: Get an interactive shell in a VM Service without exposing a port

**Job:** J-OPS-007

**Elevator Pitch:**
- **Before:** Ana has deployed `herdr-box` (sshd on 22) and has no way in: no exec/attach/console, no guest NIC, and the only path would be a public SSH port.
- **After:** Ana adds `ProxyCommand overdrive tunnel herdr-box 22` to `~/.ssh/config` and runs `ssh herdr-box`; she sees the sshd banner and a shell prompt `marcus@herdr-box:~$`, and `ss -ltn` on the node shows no new listener.
- **Decision enabled:** Ana decides the dev box is reachable and safe to work in, and proceeds to use it daily instead of building a public SSH ingress.

**Problem:** Ana Moreno deployed a VM dev box with `overdrive deploy herdr-box.toml`. Describe says `Running`/`Stable`, but she cannot log in. Opening a public port is something she refuses to do, and there is no operator verb into a guest.

**Who:** Platform operator, single-node dev host, OpenSSH user, edits ssh config once.

**Solution (behavior):** A CLI invocation that turns the operator's existing connection to `serve` into a private byte stream to the Service's declared listener, usable as `ProxyCommand` (D2).

**Domain examples:**
1. Happy: Ana runs `ssh herdr-box` (ProxyCommand to port 22), types `uname -r`, gets the guest kernel string, types `exit`; the session ends with exit code 0.
2. Unknown service: Ana typos `herdr-bxo`; `ssh` prints `overdrive tunnel: no service named "herdr-bxo" (declared workloads: herdr-box)` and fails with non-zero status; nothing is dialed.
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
  Then stderr names the unknown service and lists declared workloads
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

**Job:** J-OPS-007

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

Scenario: Remote dev tool attaches (conditional, EDD E21)
  Given an operator-supplied guest image that contains herdr and sshd
  When Ana runs "herdr --remote herdr-box"
  Then herdr attaches and shows the remote server's pane list
```

**Acceptance criteria:**
- [ ] A ≥512 MiB file moves each way through `scp` byte-exact, with both directions active at once (D3).
- [ ] stdin EOF is a half-close that completes the guest-side command (D3).
- [ ] Two simultaneous sessions to one Service both work (each its own tunnel process/stream).
- [ ] Conditional on an operator-supplied guest image that contains sshd and herdr (not delivered by this feature; #259): `herdr --remote` attach is captured as EDD expectation E21 (D10); not a CI test and not a Definition-of-Done item the feature can satisfy by itself.

**Technical notes:** the duplex relay (DESIGN DD-4 `GuestStream` split, DD-3 framing) is built in slice 01; this story proves it under load (V1 is evidence, not coverage). **Dependencies:** US-OTT-1. **KPIs:** K2, K6 (K6 conditional on the operator-supplied image, E21).

### US-OTT-3: See a clear end when the Service or the node goes away

**Job:** J-OPS-007

**Elevator Pitch:**
- **Before:** If the box stops or `serve` restarts under an open ssh session, Ana fears a hung session, a stuck local process, or a half-open tunnel on the node.
- **After:** With `ssh herdr-box` open, Ana runs `overdrive job stop herdr-box` (or restarts `overdrive serve`); ssh exits with a one-line cause printed by the tunnel on stderr and a non-zero status, and `ps` shows no tunnel process.
- **Decision enabled:** Ana decides whether to restart the box or the node, based on the cause the tunnel names, and trusts that nothing needs cleaning up.

**Problem:** Ana Moreno stops and restarts things all day. A tunnel that hangs forever or leaves state would make her kill processes by hand.

**Domain examples:**
Stderr texts are the C1 texts of the approved DESIGN (each line prefixed `overdrive tunnel: `); exit 0 only when the session ended with `END(Completed)`, every other ending exits non-zero.

1. Service stop (or replacement): session open, `overdrive job stop herdr-box`; ssh ends with `overdrive tunnel: the instance was stopped, replaced, or its guest network was paused by the node; connection closed` (`END(AllocationEnded)`), non-zero exit.
2. Serve shutdown: `overdrive serve` is shut down cleanly; ssh ends with `overdrive tunnel: overdrive serve is shutting down; the connection to serve was lost` (`END(ServeShutdown)`), non-zero exit.
3. Abrupt loss: `overdrive serve` is killed or the network drops, so no `END` arrives (also the case when a stalled client misses the 1 s `END` deadline); ssh ends with `overdrive tunnel: lost the connection to overdrive serve`, non-zero exit.
4. Guest reset: the guest kernel crashes or the VMM resets the VM mid-session; ssh ends with `overdrive tunnel: the guest reset the connection` (`END(GuestReset)`), non-zero exit.
5. Guest power-off: Ana runs `sudo poweroff`; sshd closes the connection cleanly first, so the tunnel carries the guest's half-close, ssh closes its stdin, the session completes (`END(Completed)`) and the tunnel exits 0 with no fault message (the guest closed, not a platform fault). If instead the VM is torn down before sshd closes (a VM-level reset), case 4 applies.

**UAT scenarios:**
```gherkin
Scenario: Stopping the Service ends the tunnel with a named cause
  Given Ana has an open ssh session to "herdr-box"
  When she runs "overdrive job stop herdr-box"
  Then the tunnel process exits non-zero within 10 seconds of the stop reaching Terminated
  And stderr is "overdrive tunnel: the instance was stopped, replaced, or its guest network was paused by the node; connection closed"

Scenario: Shutting down serve ends the tunnel with a named cause
  Given Ana has an open ssh session
  When "overdrive serve" on the node is shut down
  Then the tunnel process exits non-zero within 1 second of the shutdown cancel reaching the session
  And stderr is "overdrive tunnel: overdrive serve is shutting down; the connection to serve was lost"

Scenario: Abrupt loss of serve is reported as a lost connection
  Given Ana has an open ssh session
  When "overdrive serve" is killed so no end marker is sent
  Then the tunnel process exits non-zero
  And stderr is "overdrive tunnel: lost the connection to overdrive serve"

Scenario: A guest reset is its own cause
  Given Ana has an open ssh session
  When the guest kernel crashes
  Then the tunnel process exits non-zero
  And stderr is "overdrive tunnel: the guest reset the connection"

Scenario: Guest-initiated clean close is not reported as a platform fault
  Given Ana has an open ssh session
  When she runs "sudo poweroff" and sshd closes the connection cleanly
  Then the tunnel exits 0 and stderr carries no platform-fault message

Scenario: Nothing is left behind
  Given any of the endings above
  Then no tunnel process, listener or retained tunnel record remains on the node or on Ana's machine
```

**Acceptance criteria:**
- [ ] A Service stop ends an open tunnel within 10 s of the stop reaching Terminated (C6); a `serve` shutdown ends each open session within the 1 s `END` deadline of the shutdown cancel (C3 rule 5, C6), after which the connection is dropped and reported as a lost connection. Each ending carries its C1 stderr line and a non-zero exit (D7).
- [ ] A guest-initiated clean close (sshd closing on poweroff) exits 0 with no platform-fault message; a VM-level reset is the distinct `GuestReset` message with non-zero exit.
- [ ] After teardown no state remains (D7); a new tunnel works after `workload restart` + `Stable`.
- [ ] Causes are distinguishable from the US-OTT-1 refusal messages.

**Technical notes:** DESIGN DD-3 (framed `END{cause}`), DD-8 (supervisor, cooperative cancel), C1, C3, C6. A stop, replacement, quiescence or session loss are one cause (`AllocationEnded`) by design. **Dependencies:** US-OTT-1. **KPIs:** K3, K5.

### US-OTT-4: Always land on the live instance, and only on a declared port

**Job:** J-OPS-007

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

Scenario: The selection rule and --alloc pinning are stated and honoured
  Given the verb's help states the rule "newest Running allocation of the workload on this node"
  When Ana opens a tunnel without "--alloc"
  Then it lands on the newest Running allocation of "herdr-box" on this node
  And with "--alloc <id>" naming a Running instance of "herdr-box" it lands on that instance
  And with "--alloc <id>" naming a replaced or unknown allocation it is refused without dialling anything
```

Note: a node never places two replicas of one Service, so two simultaneous Running instances is not a production-reachable state. The production-drivable case of the selection rule is the restart (first scenario): the new allocation is the newest Running one and the replaced one is gone. Multi-row selection is proven by pure-function tests, and `--alloc` pinning by acceptance.

**Acceptance criteria:**
- [ ] A tunnel never reaches an instance that is not a current Running instance of the named Service (D8).
- [ ] Undeclared ports and non-VM workloads are refused with distinct messages (D6).
- [ ] The selection rule (newest Running allocation of the workload on this node) is deterministic and stated in the verb's help; `--alloc <id>` pins a Running instance, and a pin that is replaced or unknown is refused (DESIGN DD-6).

**Technical notes:** DESIGN DD-6 (dial by allocation, selection in the handler, stale-address hazard closed in the owner); research V4 measured the re-lease timing. Per-service authorization is #269. **Dependencies:** US-OTT-1; `workload restart` exists (ADR-0073). **KPIs:** K5, K7.

## `[REF]` Outcome KPIs

| ID | Who | Does what | By how much | Measured by | Baseline |
|---|---|---|---|---|---|
| K1 | Ana | Reaches an interactive shell in a deployed VM Service | With exactly one `ProxyCommand` line and 0 other setup commands | EDD capture of `ssh herdr-box` on `serve`+`deploy` on Linux 7.0 metal | No path exists |
| K2 | Ana | Moves a bulk file each way, concurrently | sha256 equal on both ends for 2 files of ≥512 MiB; 0 stalls | EDD capture + in-process conformance with injected duplex stdio | n/a |
| K3 | Ana | Sees a tunnel end after Service stop / `serve` shutdown | Stop within 10 s, serve shutdown within the 1 s `END` deadline; every ending carries its C1 line, 0 leftovers | In-process conformance on seeded sim + EDD capture | n/a |
| K4 | Security reviewer | Verifies no public exposure | 0 listening-socket delta on the node during a session | `ss -ltn` before/after in EDD capture | Raw-TCP ingress #338 would add 1 |
| K5 | Ana | Diagnoses a refusal from stderr alone | 6 failure classes (unknown service, not running, guest refused, undeclared port, non-VM, lost serve/stop) each with a distinct message naming cause and next step | Conformance assertions on stderr + exit status | n/a |
| K6 | Ana | Runs herdr remote against the box | `herdr --remote herdr-box` attaches; **conditional** on an operator-supplied image with sshd and herdr, not a DoD item the feature satisfies alone | EDD expectation E21 on such an image (#259/BYO) | n/a |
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

All four stories' ACs pass in the right lane; slices 01-04 each drivable through real `serve` + `deploy` + the CLI verb; EDD expectations captured and reviewed by a different reviewer (K1, K4, plus K2/K3 receipts; K6/E21 only when an operator-supplied image with sshd and herdr is available); Service-listener and operator docs updated and a blog post written before FINALIZE (`.claude/rules/finalize.md`); limitations in this file cite issue numbers; no mutation gate.

## `[REF]` Out of scope

Public exposure (#338); private network access (#296, #77); per-project authorization (#269); client-certificate verification (#81); interactive exec without sshd; cross-node tunnels; image building (#259); disk persistence (#348 delivers it).

## `[REF]` DoR validation (9 items)

| Item | US-OTT-1 | US-OTT-2 | US-OTT-3 | US-OTT-4 |
|---|---|---|---|---|
| 1 Problem clear, domain language | PASS | PASS | PASS | PASS |
| 2 Persona specific (Ana Moreno) | PASS | PASS | PASS | PASS |
| 3 ≥3 domain examples, real data | PASS (3) | PASS (3) | PASS (3) | PASS (3) |
| 4 UAT 3-7 Given/When/Then | PASS (6) | PASS (4) | PASS (6) | PASS (4) |
| 5 AC derived from UAT | PASS | PASS | PASS | PASS |
| 6 Right-sized (1-3 days) | PASS | PASS | PASS | PASS |
| 7 Technical notes/constraints | PASS | PASS | PASS | PASS |
| 8 Dependencies resolved/tracked | PASS (none) | PASS (US-1) | PASS (US-1) | PASS (US-1; ADR-0073 live) |
| 9 Outcome KPIs measurable | PASS | PASS | PASS | PASS |
| JTBD `job_id` = J-OPS-007 in jobs.yaml | PASS | PASS | PASS | PASS |
| Elevator Pitch names real CLI | PASS | PASS | PASS | PASS |

**DoR: PASSED.** Caveats (resolved by DESIGN: the 10 s / 1 s bounds are C6/C3; #269 and #317 verified open): peer-review dispatch was not run in this DISCUSS invocation (orchestrator to dispatch `nw-product-owner-reviewer` if wanted).

## `[REF]` Wave-decisions summary

Minted J-OPS-007 (not elevated); persona Ana extended; walking skeleton = slice 01; auth limitation recorded on #81 per user ruling; #348 not landed and not blocking; stdio mode, byte-exactness, no public listener, clean teardown and right-instance locked as requirements (D2-D8); all five DESIGN questions left open with research recommendations recorded as inputs; no code touched, no issue created.

---

## Wave: DESIGN / [REF] Reading checklist

> Status: DESIGN authored by Morgan (nw-solution-architect), PROPOSE mode, 2026-11-29. **DD-1 to DD-9 are APPROVED by the user (2026-11-29)** (`.claude/rules/design.md`); the design is ready for independent DESIGN review. Contract-shaping validation V1-V4 has run (findings under `spike/`) and the Quint model `specs/quint/operator-tunnel/` is checked; `nwave-ai outcomes check-delta` was not run. Issues #317 and #269 were verified open by the user's ruling (see Scope limitations).

- ✓ `CLAUDE.md`, `.claude/rules/{design,rust,testing,development,reconcilers,workflows}.md` (testing.md § "Classify external execution", § "Test placement", § "Quint conformance" read)
- ✓ `docs/product/architecture/brief.md` (section map; `## Application Architecture` head), `c4-diagrams.md` (head)
- ✓ ADR-0173 (read in full); ADR-0145/0174/0214/0216 cited through ADR-0173 and `dial.rs`, not re-read; ⊘ operator HTTPS / CLI ADRs (ADR-0010, ADR-0014, ADR-0015) cited by the research and by the code comments, not re-read
- ✓ DISCUSS `feature-delta.md`; ⊘ `slices/*.md` (summarised by the delta's slice map; not re-read); ✓ `README.md`; ✓ research `operator-tcp-tunnel-comprehensive-research.md` (read in full)
- ✓ Code verified against the research: `guest_transport/dial.rs`, `guest_network/dial.rs`, `guest_network_composition.rs` (`OwnerDial`), `lib.rs` (`AppState`, `ServerHandle::shutdown`, router), `handlers.rs` (restart/alloc_status), `error.rs` (`to_response`), `cli/http_client.rs`, `overdrive-dataplane/src/mtls/inbound.rs` (leg-S relay), `Cargo.lock`
- ⊘ Not read: `tls_bootstrap.rs` beyond the grep hits (538, 543), `commands/*`, the probe-runner source (its `DialPurpose::Probe` use is taken from the research), `quint_owner_flows.rs` internals

## Wave: DESIGN / [REF] Kernel and code facts the design rests on

- A VMM exit resets the host vsock: `vendors/linux/drivers/vhost/vsock.c:721-768 @ v7.0` (`vhost_vsock_reset_orphans` sets `sk_err = ECONNRESET`, `:749`). Half-close is the existing `shutdown_write` contract (ADR-0173).
- The owner's CID entry carries the allocation id: `guest_network/dial.rs:80-83` (`entry.alloc`); `flow_owner.rs:886` (`GuestLeaseObservation.leases`).
- The existing by-address `dial` (`guest_network/dial.rs:52-100`) resolves the CID and checks `CidPhase::Active` and the declared port under one state-lock acquisition, drops it, then re-acquires it for admission (quiescence, session, quota, node slot) with no recheck of phase, ports or `entry.alloc`; a retire between the two locks admits leg-S or the VM probe runner to a guest that is no longer Active or no longer declares the port (rust.md § "Check-and-act must be atomic"). DD-9 removes this shape.
- Stop order in the action shim (`crates/overdrive-control-plane/src/action_shim/mod.rs`): a Service stop calls `driver.stop` first (the guest receives SHUTDOWN, sshd half-closes or closes, the VMM exits, the host vsock is reset) and only then `retire_guest_network_lease`, then teardown (owner abort), at `:858`/`:872`, `:946`/`:951`, `:1549`/`:1555` (`cleanup_restart_successor`), `:2411`/`:2437` and `:3199`/`:3209`; `reclaim_guest_network` (`:1446` before `:1450`) and `:1584` before `:1586` already retire first. The owner abort wakes only calls pending inside the stream (`HostStreamInner`); after a guest half-close nothing is pending, so an idle tunnel is not woken, and a mid-transfer tunnel sees the vsock reset first. The owner's own fact (the lease phase) is therefore the only signal that does not depend on guest events; DD-11 makes it change first.

## Wave: DESIGN / [REF] Decisions (all APPROVED by the user, 2026-11-29 and 2026-11-30)

| ID | Decision (one sentence) | Source question | ADR | Status |
|---|---|---|---|---|
| DD-1 | `overdrive tunnel <WORKLOAD> <PORT> [--alloc <ALLOC_ID>]` is a stdio-only verb; one connection per process; no local-listener mode (limitation tracked on #391). | Q1 | ADR-0372 | APPROVED (2026-11-29) |
| DD-2 | The tunnel is one HTTP/1.1 Upgrade (`overdrive-tunnel/1`) on `GET /v1/workloads/{id}/tunnel?port=&alloc=`, sent by an `http1_only` client, answered `101` only after the guest dial paired; the handler refuses a request that is not HTTP/1.1 with the upgrade token before it dials; every refusal before `101` is an ordinary typed `ErrorBody` status. | Q2 | ADR-0373 | APPROVED (2026-11-29) |
| DD-3 | After `101` the stream carries length-framed `DATA` / `HALF_CLOSE` / `END{cause}` frames, not raw bytes, so the CLI learns the classified end from the server instead of inferring it from TLS close behaviour. | Q6 (error reporting) | ADR-0374 | APPROVED (2026-11-29) |
| DD-4 | `GuestStream` gains an owned-halves split so the two directions of a tunnel are pumped by independent tasks. | Q6 (duplex), V1 | ADR-0375 | APPROVED (2026-11-29) |
| DD-5 | The tunnel dials with `DialPurpose::Relay` and shares the existing 4,096 per-allocation relay quota; no new variant, no new quota. | Q3 | ADR-0376 | APPROVED (2026-11-29) |
| DD-6 | The tunnel dials **by allocation** through a new narrow port `GuestAllocationDial` that the guest-flow owner implements, closing the stale-`workload_addr` hazard in the owner's serialized admission (defence-in-depth severity, measured by V4); the handler selects the newest Running allocation deterministically from observation rows, `--alloc` overrides the selection, and the dial is one attempt. | Q5, V4 | ADR-0377 | APPROVED (2026-11-29) |
| DD-7 | Any declared TCP listener of a VM Service is tunnelable; no spec field is added; the owner and the handler both refuse an undeclared port. | Q4 | ADR-0378 | APPROVED (2026-11-29) |
| DD-8 | A `TunnelSupervisor` owned by the server admits each session for its selected allocation before the dial and tracks it under a cooperative cancellation token; `ServerHandle::shutdown` cancels it and waits until no session is live as its first stage (no timeout that leaves sessions live); a Service stop ends sessions through the owner's existing abort. Each session has a 1 s `END` deadline. | Q6 (teardown) | ADR-0379 | APPROVED (2026-11-29) |
| DD-9 | `GuestStreamDial::dial` performs resolution, the Active and declared-port checks and admission in one lock acquisition, the same atomicity C4 pins for `dial_allocation`; no public API change (the `GuestStreamDial` signature and documented contract are unchanged; the contract's "serialized admission" now holds in the implementation). User scope ruling folding the fix into this feature's DELIVER work. | user ruling | none (internal structure) | APPROVED (2026-11-29) |
| DD-10 | The `END` cause for an allocation ending comes from the owner's authoritative fact, not from which guest-stream event arrives first. The owner exposes, keyed by allocation, a readable and awaitable "this allocation's lease is no longer Active" fact (`GuestAllocationDial::watch_lease`, C4). The session conductor selects on it even when no stream call is pending, and on any guest terminal event samples it: lease non-Active gives `END(AllocationEnded)`; lease still Active gives the guest's own cause (a guest crash stays `GuestReset`, a clean guest close stays `Completed`). Reuses the existing lease phase; no new state machine. | stop-path audit (code facts below) | ADR-0374 (cause), ADR-0377 (surface) | APPROVED (2026-11-30) |
| DD-11 | Every stop path retires the allocation's guest-network lease before `driver.stop` (the `StopAllocation` arm and the sibling terminal arms, C6), as `reclaim_guest_network` already does; teardown, release and terminal-row order are otherwise unchanged. A stopping instance also refuses new tunnel dials (`NotServing`). | stop-path audit | ADR-0379 | APPROVED (2026-11-30) |
| DD-12 | The Quint model merges its steps to production's atomic steps: the client-DATA relay (`CliSend`/`SrvReadClient`/`SrvWriteGuest`) and the shutdown cancel (`BeginShutdown`/`DialCancelled`); the merge also covers the conductor's whole terminal turn: when the client is reading and a terminal cause is observable, the session ends in the same model step as the triggering action (cause by production's biased select order: cancel, lease fact, guest reset, both directions half-closed; queued DATA flushed, END written once, slot/permit released), and `ObserveTerm`, `ObserveLeaseEnded`, `SendEnd` and `EndDeadline` no longer exist; `ConductorDeadline` models the clock passing the 1 s deadline while the client is stalled (END dropped); invariants unchanged ("Formal protocol model"). | model/production audit | none (model only) | APPROVED (2026-11-30) |

The user approved DD-1 to DD-9 on 2026-11-29 and DD-10 to DD-12 on 2026-11-30; this table is the stable ID list.

### Consequences the user is asked to accept (not separate decisions)

- DD-3 and DD-10: a stop, a replacement, a quiescence and a control-session loss all surface as one end cause, `AllocationEnded`, because the owner reports them all as one fact, the lease no longer being Active (C4 `watch_lease`). The CLI message cannot say "stopped" more precisely than "the instance was stopped, replaced, or its guest network was paused by the node".
- DD-5: a flood of mesh clients to one VM can make an operator tunnel to that VM answer `Capacity`, and the reverse.
- DD-7: declaring port 22 on a Service for the tunnel also makes it a Service listener (frontend, probes, mesh backend), and any operator who can reach the endpoint can tunnel to it (#269, #81).

## Wave: DESIGN / [REF] Component decomposition

| Component | Crate | Responsibility | New / EXTEND |
|---|---|---|---|
| `tunnel` CLI command | `overdrive-cli` (`commands/tunnel.rs`, `cli.rs` `Command::Tunnel`) | Parse args, open the upgrade, pump stdin to `DATA`/`HALF_CLOSE` frames and frames to stdout, classify the end, one stderr line, exit status | New file; EXTEND `cli.rs`, `main.rs` |
| `ApiClient::open_tunnel` + h1-only tunnel client | `overdrive-cli/src/http_client.rs` | Second reqwest client (`http1_only`, no total timeout, connect timeout kept); builds the upgrade request; maps non-101 to `CliError::HttpStatus` | EXTEND |
| `tunnel::wire` | `overdrive-control-plane` (shared by server and CLI, like `api`) | Pure frame codec, `TunnelEnd`, constants | New (pure) |
| `tunnel::select` | `overdrive-control-plane` | Pure `select_tunnel_allocation` over observation rows | New (pure) |
| `tunnel_workload` handler | `overdrive-control-plane/src/handlers.rs` | Validate, read intent + rows, select, `dial_allocation`, register session, answer 101, spawn pumps | EXTEND `handlers.rs`, `lib.rs` router |
| `TunnelSupervisor` + session pumps | `overdrive-control-plane/src/tunnel/` | Admit/track/cancel sessions; two pumps per session on split halves; one conductor deciding the `END` cause | New |
| `GuestAllocationDial` port | `overdrive-core/src/guest_transport/dial.rs` | Driving port: dial an allocation's declared TCP port | New trait beside `GuestStreamDial` |
| `GuestStream::into_split` | `overdrive-core` + three `GuestStreamIo` impls (host flow_io, sim flow_io, `OwnerObservedStream`) + `SimGuestStreamDial` | Owned read/write halves | EXTEND |
| Owner `dial_allocation` | `overdrive-control-plane/src/guest_network/dial.rs`, `OwnerDial`, `overdrive-sim` | Same admission order as `dial`, resolved by allocation | EXTEND (shared internals with `dial`) |
| Owner by-address `dial` | `overdrive-control-plane/src/guest_network/dial.rs` (`:52-100`) | Resolve CID, check Active and declared port, and admit (quiescence, session, quota, node slot) in one lock acquisition (DD-9); signature and contract unchanged | CHANGE (internal) |
| `ControlPlaneError::Tunnel(TunnelRefusal)` | `error.rs` | Typed refusals mapped by `to_response` | EXTEND |

Style: modular monolith, ports-and-adapters, unchanged. Team boundary: single team; Conway check not triggered. Paradigm: object-oriented (CLAUDE.md); the pure functions are free functions, the shell is the handler and the supervisor.

## Wave: DESIGN / [REF] Driving and driven ports

- **Driving**: `overdrive tunnel` (CLI); the operator route `GET /v1/workloads/{id}/tunnel`; the core port `GuestAllocationDial` (new, driven by the handler, implemented by the owner).
- **Driven**: `GuestAllocationDial` (owner, sim); `ObservationStore::alloc_status_rows` (existing); `IntentStore::get` (existing); `Clock` (existing, for the `END` write deadline).
- Read/write split of ports (principle 12): the handler's only mutating driven effect is the dial; selection is pure over rows already read. `GuestReadHalf` exposes no write method and `GuestWriteHalf` exposes no read or `end`.

## Wave: DESIGN / [REF] Pinned interface contracts

> These are the contracts DISTILL tests and DELIVER implements. A gap is surfaced to the user, never improvised (CLAUDE.md § "Implement to the design"). Internal structure (pump task layout, buffer sizes beyond the stated frame bound, module-private types) is the crafter's.

### C1. CLI surface

```
overdrive tunnel <WORKLOAD> <PORT> [--alloc <ALLOC_ID>]
```
- `WORKLOAD`: `WorkloadId`; `PORT`: `ListenPort` (non-zero u16); `--alloc`: `AllocationId`. Parsed by clap into `WorkloadId`/`ListenPort`/`AllocationId` newtypes (parse errors are clap errors, exit 2).
- stdout carries only the bytes the guest sent; every diagnostic is one line on stderr prefixed `overdrive tunnel: `; exit 0 only when the session ended with `END(Completed)`; every other ending, refusal and transport failure exits non-zero.
- Stderr line per ending (the `Display` of `TunnelCliError`):

| Ending | stderr text after the prefix |
|---|---|
| `END(GuestReset)` | `the guest reset the connection` |
| `END(AllocationEnded)` | `the instance was stopped, replaced, or its guest network was paused by the node; connection closed` |
| `END(ServeShutdown)` | `overdrive serve is shutting down; the connection to serve was lost` |
| no `END` (`ConnectionLost`) | `lost the connection to overdrive serve` |
| refusal before `101` | the typed `ErrorBody.message`, which names the cause and the next step (C2); for `NoRunningInstance` the message states the states seen and names `overdrive workload restart <id>` with the refused workload's id (user ruling 2026-11-29) |
- Config only from `~/.overdrive/config` (no endpoint flag).
- Help text states the selection rule (DD-6).
- The CLI pumps its two directions as independent tasks: stdin to connection (`DATA`, then `HALF_CLOSE` at stdin EOF) never waits on connection to stdout, and the reverse. A stdin EOF does not end the process; the process ends on `END`, on a lost connection, or on a local I/O error.

Library surface (CLI crate `commands::tunnel`), driven by tests with injected stdio:

```rust
pub struct TunnelArgs {
    pub workload: WorkloadId,
    pub port: ListenPort,
    pub alloc: Option<AllocationId>,
    pub config_path: PathBuf,
}

pub async fn tunnel<R, W>(args: TunnelArgs, stdin: R, stdout: W) -> Result<(), CliError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static;
```

`CliError` gains `Tunnel { source: TunnelCliError }` (dedicated `#[from]` variant, never flattened):

```rust
#[derive(Debug, thiserror::Error)]
pub enum TunnelCliError {
    /// The server refused before 101; `body` is the typed `ErrorBody`.
    #[error("{}", body.message)]
    Refused { status: u16, body: ErrorBody },
    /// The session ended with a server-reported cause other than `Completed`.
    /// Display: the stderr text of the table above for `cause` (a crate-private mapping).
    /// `Ended` is never constructed with `TunnelEnd::Completed`: `Completed` is never displayed
    /// (the CLI exits 0 silently), so the table has no row for it and no text is part of the contract.
    #[error("{}", ended_text(*cause))]
    Ended { cause: TunnelEnd },
    /// The connection ended with no `END` frame (serve restarted, network lost, TLS reset).
    #[error("lost the connection to overdrive serve")]
    ConnectionLost,
    /// The server sent a frame sequence the protocol forbids.
    #[error("protocol error: {detail}")]
    Protocol { detail: String },
    /// Local stdin/stdout I/O failed.
    #[error("local I/O error: {source}")]
    LocalIo { #[source] source: std::io::Error },
}
```

`ApiClient`:

```rust
impl ApiClient {
    pub async fn open_tunnel(
        &self,
        workload: &WorkloadId,
        port: ListenPort,
        alloc: Option<&AllocationId>,
    ) -> Result<TunnelStream, CliError>;
}

/// An established upgraded connection: `AsyncRead + AsyncWrite + Unpin + Send`.
pub struct TunnelStream { /* private */ }
```
`open_tunnel` uses a client built with `http1_only()` (the default ALPN negotiates h2, where the upgrade fails with `PROTOCOL_ERROR`; V2a), connect timeout 10 s kept, returns `Err(CliError::HttpStatus)` for any non-101 response. A total request timeout does not end an upgraded stream (V2a measured a 90 s idle-then-active stream surviving a 30 s timeout); the tunnel client sets none because it would govern only the request before `101`.

### C2. HTTP route and upgrade wire contract

```
GET /v1/workloads/{id}/tunnel?port=<u16>[&alloc=<AllocationId>] HTTP/1.1
Connection: Upgrade
Upgrade: overdrive-tunnel/1
```
Success: `101 Switching Protocols`, `Connection: Upgrade`, `Upgrade: overdrive-tunnel/1`; the connection then carries C3 frames in both directions until it ends. The `101` is sent only after `GuestAllocationDial::dial_allocation` returned a stream, and only after the supervisor admitted the session (permit held before the dial and kept until the session ends). Before selection and dial the handler checks that the request is HTTP/1.1 and carries the upgrade token; otherwise it answers the existing `Validation` refusal with `field = "upgrade"` and dials nothing.

Handler signature (public in the crate for the router and OpenAPI, like its siblings):

```rust
pub async fn tunnel_workload(
    State(state): State<AppState>,
    Path(workload_id): Path<String>,
    Query(query): Query<TunnelQuery>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ControlPlaneError>;

pub struct TunnelQuery { pub port: u16, pub alloc: Option<String> }  // in `api`
```

Refusals (all before 101, body `ErrorBody { error, message, field }`, `to_response` arm per variant of `TunnelRefusal`, which `ControlPlaneError::Tunnel(#[from] TunnelRefusal)` carries):

| `TunnelRefusal` variant | HTTP | `error` | Cause | CLI next-step text names |
|---|---|---|---|---|
| (existing `Validation`) malformed id / port 0 / bad alloc / not HTTP/1.1 or no `Upgrade: overdrive-tunnel/1` | 400 | `validation` | `field` = `id`/`port`/`alloc`/`upgrade` | the field (for `upgrade`: upgrade the CLI) |
| (existing `NotFound`) unknown workload | 404 | `not_found` | no such Service; message lists declared workloads | `overdrive deploy` |
| `NotVmService` | 409 | `tunnel_not_vm_service` | Job/Schedule or non-VM Service | "tunnels need a VM Service" |
| `PortNotDeclared { declared: Vec<ListenPort> }` (ascending by port, deduplicated) | 409 | `tunnel_port_not_declared` | port not a declared TCP listener; message names declared ports in that order | the declared ports |
| `NoRunningInstance { workload: WorkloadId, observed: Vec<AllocState> }` (variant carries the workload id, user ruling 2026-11-29; `observed` is the distinct states of this workload's rows on this node, in `AllocState` declaration order (Pending, Running, Draining, Suspended, Terminated, Failed), deduplicated) | 409 | `tunnel_no_running_instance` | no Running row on this node; message names states seen in that order | `overdrive workload restart <id>` |
| `AllocNotRunning` | 409 | `tunnel_alloc_not_running` | `--alloc` names a row that is not a Running instance of this workload | `overdrive workload describe` |
| `InstanceNotServing` | 409 | `tunnel_instance_not_serving` | owner answered `NotServing` or `NoSession`: instance replaced after selection, not yet Active, or its control session is down | retry |
| `GuestRefused` | 502 | `tunnel_guest_refused` | `GuestDialError::Refused` (nothing listens) | start the guest service |
| `GuestTimedOut` | 504 | `tunnel_guest_timeout` | `TimedOut` or `PairingDeadline` | retry |
| `GuestUnreachable` | 502 | `tunnel_guest_unreachable` | `Unreachable` (VMM gone) | `overdrive workload describe` |
| `Capacity` | 503 | `tunnel_capacity` | `Capacity` (allocation quota or node slots) | retry later |
| `Unavailable` | 503 | `tunnel_unavailable` | `Quiesced`, or `serve` shutting down (supervisor closed) | retry |

One dial attempt per request; the handler never retries or re-selects inside the request.

### C3. Frame wire contract (`overdrive_control_plane::tunnel::wire`, pure)

```
frame      = kind:u8 , body
DATA       kind=0x01, len:u32-BE (1..=65536), len bytes of tunnel payload
HALF_CLOSE kind=0x02, (no body)
END        kind=0x03, cause:u8   (server -> client only; terminal)
cause      0x00 Completed | 0x01 GuestReset | 0x02 AllocationEnded | 0x03 ServeShutdown
```

```rust
pub const TUNNEL_UPGRADE_TOKEN: &str = "overdrive-tunnel/1";
pub const TUNNEL_MAX_DATA: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelFrame { Data(Bytes), HalfClose, End(TunnelEnd) }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelEnd { Completed, GuestReset, AllocationEnded, ServeShutdown }
impl TunnelEnd { pub const fn as_str(self) -> &'static str; }  // "completed" | "guest_reset" | "allocation_ended" | "serve_shutdown"

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("data frame of {len} bytes exceeds the {TUNNEL_MAX_DATA}-byte bound")] DataTooLarge { len: usize },
    #[error("empty data frame")] EmptyData,
    #[error("unknown frame kind {kind:#04x}")] UnknownKind { kind: u8 },
    #[error("unknown end cause {cause:#04x}")] UnknownEndCause { cause: u8 },
}

pub fn encode_frame(frame: &TunnelFrame, out: &mut Vec<u8>) -> Result<(), FrameError>;

#[derive(Debug, Default)]
pub struct FrameDecoder { /* private */ }
impl FrameDecoder {
    pub fn new() -> Self;
    pub fn push(&mut self, input: &[u8]);
    /// `Ok(None)` when more input is needed; frames come out in order; byte-exact for any input chunking.
    pub fn next_frame(&mut self) -> Result<Option<TunnelFrame>, FrameError>;
}
```

Session sequencing rules (invariants the session enforces and the model checks, not codec errors):
1. Each direction carries `DATA*` then at most one `HALF_CLOSE`; `DATA` after a sender's `HALF_CLOSE` is a protocol violation (the receiver closes the connection).
2. Client to server: stdin EOF sends `HALF_CLOSE`; the server answers it with `GuestWriteHalf::shutdown_write`. The client never sends `END`; an abnormal client end is a closed connection.
3. Server to client: guest `Ok(0)` read with `end() == Some(HalfClose)` sends `HALF_CLOSE`.
4. `END` is sent exactly once and is the last frame. The conductor selects on four things: the guest read half, the client read side, the supervisor cancel, and the allocation's lease watch (C4 `AllocationLeaseWatch::ended`), the last even when no stream call is pending. The first terminal event it observes fixes the cause. Supervisor cancellation sends `END(ServeShutdown)`. The lease watch becoming ended sends `END(AllocationEnded)`. On a guest terminal event (a read `Err(ConnectionReset)` or `Err(ConnectionAborted)`, or both directions half-closed) the conductor samples `AllocationLeaseWatch::is_ended()` first: ended gives `END(AllocationEnded)`, whatever the guest event was; not ended gives the guest's own cause (`Err(ConnectionReset)` gives `GuestReset`, both directions half-closed gives `Completed`; an `Err(ConnectionAborted)` is an owner abort, which every owner path issues only after the lease left Active, so it always samples ended). So `AllocationEnded` is sent iff the lease was non-Active at the conductor's first observation of a non-cancel terminal event, and `Completed` only when both directions have half-closed and the lease was Active. There is no claim about occurrence order of the events; when several are ready together any of them may be the one observed, but the lease sample is taken at that observation, never inferred from which guest event arrived first.
5. Every `DATA` frame queued before a terminal event is flushed before `END`. One deadline, `TUNNEL_END_WRITE_DEADLINE` (1 s on the injected `Clock`), starts at the terminal event the conductor observes and covers the flush of all queued `DATA` and the `END` write together; if it expires, or a write fails, the connection is dropped with no `END`. After writing `END` the server performs a lingering close within the same deadline: it shuts down the write side of the upgraded connection, reads and discards the operator's input until EOF or the deadline, then closes; the session permit is released only after that, so a serve shutdown never returns while a session still holds its connection. Reason: closing a TCP socket with unread received data makes the kernel send RST, which can destroy an `END` the client has not yet read.
6. A client that sees EOF or a TLS error with no `END` reports `ConnectionLost`. A client connection that closes before `END(Completed)` ends the session with no `END`: the server drops both halves and the permit is released. `END(Completed)` is never sent for a vanished client.

### C4. Core port `GuestAllocationDial` and `GuestStream` split (`overdrive-core::guest_transport::dial`)

```rust
#[async_trait::async_trait]
pub trait GuestAllocationDial: Send + Sync {
    /// Dials a declared TCP listen port of the allocation `alloc` (Relay purpose).
    async fn dial_allocation(
        &self,
        alloc: &AllocationId,
        port: ListenPort,
    ) -> Result<GuestStream, GuestDialError>;

    /// The owner's fact "this allocation's lease is no longer Active", keyed by allocation.
    /// Synchronous and infallible; see the `watch_lease` contract below.
    fn watch_lease(&self, alloc: &AllocationId) -> AllocationLeaseWatch;
}

/// Cloneable handle on the owner's lease-phase fact for one allocation.
#[derive(Debug, Clone)]
pub struct AllocationLeaseWatch { /* private */ }
impl AllocationLeaseWatch {
    /// True iff the lease is not Active now: absent, Retiring, released, or the owner is dropped or unbound.
    pub fn is_ended(&self) -> bool;
    /// Resolves when `is_ended()` is true; resolves at once if it already is. Cancel-safe.
    pub async fn ended(&self);
    /// A watch already ended: for an absent, never-granted, released or unbound allocation. `is_ended()` is true at once.
    pub fn ended_now() -> AllocationLeaseWatch;
    /// A live watch and the owner-side handle that ends it; the watch reads not-ended until the handle ends it.
    pub fn channel() -> (AllocationLeaseEnd, AllocationLeaseWatch);
}

/// Owner-side handle of one allocation's lease fact. Not `Clone`: one end-signaller per watch family.
#[derive(Debug)]
pub struct AllocationLeaseEnd { /* private */ }
impl AllocationLeaseEnd {
    /// Marks the lease ended; every watch cloned from the paired one observes it. Idempotent, synchronous, infallible.
    /// Dropping the handle without calling `end` also ends the watch.
    pub fn end(&self);
}
```
DD-10 constructor detail (approved with DD-10, 2026-11-30; gap found by DISTILL). No tokio type appears in the public signatures (the `AllocationLeaseWatch` / `AllocationLeaseEnd` internals are the crafter's choice); `AllocationLeaseEnd` is `Send + Sync`, and `AllocationLeaseWatch` stays `Debug + Clone` and `Send + Sync`. Semantics: monotone (an ended watch never reads not-ended), every clone observes the same end, ending twice is a no-op, and a watch from `ended_now()` shares no handle. An implementer holds the `AllocationLeaseEnd` beside its lease phase, ends it when the phase leaves Active (or the lease is released), and hands out `watch.clone()` from `watch_lease`; it returns `ended_now()` where it has no Active lease.

`watch_lease` contract. The fact is a projection of the owner's existing lease phase (`GuestLeaseView`: `Launched { Admitted }` is Active; `Launched { Retiring }`, absent and released are not) with a change wake; it adds no state machine and no new phase. It is **monotone** per allocation: once `is_ended()` is true it stays true, because an `AllocationId` is never re-leased (a successor has a new id). Edge cases: a lease already non-Active, absent or never granted at `watch_lease` time reads ended at once, so `ended()` resolves immediately; an unbound or dropped owner (`OwnerDial` unbound, owner stopped) reads ended; a watch outlives the stream and the session. It wakes without any stream call pending, which is its reason to exist: the owner's abort wakes only calls pending inside the stream. The handler obtains the watch before `dial_allocation` and hands it to the session; dial refusal needs no watch. Implemented by `HostSharedGuestNetworkOwner`, `OwnerDial`, `SimSharedGuestNetworkOwner`, `SimGuestStreamDial` (the same four as `dial_allocation`).

`dial_allocation` contract: identical to `GuestStreamDial::dial` (admission order, outcomes, aborts, late replies, cancellation, concurrency) with these differences. (1) Step 1 resolves the **allocation's own lease** in the owner's serialized order: no lease for `alloc`, a lease not Active, or `port` not among that lease's declared TCP listen ports gives `NotServing`; the target address is the lease's `workload_addr` read in the same serialized step, so no other allocation's address can be dialled. The lease resolution, the Active-phase check, the declared-port check, the check that the entry's allocation equals `alloc`, and the quiescence, session, quota and node-slot admission happen under **one** acquisition of the owner's state lock, with no release between a check and the admission it gates. (2) The purpose is `Relay` (node slot and allocation quota). Implemented by `HostSharedGuestNetworkOwner`, `OwnerDial` (unbound or dropped owner: `NotServing`), `SimSharedGuestNetworkOwner`, `SimGuestStreamDial`. `GuestStreamDial` is unchanged.

```rust
impl GuestStream {
    /// Splits into independently usable halves. Consumes the stream.
    pub fn into_split(self) -> (GuestReadHalf, GuestWriteHalf);
}

#[must_use] #[derive(Debug)] pub struct GuestReadHalf { /* private */ }
impl GuestReadHalf {
    pub async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize>;
    pub fn end(&self) -> Option<GuestStreamEnd>;
}

#[must_use] #[derive(Debug)] pub struct GuestWriteHalf { /* private */ }
impl GuestWriteHalf {
    pub async fn write(&mut self, buf: &[u8]) -> std::io::Result<usize>;
    pub async fn shutdown_write(&mut self) -> std::io::Result<()>;
}

// GuestStreamIo gains one method; the two object traits below carry its members, split by direction.
pub trait GuestStreamIo: Send + std::fmt::Debug {
    fn split(self: Box<Self>) -> (Box<dyn GuestStreamReadIo>, Box<dyn GuestStreamWriteIo>);
    /* existing members unchanged */
}

#[async_trait::async_trait]
pub trait GuestStreamReadIo: Send + std::fmt::Debug {
    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize>;   // GuestStreamIo::read contract
    fn end(&self) -> Option<GuestStreamEnd>;                              // GuestStreamIo::end contract
}

#[async_trait::async_trait]
pub trait GuestStreamWriteIo: Send + std::fmt::Debug {
    async fn write(&mut self, buf: &[u8]) -> std::io::Result<usize>;      // GuestStreamIo::write contract
    async fn shutdown_write(&mut self) -> std::io::Result<()>;            // GuestStreamIo::shutdown_write contract
}
```
`GuestReadHalf` and `GuestWriteHalf` each own one boxed object and delegate unchanged, as `GuestStream` delegates to `GuestStreamIo`. The two halves share the stream's one resource state (host vsock, watch, node slot, quota place); the owner's abort wakes pending calls on both halves, and the resource is released by whichever happens first: the owner abort, or the drop of the last of the two halves (the production impl holds it behind a shared owner of the two halves; its form is the crafter's).
Split contract: reads and writes on the two halves make progress independently (a pending write never delays a read, and the reverse); each method keeps its unsplit meaning, error mapping (`ConnectionReset` / `ConnectionAborted` / `BrokenPipe`) and cancel-safety; `end()` is answered from the read half; an owner abort wakes a call **pending** on either half with `ConnectionAborted` (it wakes nothing else: a half-closed or idle stream has no pending call, which is why the allocation-ended fact is `watch_lease`, not the abort); a call made after the abort fails with `ConnectionAborted`; dropping one half changes nothing on the wire; the host vsock closes (guest receives `0x3`), the watch aborts and the node slot and quota place are released when the **last** half drops or at the owner's abort, whichever is first (EVMOD-AB). Splitting a stream that already ended is allowed; the halves report that end.

### C5. Server components

```rust
// overdrive-control-plane::tunnel
pub fn select_tunnel_allocation(
    rows: &[AllocStatusRow],
    workload: &WorkloadId,
    node: &NodeId,
    pin: Option<&AllocationId>,
) -> Result<AllocationId, TunnelRefusal>;
```
Pure. Eligible: `workload_id == workload`, `node_id == node`, `state == Running`, `workload_addr.is_some()`. With `pin`: the pinned row must be eligible, else `AllocNotRunning`. Without: the eligible row with the greatest `updated_at`, ties by `alloc_id` descending order of `AllocationId`'s `Ord` (greatest wins). No eligible row: `NoRunningInstance { workload, observed }` with `observed` the distinct `state` values of the rows with `workload_id == workload` and `node_id == node`, in `AllocState` declaration order, deduplicated (empty when the workload has no row here). The rule is documented in the verb's help and the route's OpenAPI text. The row read is a hint; the owner's `dial_allocation` is the authority on whether the allocation serves.

```rust
pub struct TunnelSupervisor { /* private */ }
impl TunnelSupervisor {
    pub fn new(clock: Arc<dyn Clock>) -> Self;                 // port required, never defaulted
    /// Admits a session, or answers `Unavailable` once `shutdown` has begun.
    /// Called after selection and before the dial.
    pub fn admit(&self) -> Result<SessionPermit, TunnelRefusal>;
    /// Number of live sessions (conformance projection).
    pub fn live_count(&self) -> usize;
    /// Stops admitting, cancels every session (an in-flight dial included), and returns when no session is live.
    pub async fn shutdown(&self);
}
```
Permit contract: a session is live from `admit` until its `SessionPermit` drops, which happens once, after the conductor has finished the terminal flush or deadline and both guest halves are dropped, or on any refusal, dial failure or client drop before `101`. Dropping a dial future mid-pairing aborts the dial and releases its node slot and quota place (ADR-0173 cancellation contract, `crates/overdrive-core/src/guest_transport/dial.rs:51-52`; the owner's `DialCancelGuard`, `crates/overdrive-control-plane/src/guest_network/dial.rs:141-144,158-169`). Between the `101` dispatch and `hyper::upgrade::on` resolving, the session waits on the upgrade future together with the supervisor cancel: a cancel or an `on` error drops both guest halves and the permit (slot and quota place released) and sends no `END`, because there is no upgraded connection to write it to. `shutdown` has no timeout parameter: every session's end is bounded by construction (the cancel is observed at every await including the dial and the upgrade wait, the terminal flush is bounded by C3 rule 5, halves drop without waiting), so it returns without leaving a live session. Cancellation is cooperative, never `abort()`, and a superseded session is not interrupted mid-effect except at shutdown, the cooperative-cancellation exception (`.claude/rules/reconcilers.md` § "Superseded in-flight work runs to its bound"; `.claude/rules/rust.md` § "Concurrency & async"). The caller measures its elapsed time on the `Clock` for the drain-deadline subtraction.
`AppState` gains `pub(crate) guest_alloc_dial: Arc<dyn GuestAllocationDial>` and `pub(crate) tunnels: Arc<TunnelSupervisor>`; the fixture constructor `AppState::new` default-composes an unbound dial (`NotServing`) and a fresh supervisor, mirroring its `mtls_worker: None` precedent. `run_server` passes the boot's one `OwnerDial` (the same `Arc` already given to the probe runner and leg-S, `lib.rs:3358-3370`).

### C6. Teardown contract

- **Service stop**: the stop path runs in this order: (1) `retire_guest_network_lease` (lease Active to Retiring: new tunnel dials now answer `NotServing`, and every `AllocationLeaseWatch` for the allocation becomes ended), (2) `driver.stop` (the guest receives SHUTDOWN; it may close, half-close or reset the vsock), (3) teardown (owner abort of any still-pending stream call, flow slot and quota place released), (4) the terminal row. DD-11 pins step 1 before step 2 in every stop arm: `StopAllocation` and the sibling terminal arms that call `driver.stop` (`action_shim/mod.rs` `:858`/`:872`, `:946`/`:951`, `:1549`/`:1555`, `:2411`/`:2437`, `:3199`/`:3209`; line numbers approximate, the crafter audits every `driver.stop` call site), as `reclaim_guest_network` already does. Steps 3 and 4 and release are otherwise unchanged. Because the lease is already non-Active when any guest event the stop causes arrives, the conductor's sample (C3 rule 4) answers `END(AllocationEnded)` for a mid-transfer reset, a half-close and an idle session alike, and an idle or half-closed session ends on the watch with no guest event at all. No tunnel-specific action in the stop path.
- **Replacement / quiescence / session loss**: each retires the lease (the same fact, ended), so the conductor sends `END(AllocationEnded)` by the same rule; the owner abort wakes any call still pending and drops the halves.
- **Guest VM exit / guest abort with the lease still Active** (a guest crash): `ConnectionReset` becomes `END(GuestReset)`. **Guest clean close with the lease still Active**: `HALF_CLOSE`, then `END(Completed)` once the client's `HALF_CLOSE` also arrived. The same guest events after the lease left Active are `AllocationEnded` (C3 rule 4). A vanished client ends the session with no `END` (C3 rule 6).
- **`serve` shutdown**: `ServerHandle::shutdown` runs a `tunnels` stage **first**, with the gateway stage (before the convergence cancel and before the guest-network owner stops), awaiting `TunnelSupervisor::shutdown()` and subtracting its elapsed time from the drain deadline exactly as the gateway stage does (`lib.rs:3065-3080`). Sessions end per C3 rules 4 and 5 (`END(ServeShutdown)` when the cancel is the terminal event observed); the stage never returns with a session live and the owner stops only after it; a pending guest write is dropped (cancel-safe). Graceful shutdown and the connection tracker do not end an upgraded session (V3), so the supervisor's cancel is the only ender.
- **Operator-observable bound** (DISTILL asserts it; the US-OTT-3 "within the bound"): an open tunnel, mid-transfer, idle or half-closed, ends within **10 s** of a Service stop reaching Terminated. The ending is driven by step 1 above, which precedes `driver.stop`: the conductor observes the lease watch at once and the end is bounded by the 1 s `END` deadline of C3 rule 5 from that observation, so the 10 s bound is met with the whole `driver.stop` duration as margin and never depends on a guest or VMM event.
- **State left behind**: none persisted; the only resources are the node flow slot, quota place, and the connection, released at drop or abort.

### C7. Observable projection for conformance (pinned)

| Modelled variable | Production accessor |
|---|---|
| `adm` (live permits) | `TunnelSupervisor::live_count()` (C5) |
| `dAlloc` (the allocation the session dialled) | `HostSharedGuestNetworkOwner::flow_observation()` (`async fn flow_observation(&self) -> GuestOwnerObservation`, `flow_owner.rs:432`), per-CID `CidObservation.held_flows: u32`. The driver composes one session and no guest-opened flows or datagrams, so a CID's `held_flows` counts only its `Relay` dial/flow entries: `dAlloc` = the model allocation whose lease CID (from `lease_observation()`) has `held_flows > 0`, and 0 when every CID has `held_flows == 0`. No supervisor accessor |
| `ls` (lease state per allocation) | `GuestAddressPool::lease_observation(&self) -> GuestLeaseObservation` (`flow_owner.rs:868`, existing; `GuestLeaseObservation { next_fit, leases: BTreeMap<AllocationId, GuestLeaseView> }`; `GuestLeaseView::Launched { state: Admitted \| Retiring }` or `Reserved`). `Admitted` -> active, `Retiring` -> retiring, absent -> `none`. A released lease is absent from the pool, so the model's `none` and `released` project to one image |
| the allocation-ended fact the conductor samples (DD-10) | not a separate variable: it is `ls != active` for the dialled allocation, read through `lease_observation()` as above. The projection of the cause is `cOut` (`AllocationEnded` iff the lease was non-Active at the conductor's first observation, C3 rule 4); the driver does not read `AllocationLeaseWatch` as an accessor, it observes its effect on the wire. The stop action the driver applies drives the production stop-path order (C6: lease retire, then guest events, then abort and release) through the owner's lease retire and the sim guest's inputs, never by writing `ls` directly |
| `la` (which allocation holds an address) | model-only: the pool never re-leases an address within the bound its cursor allows (V4), so the model's re-lease at the same address has no production image; `NoWrongInstance` is observed through `dAlloc` |
| `slot` (flow slot held for the allocation) | `flow_observation()` -> `GuestOwnerObservation`, per-CID `CidObservation.held_flows` (`flow_owner.rs:432`, `:331-345`, existing); `slot` = the sum of `held_flows` over the leased CIDs |
| `cOut` (END cause or lost), `ph` (refused / established / ended), `cSent`, `cGot`, and every other client-side variable | what the driver's own wire client sent and received over the real connection (user ruling 2026-11-29): the driver plays the operator client, opens the real `GET /v1/workloads/{id}/tunnel` HTTP/1.1 upgrade against the real handler and route, and speaks the pub `tunnel::wire` frame codec. `ph` established = the client got the `101`; refused = a non-101 status; `cOut` = the `END` cause decoded from the frames, or lost when the connection closed with no `END`; `cSent` / `cGot` = the payload bytes the client wrote as `DATA` frames and decoded from `DATA` frames. The client is the environment, not the owner under test. The CLI's own stdio behaviour (`commands::tunnel::tunnel`) is covered by the CLI crate's tests, not the driver. No new production API |
| `gGot`, `gShut`, `evReset` (guest side) | user ruling 2026-11-29: the conformance driver composes the REAL guest-flow owner (`HostSharedGuestNetworkOwner`) over `SimGuestFlowIo`; the sim guest at the `SimGuestFlowIo` seam (its vsock far side) is the authentic arbiter of these driven-port facts (the owner holds none of them). Read with an inline `// conformance-lint: sim-arbiter-ok` marker. Paired Tier-3 scenarios: the same bytes-in/half-close/reset assertions against a real guest process over the real vsock (`cgroup-default` group) in `crates/overdrive-cli/tests/integration/operator_tunnel_session.rs` and `operator_tunnel_teardown.rs` |
| `gRead`, `gProd`, `gEOF`, `gReads`, `rowRun`, `rowAddr` (observation rows), `quotaFull`, `cliStall`, `gone`, `cancelled`, `stageDone`, `sd`, `ownerUp`, `pend`, `srvRecv`, `sq`, `wireS`, `cHC`, `sHC`, `term`, `endSent`, `aborted`, ghosts | model-only: rows and quota fill, client stall and vanish are driver INPUTS (written through the sim store and sim client), not projected; `stageDone` is the return of `TunnelSupervisor::shutdown` plus the owner starting only after it (seeded-sim invariant, not a projection); buffer fill, `term`/`endSent` (seen through `cOut`) and abort ordering are internal |

## Wave: DESIGN / [REF] Reuse Analysis

| Existing asset | Decision | Why / contract shape | Universe + assertion mechanism the crafter uses |
|---|---|---|---|
| `GuestStreamDial` + `HostSharedGuestNetworkOwner::dial` admission | EXTEND: `dial_allocation` shares admission internals; trait untouched | One serialized owner decision, no duplicated quota or slot logic. Shape: bounded-change (declared mutation set: dial table, node slot, quota place) | owner acceptance + existing Quint owner-flow driver; slots released checked via owner flow accessor |
| `DialPurpose::Relay` quota | REUSE | No existing alternative needed (DD-5) | quota-full acceptance reused |
| `GuestStream` / `GuestStreamIo` | EXTEND with `into_split` | A split is the only way to decouple the directions without `&mut` aliasing | three impls + sim, owner conformance; cancel-safety carried |
| leg-S relay (`mtls/inbound.rs`) | REUSE its half-close mapping idea only; NOT its pump shape | Single-task serial writes couple the directions (DD-4); leg-S itself is unchanged and not migrated (no scope added) | n/a |
| `OwnerDial` | EXTEND: also implements `GuestAllocationDial` (`dial_allocation` and `watch_lease`) | One composition-root handle for all consumers. `watch_lease` is a read projection of the existing lease phase plus a wake (bounded-change: no mutation) | unit: unbound -> `NotServing` and a watch that reads ended; owner acceptance: retire flips the watch, idempotent, monotone |
| action-shim stop arms | EXTEND: retire the lease before `driver.stop` (DD-11) | Order change only; `retire_guest_network_lease` and `reclaim_guest_network` exist. Shape: bounded-change (lease phase) | acceptance with a recording driver: retire precedes stop in every arm; seeded sim stop-order invariant |
| `AppState` | EXTEND two fields | Handler reads state like its siblings | fixture default |
| `ControlPlaneError` / `to_response` | EXTEND one variant, exhaustive arm | typed branch preserved (rust.md) | exhaustiveness compile guard + status table test |
| `ServerHandle::shutdown` | EXTEND one stage | Same shape as the gateway stage | seeded sim: sessions drained before owner stops |
| `build_reqwest_client` | EXTEND: sibling builder sharing the TLS identity code | h1-only, no total timeout | CLI unit + conformance |
| `handlers::alloc_status` row read | REUSE the `alloc_status_rows` port, not the handler | Selection needs rows, not the envelope | `select_tunnel_allocation` is pure: proptest over row sets |
| `lifecycle_events` broadcast | NOT used | no need; teardown rides the owner abort | n/a |
| New: frame codec, supervisor, selection fn | NEW | no existing alternative: nothing frames a byte stream today; no tracker exists for upgraded connections | codec: proptest roundtrip + chunking invariance; selection: proptest (determinism, never selects non-Running or other node) |

**Contract shapes (principle 12).** `encode_frame`/`FrameDecoder`, `select_tunnel_allocation`: pure (return-only). `TunnelSupervisor::admit`/`shutdown`: bounded-change (mutates only its session set and cancel token). `tunnel_workload`: effect shell; every decision is in the two pure functions and the owner. The "preview that writes" bug class has no analogue: the route has no dry-run mode.

## Wave: DESIGN / [REF] Technology choices

| Choice | License | Rationale |
|---|---|---|
| HTTP/1.1 `Upgrade` via axum 0.7.9 / axum-server 0.7.3 / hyper 1.9.0 (`hyper::upgrade::on`, already used by `serve_connection_with_upgrades`) | MIT | no new crate |
| reqwest 0.12.28 `Response::upgrade()` with `http1_only()` | MIT/Apache-2.0 | no new crate |
| `bytes::Bytes` in the frame type | MIT | already in the workspace graph (store traits use it) |
| tokio, `tokio_util::sync::CancellationToken`, `TaskTracker` | MIT | existing conventions (rust.md) |
| `hyper-util` as a **dev-dependency** of `overdrive-control-plane` only (user ruling 2026-11-29) | MIT | in-memory HTTP/1.1 upgrade connection for the scripted-guest tests and the conformance driver; not in any production dependency graph |
| No WebSocket, no h2 extended CONNECT | n/a | rejected in ADR-0373 |

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

The feature adds one consumption check (G-1) and **moves one ordering point** (G-2, DD-11): the guest-network lease retirement now precedes `driver.stop` in every stop arm. No state changes meaning and no new state is added.

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| `AllocState::Running` row | `WorkloadLifecycle` / action shim | the allocation was started | its own reconciliation | the tunnel (a Running row is a hint, not a serving promise) |
| Active lease + live control session | guest-flow owner | the VM can be dialled over vsock now | owner admission | allocation `Running`, probes, `Stable` |
| `Stable` (service health) | `ServiceLifecycle` | startup probe passed | probes | the tunnel |
| Tunnel admission | handler (typed pre-checks), owner (authority) | a stream to this allocation's declared port is open | owner `dial_allocation` | any allocation or workload state |
| Lease retirement in the stop path (G-2) | action shim (stop arms) calling the guest-flow owner's retire | from this point the allocation takes no new guest dial and every tunnel for it ends `AllocationEnded` | the stop decision of the reconciler (already taken) | the driver's stop semantics, the terminal row, probes, `Stable`, restart budget |

### Gate G-1 — tunnel admission (consumer check, not a lifecycle gate)

- **Existing evidence**: ADR-0173 decision 3 and 8 (owner admission, `NotServing` before activation); production path `run_server` -> `OwnerDial` -> owner `dial`; `AllocStatusRow` written by the action shim.
- **Owner**: the guest-flow owner decides serving; the handler only classifies.
- **Promise**: a paired guest connection to the allocation's declared port exists.
- **Affected state**: only the tunnel session result.
- **Failure projection**: `Refused`, `TimedOut`/`PairingDeadline`, `Unreachable`, `NotServing`/`NoSession`, `Capacity`, `Quiesced`, cancelled (supervisor closed), disconnected client (dial future dropped; ADR-0173 cancellation releases the slot) map per C2.
- **Explicitly unaffected**: allocation `Running`/`Stable`, probe results, restart budget, mesh flows (except the shared quota place, DD-5).
- **Ordering**: select (rows) -> `admit` -> `dial_allocation` (one 3 s pairing deadline, ADR-0173) -> `101`. No new deadline stacks on the dial.
- **Counterexample**: gating the tunnel on `Stable` would refuse a guest whose sshd is up but whose probe fails; gating `Stable` on tunnel success would make an operator session decide health.
- **Evidence lane**: pure (selection), seeded sim (drain, replaced-instance race), real kernel (V1 duplex, scp).

### Gate G-2 — lease retirement precedes `driver.stop` (moved ordering point, DD-11)

- **Existing evidence**: ADR-0173 (lease phases `Admitted`, `Retiring`, owner admission); the production path `reconciler Stop action -> action_shim StopAllocation -> driver.stop -> retire_guest_network_lease -> teardown -> terminal row` (`action_shim/mod.rs` `:858`-`:872`, `:946`-`:951`, `:1549`-`:1555`, `:2411`-`:2437`, `:3199`-`:3209`); the sibling `reclaim_guest_network` (`:1446`) already retires first.
- **Owner**: the guest-flow owner owns the lease phase; the action shim's stop arm is the only caller that moves it at stop.
- **Promise**: after the retire call returns, the allocation's lease is not Active: no new guest dial is admitted to it (`NotServing`), and every `watch_lease` for it is ended.
- **Affected state**: the lease phase (Active to Retiring) one step earlier than before relative to `driver.stop`; and tunnel dial and session results.
- **Failure projection**: `driver.stop` failing after the retire leaves the lease retired and the instance undialable, with the existing stop-error handling of each arm unchanged (the same exposure `reclaim_guest_network` already has); the retire call itself is the existing one, unchanged.
- **Explicitly unaffected**: `driver.stop` semantics and error handling, the order of teardown, release and the terminal row, allocation `Running`/`Stable` before the stop, probes of other instances, restart budget. Mesh and probe-runner dials to the stopping instance now answer `NotServing` from the retire instead of from the VMM exit; they were being terminated by the stop anyway.
- **Ordering**: retire -> `driver.stop` -> teardown (owner abort, release) -> terminal row. No new deadline: the tunnel's 1 s `END` deadline starts at the conductor's observation of the watch.
- **Counterexample**: retiring after `driver.stop` (or at the terminal row) leaves the lease Active while the guest closes: an idle or half-closed tunnel waits on a stream with no pending call and hangs, and a mid-transfer tunnel sees the vsock reset first and reports `GuestReset` for a stop.
- **Evidence lane**: acceptance with a recording driver (retire before stop in every arm); seeded sim with the owner over `SimGuestFlowIo` (idle, half-closed and mid-transfer tunnels end `AllocationEnded`); real kernel: stop a Service with an idle `ssh` tunnel open.

Boundary scenarios for DISTILL (design.md list): (1) gate available -> 101 and bytes flow; (2) dial refused/timeout -> typed status, no 101; (3) unrelated state: a `Stable`/Failed sibling instance is untouched by a tunnel to another; (4) late success: a dial completing after supervisor close or client drop never yields a session; a stale `Running` row for a retired allocation never opens (race run); (5) disconnect: client vanishes mid-dial releases slot; reconnect is a new session, never resumed; (6) feature unused: no obligation; nothing is activated until the route is called.

## Wave: DESIGN / [REF] Formal protocol model

**Required** (concurrent, ordered, multi-owner teardown: client, session conductor, two pumps, guest-flow owner leases, serve shutdown). The model is `specs/quint/operator-tunnel/` (decisions DD-3, DD-4, DD-6, DD-8, DD-10, DD-11, DD-12): the spec states the decisions as written here; its recorded evidence predates DD-10 to DD-12 and is re-recorded by the modeler (invariants hold, all five hazards violate, 13 named runs pass is the target).

- **Stateful module** `tunnel_session` (declares `step`), abstraction: one tunnel session over a small lease table (2 allocations, 2 addresses, an address may be re-leased after retire), byte counters per direction, per-direction state {Open, HalfClosed}, owner actions {abort, retire, release, re-lease}, `serve` actions {shutdown begin and cancel as one atomic step}, environment faults {guest reset, client vanish}, conductor actions {pump step, observe terminal event or lease-ended fact, send END}. Steps are the production's atomic steps (DD-12): (a) the client-DATA relay is one action, `SrvRelayClientData`: read one client DATA frame and write it to the guest write half to completion (enabled only while the guest window has room and the stream is alive; a write abandoned by a cancel or terminal event is a write that never completed, so no intermediate `pend` state exists and `pend` is removed; replaces `CliSend`'s server-side half, `SrvReadClient`, `SrvWriteGuest`; the client's own send of a frame stays an environment action); (b) `BeginShutdown` is the supervisor's one cancel step: it sets `sd = begun` and `cancelled`, and in the same step drops a dial in flight (`ph == admitted` becomes `refused`, permit released); `DialCancelled` is removed. The Dial-versus-cancel race remains as the two orderings of `Dial` and `BeginShutdown`. (c) The stop path is ordered (C6, DD-11): a `ServiceStop` retire step moves the dialled allocation's lease to retiring first; stop-caused guest events (`GuestClose` or `GuestReset` caused by the stop's SHUTDOWN) are enabled only after it; the owner abort and release follow. Spontaneous guest events (a crash, a clean close) stay enabled with the lease Active. (d) The conductor gains `ObserveLeaseEnded` (enabled with no stream call pending whenever the dialled allocation's lease is not active and `term == none`) and `ObserveTerm`'s cause rule changes to DD-10: any guest-derived terminal cause is overridden by `alloc` when the lease is non-active at the observation; `ok` for cause `alloc` is the lease being non-active, not `aborted`. (e) The conductor's whole terminal turn is one model step (DD-12): when the client is reading and a terminal cause is observable, the session ends in the same step as the triggering action (`GuestClose`, `GuestReset`, `BeginShutdown`, `Retire`, `SrvHalfCloseGuest`, `CliHalfClose`, ...): the cause is recorded by production's biased select order (cancel, lease fact, guest reset, both directions half-closed), queued DATA is flushed, END is written once, and the slot and permit are released. `ObserveTerm`, `ObserveLeaseEnded`, `SendEnd` and `EndDeadline` no longer exist; `ConductorDeadline` models the clock passing the 1 s deadline while the client is stalled (END dropped). Coverage trade-off (README): with a reading client the conductor wins every race against the stop's later guest events, so the window where a guest reset and the lease retire are both ready before the conductor is polled is not a named run; the `firstEvent` hazard and the seeded scripted tests cover it.
- **Invariants** (named after decisions): `NoWrongInstance` (DD-6: a session never reads or writes through a lease of an allocation other than the one selected); `ByteConservation` (DD-3/DD-4: each receiver's bytes are a prefix of the sender's; equal at `END(Completed)`); `NoDataAfterHalfClose`; `EndOnceAndTruthful` (DD-3, DD-10: exactly one `END`, cause = a terminal event that occurred, and `AllocationEnded` iff the dialled allocation's lease was non-active at the conductor's first observation of a non-cancel terminal event; `GuestReset` and `Completed` only with the lease active at that observation; a ghost records the lease state sampled at observation); `CompletedNeedsBoth`; `NoSlotLeak` (an ended session holds no slot; owner abort or drop releases); `ShutdownDrains` (DD-8: the shutdown stage completes only after shutdown began and with no session live, and the owner goes down only after that stage); `DrainProgress` liveness (DD-8: once shutdown begins, live sessions eventually reach 0; each session's end is bounded by construction, C5); `DecoupledProgress` liveness (DD-4: if the guest has data and the client side is reading, guest-to-client progresses even while client-to-guest is blocked).
- **Named runs** (each in `checks.toml`, `backend = "evaluator"`): `bulk_both_ways_completes`, `client_half_close_first`, `guest_half_close_first`, `guest_reset_mid_transfer`, `service_stop_mid_transfer`, `serve_shutdown_mid_transfer`, `replaced_between_select_and_dial`, `early_responder_no_reader`, `capacity_refused_before_101`, `service_stop_idle_session` (DD-10 and DD-11: stop with an idle or half-closed session and no stream call pending; the session ends `AllocationEnded` on the lease fact alone), plus three boundary runs the Lifecycle Gate Ownership scenarios require:
  - `service_stop_mid_transfer` is restated: the stop-caused guest reset arrives first and the end is still `AllocationEnded`; `guest_reset_mid_transfer` stays a spontaneous guest crash with the lease active ending `GuestReset`.
  - `shutdown_cancels_dial_in_flight`: boundary 4 (late success after supervisor close; a request after shutdown began is refused with `Unavailable`, never admitted).
  - `client_vanishes_mid_dial`: boundary 5 (disconnect releases the slot).
  - `serve_shutdown_client_stalled`: the deadline of C3 rule 5 and the `ConnectionLost` outcome.
- **Hazards** (one per decision, `expect = "violation"`): H-DD3 `END(Completed)` after one direction only or before the queued data is flushed; H-DD4 serial coupled relay (one task, inline writes) violates `DecoupledProgress`; H-DD6 dial by address violates `NoWrongInstance` after a re-lease; H-DD8 shutdown that cancels nothing never drains, violating `DrainProgress` (V3: an upgraded session does not end unaided); H-DD10 the cause is taken from the first guest event instead of the owner's lease fact (a stop-caused `GuestReset` ends the session `GuestReset` with the lease non-active), violating `EndOnceAndTruthful`.
- **Assumptions and their discharge**:
  - A-HALFCLOSE (vsock `shutdown_write` reaches the guest; VMM exit resets the host vsock): V1 exercised half-close both ways over a real vsock on 7.0 (all candidates sha256-equal); reset on VMM exit `vsock.c:721-768 @ v7.0`; Tier-3 scenario paired with the sim guest arbiter (C7).
  - A-ABORT (the owner abort wakes only the calls pending on the stream, on both halves; it wakes nothing when no call is pending, and the lease-ended fact `watch_lease` covers that case): acceptance test on the split contract (C4) for pending calls, and a `watch_lease` acceptance test (retire flips the watch with no call pending; already-retired and unbound read ended; monotone).
  - A-STOPORDER (every stop arm retires the lease before `driver.stop`): discharged by the recording-driver acceptance test of G-2 and the seeded-sim stop-order invariant.
  - A-NOAUTOEND (an upgraded session does not end at serve shutdown unaided): proven by V3.
  - A-ADDR (an address can be re-leased): proven reachable by V4 (floor ~49,150 intervening admissions); the model grants it at no cost.
  - A-DIAL (one attempt; a dropped dial releases its slot): ADR-0173 cancellation, owner acceptance.
  - A-CLIENT (the CLI pumps its directions independently): pinned in C1; discharged by the CLI acceptance test with injected stdio that holds stdout unread while stdin is written, and the reverse.
- **Conformance target**: `tunnel_session` is a state machine; the driver lives in the control-plane crate `src/` behind `cfg(all(test, feature = "integration-tests"))` (user ruling 2026-11-29). `overdrive-cli` depends on `overdrive-control-plane`, so the driver does not call `commands::tunnel::tunnel`: it plays the operator client itself, opening the real `GET /v1/workloads/{id}/tunnel` upgrade against the real handler composed with `SimSharedGuestNetworkOwner` and speaking the pub `tunnel::wire` codec. Client-side variables project from what that wire client sent and received; owner-side variables from the owner's pinned accessors; projections per C7.

## Wave: DESIGN / [REF] Validation items

Classification per design.md. **No contract-shaping item is Open: V1-V4 are proven facts, run on kernel `7.0.0-38-generic` (metal host).** Probes live in `spike-scratch/operator-tunnel-<name>/` (own `Cargo.toml`, Rust, no `crates/` edit). Spike results are evidence, not coverage: each property that must keep holding has its test or model check named elsewhere in this delta.

| ID | Status | Proven fact (findings, run id, numbers) | Contract it settles |
|---|---|---|---|
| V1 | **PROVEN** | `spike/findings-duplex.md`, runs `ef391f19767c4855690ded90` (`evidence/full2`) and `bulk3`, repo `1983e5d4d`. Early-responder, 64 MiB reply, 20 s: serial leg-S relay delivered 0 bytes (biased) / 64 KiB (fair select), constant while the client sent; two independent pumps delivered 64 MiB by the first 1 s sample (guest wrote it in 136 ms). Bulk 512 MiB each way, sha256 equal both ways in every candidate (biased serial 2.05-2.13 s, fair serial 1.30 s, two pumps 1.09-1.27 s; n=2). Reduced shape: no `serve`/`deploy`/sshd, loopback TCP client, host-accepted vsock stream (state in decision request) | DD-4 split is necessary (ADR-0375) |
| V2a | **PROVEN** | `spike/findings-upgrade.md`, run `002f546bbe6e963f29995c6c`. A 90 s idle-then-active upgraded stream survives a 30 s reqwest total timeout and no timeout alike; default ALPN negotiates h2 and the upgrade fails `PROTOCOL_ERROR` | client is `http1_only`; server guards HTTP/1.1 + upgrade before dialling (DD-2, ADR-0373) |
| V2b | **PROVEN** | same run. Raw bytes: server `shutdown()` is clean `Ok(0)`; task drop, SIGKILL and process exit are `UnexpectedEof` without `close_notify`; a drop with unread client bytes is `ConnectionReset`. Client half-close works raw | framed `END{cause}` is required; the raw alternative misclassifies (DD-3, ADR-0374) |
| V3 | **PROVEN** | same run. The tracker token drops at the upgrade hand-off (`conn_count` falls), `connections.wait()` returns with a tunnel live; `graceful_shutdown(Some(5s))` did not end the tunnel (alive 25 s, 18 s past the deadline) | supervisor must cancel and wait first (DD-8, ADR-0379) |
| V4 | **Re-lease floor measured; consequence read from source (`guest_network/dial.rs:63`)** | `spike/findings-release.md`, run `52f9d0c1642f12c553526f9d`, HEAD `1983e5d4d`. Re-lease of a released address reachable only after 49,151 further assignments with 16,382 long-lived leases parked (analytic floor 49,149; 65,533 with none parked); a restart takes a new offset. That a by-address dial then reaches the new allocation is read from the owner's lookup, not run | DD-6 severity (defence-in-depth) |

Open (not contract-shaping):

| ID | Class | Probe shape |
|---|---|---|
| V5 | DELIVER | half-close with a guest that exits mid-transfer; guest backlog-full `TimedOut` (1.5 s guest connect timeout) | DELIVER step |
| V6 | EDD capture | `ss -ltn` listener delta (K4) | EDD capture |

Auth refusal behaviour (research V5) is dropped: out of scope by the user's ruling (D5, #81).

## Wave: DESIGN / [REF] Test placement and lanes (for DISTILL)

- Pure: codec roundtrip/chunking proptest, selection proptest: default lane, `#[overdrive_test(host_pure)]`.
- Handler + supervisor + CLI function with injected stdio over `SimSharedGuestNetworkOwner` + a seeded sim: default lane in `overdrive-control-plane`/`overdrive-cli`, no subprocess (cli CLAUDE.md).
- Quint conformance driver: in the control-plane crate under `integration-tests`.
- Real duplex, kernel half-close and `ssh`/`scp`/`herdr` evidence: Tier 3 `cgroup-default` guest group for the in-process composed tunnel; the `ProxyCommand`/`scp`/`herdr --remote` captures are EDD expectations (spawn the built binary; not tests). No `native_launcher`. No mutation gate.

## Wave: DESIGN / [REF] Enforcement tooling

`dst-lint` already scans `core`-class crates (the codec and selection live in `overdrive-control-plane`, not scanned, but are pure and carry no clock). `cargo xtask conformance-lint` covers the Quint driver. The exhaustive `to_response` match is the refusal-table guard. `cargo openapi-check` gates the route doc.

## Wave: DESIGN / [REF] External integrations

No third-party service. Consumers outside the repo: OpenSSH `ssh`/`scp` and `herdr` via `ProxyCommand` (EDD capture, not contract tests). Contract tests recommended for: none; the upgrade token versions the wire (`overdrive-tunnel/1`).

## Wave: DESIGN / [REF] Scope limitations

| Limitation | Pinned at | Issue |
|---|---|---|
| No client-certificate verification; refusal-without-identity not delivered | D5 | #81 (open) |
| Any endpoint-reaching operator can tunnel to any declared listener; no per-service authorization | DD-7 | #269 "Multi-tenancy primitives: project / environment / workspace hierarchy + dial-by-name scoping" (open) |
| Tunnel only to a VM on the node the operator reaches | DISCUSS | #317 "Guest prefix is identical on every node — pin cross-node VM addressing before multi-node" (open) |
| Stdio only, no local-listener mode (`--listen`) for non-ssh clients (DB GUI, `ssh -p`) | DD-1 | #391 "Operator tunnel local-listener mode (overdrive tunnel --listen)" |
| Not a limitation: one tunnel per CLI process and one TLS connection per tunnel; shared relay quota (DD-5); one `AllocationEnded` cause (DD-3) are properties of the mechanism | | none |

## Wave: DESIGN / [REF] Open questions

1. `AppState::new` fixture ripple for the two new fields: default-composition chosen; DELIVER may find call-site fallout.

## Wave: DESIGN / [REF] Handoff

Status: DD-1 to DD-9 approved 2026-11-29; ready for independent DESIGN review, which gates DISTILL and DEVOPS. Platform-architect (DEVOPS): no new infrastructure; no new listener (D4); OpenAPI regenerated; EDD captures need a guest image with sshd (and herdr for K6) on the Metal box. DISTILL: acceptance designer owns scenario bodies per testing.md; boundary scenarios above; Quint driver after the model exists. Slice mapping: slice 01 needs DD-1, DD-2, DD-3, DD-4 (building the walking skeleton on a serial relay and replacing it in slice 02 would be rework), DD-6, DD-7; slice 02 proves DD-4 under bulk/concurrent load (V1 is evidence, not coverage: the early-responder case and bulk sha256 need their own test); slice 03 DD-8; slice 04 the refusal table and selection rules. DD-9: DISTILL covers it with a regression test that drives a retire between resolution and admission through the owner's existing driving ports and fails on today's code; it belongs with the first slice that touches the owner dial, or as a precursor step, and DISTILL/DELIVER place it. DD-10 constructor surface (`AllocationLeaseWatch::{channel, ended_now}`, `AllocationLeaseEnd::end`) is pinned in C4. How the owner learns of `GuestAddressPool::retire` is internal structure, the crafter's choice, and may change the owner's internal constructor. DISTILL adds a test-only scripting API to `SimSharedGuestNetworkOwner` / `SimGuestStreamDial` in `overdrive-sim` (user ruling 2026-11-29) so a seeded default-lane test can drive the server-side tunnel against a scripted guest; production code is unchanged.

---

## Wave: DISTILL / [REF] Status and reconciliation

DISTILL authored 2026-11-29 (Quinn); completed the same day after the user's rulings on the three earlier blockers (conformance driver placement and projection, `NoRunningInstance` carries the workload id, sim scripting API). Reconciliation passed: 0 contradictions across DISCUSS and DESIGN (no DEVOPS wave-decisions). Tests are Rust only (no `.feature`); GIVEN/WHEN/THEN lives in the doc comments. Pending tests keep their full executable body and carry `#[should_panic(expected = "RED scaffold")]`, the project's stable prefix, so the marker does not break on a scaffold message change as DELIVER implements them one at a time; every scaffold panic message starts with `RED scaffold`. The one exception is DD-9, whose expected string is its own assertion message.

## Wave: DISTILL / [REF] Scenario list

Paths: CP = `crates/overdrive-control-plane`, CLI = `crates/overdrive-cli`. Shapes: PF = pure-function, BC = bounded-change, UP = unbounded-preservation.

| Test (file::name) | AC / boundary / Quint run | Tier / placement | Shape | State |
|---|---|---|---|---|
| CP `tests/acceptance/tunnel_wire.rs` (byte layout per kind, bound, empty, unknown kind/cause, truncated END, roundtrip + chunking-invariance proptests) | C3 | 1 / host_pure | PF | pending (encode/push scaffold); `wire_constants_are_the_pinned_contract` passes |
| CP `tests/acceptance/tunnel_select.rs` (eligibility, newest + `AllocationId` tie-break, pin -> `AllocNotRunning`, observed states, order independence) | C5, US-OTT-4, DD-6 | 1 / host_pure | PF | pending (selection scaffold) |
| CP `tests/acceptance/tunnel_refusals.rs` (10 variants: status + `error`, distinct messages, declared ports / observed states named, HTTP response) | C2, K5 | 1 / host_pure | PF | **passes today** |
| CP `tests/acceptance/tunnel_supervisor.rs` (admit/live_count, shutdown waits and closes admission, repeat) | C5, DD-8, boundary 4 | 1 / host_pure | BC | pending (supervisor scaffold) |
| CP `src/guest_network/owner_acceptance/tunnel_dial.rs::{a_dial_of_an_allocations_declared_port_pairs_as_a_relay_dial_on_its_own_lease, an_allocation_with_no_lease_is_not_serving_with_no_state_change, a_lease_that_is_not_yet_active_is_not_serving, a_retired_lease_is_not_serving, an_undeclared_port_is_refused_and_a_sibling_instance_is_untouched, a_retired_allocations_name_never_reaches_the_instance_that_took_its_address, quiescence_and_session_loss_are_answered_in_the_orders_dial_uses, a_dial_over_the_allocations_quota_is_capacity_exactly_as_a_relay_dial_is, a_dial_dropped_before_pairing_releases_its_place}` | C4, DD-6/DD-7, boundary 2/4/5; run `replaced_between_select_and_dial`, `capacity_refused_before_101` | 2 / host_pure (owner over sim seam) | BC | pending (`dial_allocation is not implemented`) |
| CP same file `::{split_halves_carry_their_own_directions_independently, the_read_half_reports_the_guests_end_and_the_write_half_half_closes, an_owner_abort_wakes_both_halves_and_releases_the_slot_at_once, the_slot_is_released_when_the_last_half_drops_not_the_first, splitting_an_already_ended_stream_reports_that_end_on_both_halves}` | C4 split contract, A-ABORT, DD-4 | 2 | BC | pending (`GuestStream::into_split is not implemented`) |
| CP same file `::a_retire_between_resolution_and_admission_never_changes_the_dials_refusal` | **DD-9 regression** | 2 | BC | pending on its own assertion (see DD-9) |
| CP `src/guest_network/owner_acceptance/tunnel_route.rs::{a_request_that_is_not_the_tunnel_upgrade_is_a_validation_refusal_and_dials_nothing, an_unknown_workload_is_not_found_and_lists_the_declared_workloads, a_job_and_an_undeclared_port_are_refused_with_their_own_causes, a_service_with_no_running_instance_is_refused_with_the_states_seen, a_stale_running_row_never_opens_a_tunnel, each_guest_side_failure_is_its_own_refusal_and_leaves_nothing_held, an_exhausted_flow_quota_refuses_the_tunnel_before_any_101, quiescence_and_a_shutting_down_serve_are_unavailable, the_tunnel_dials_the_selected_instance_and_leaves_an_unrelated_one_alone, the_101_is_sent_only_after_the_guest_paired_and_the_session_was_admitted, a_session_whose_upgrade_fails_releases_everything_and_binds_no_listener, shutdown_cancels_a_dial_in_flight_and_releases_its_place, a_client_that_vanishes_mid_dial_releases_the_permit_and_the_slot}` | US-OTT-1/4 refusals, boundary 1-5; runs `capacity_refused_before_101`, `shutdown_cancels_dial_in_flight`, `client_vanishes_mid_dial` | 2 | BC | pending (`operator tunnel route is not implemented`) |
| CLI `tests/acceptance/tunnel_cli_surface.rs` (argv parse, clap exit 2, help states selection rule, C1 stderr text per ending, error texts, pairwise distinct) | C1, K5 | 1 / host_pure | PF | **passes today** (`ended_text` is real) |
| CLI `tests/integration/operator_tunnel_session.rs::{an_operator_reaches_a_vm_service_listener_and_the_node_gains_no_listener (walking skeleton), bulk_transfers_in_both_directions_at_once_are_byte_exact, stdin_end_of_input_half_closes_and_completes_a_guest_side_consumer, a_stdin_that_cannot_drain_does_not_stall_stdout (early responder), a_stdout_that_is_not_read_does_not_stall_stdin, two_concurrent_sessions_to_one_service_do_not_interfere, a_vanished_operator_releases_the_session_and_a_new_tunnel_starts_fresh}` | US-OTT-1/2, D3, D4, A-CLIENT; runs `bulk_both_ways_completes`, `client_half_close_first`, `early_responder_no_reader` | 3 / guest `cgroup-default` (profile `nested`) | UP (skeleton, no-listener) / BC | pending (`operator tunnel client is not implemented`) |
| CLI `tests/integration/operator_tunnel_teardown.rs::{stopping_the_service_..._allocation_ended_cause_within_the_bound, shutting_down_serve_..._serve_shutdown_cause, shutting_down_serve_with_a_stalled_operator_drops_the_connection_and_reports_connection_lost, a_guest_that_closes_first_is_not_reported_as_a_platform_fault, a_guest_kernel_crash_ends_the_tunnel_with_the_guest_reset_cause, nothing_is_left_after_an_ending_and_a_new_tunnel_works_after_restart}` | US-OTT-3, C6 (10 s bound); runs `service_stop_mid_transfer`, `serve_shutdown_mid_transfer`, `serve_shutdown_client_stalled`, `guest_half_close_first`, `guest_reset_mid_transfer` | 3 / guest | BC | pending (same) |
| CLI `tests/integration/operator_tunnel_routing.rs::{a_tunnel_after_a_restart_lands_on_the_new_instance, alloc_pins_one_instance_and_a_replaced_or_unknown_pin_is_refused, an_undeclared_port_is_refused_naming_the_declared_ports_and_nothing_is_dialled, a_stopped_service_is_refused_naming_the_restart_verb, a_running_guest_that_accepts_nothing_is_reported_as_refused_by_the_guest, the_six_failure_classes_print_six_distinct_messages}` | US-OTT-4, K5, K7 | 3 / guest | BC | pending (same) |
| CLI `tests/integration/operator_tunnel_refusals.rs::{an_unknown_service_is_refused_..., a_job_is_refused_because_tunnels_need_a_vm_service, a_service_with_no_running_instance_is_refused_naming_the_restart_verb, a_request_that_is_not_an_http1_upgrade_is_refused_before_selection}` | US-OTT-1/4 | 3 / guest `cgroup-default` (sim dataplane) | BC | pending |

| CP `src/guest_network/owner_acceptance/tunnel_scripted.rs::{bytes_cross_both_ways_the_half_close_is_relayed_and_the_session_completes, an_early_responder_that_never_reads_still_delivers_its_whole_reply, a_guest_reset_flushes_the_queued_reply_then_ends_with_the_guest_reset_cause, the_owner_ending_the_stream_ends_the_session_with_the_allocation_ended_cause, serve_shutdown_ends_a_live_session_with_the_serve_shutdown_cause, an_instance_replaced_between_selection_and_dial_is_refused_not_served, the_tunnels_stage_ends_a_live_session_before_the_owner_tears_its_lease_down}` | server-side tunnel end to end against a scripted guest through the production route (real HTTP/1.1 upgrade over an in-memory connection, pub frame codec); C3 rules 1-5, C5, C6 (the last test: `serve` shutdown ordering, `END(ServeShutdown)` while the lease is still Active, see gap 6); runs `bulk_both_ways_completes`, `client_half_close_first`, `guest_half_close_first`, `early_responder_no_reader`, `guest_reset_mid_transfer`, `service_stop_mid_transfer`, `serve_shutdown_mid_transfer`, `replaced_between_select_and_dial` | 1-2 / host_pure, seeded (3 seeds per test, printed) | BC | pending (`operator tunnel route is not implemented`) |
| SIM `crates/overdrive-sim/src/adapters/guest_stream_dial.rs::{a_scripted_allocation_guest_is_read_and_driven_through_its_handle, a_pending_allocation_dial_is_answered_or_recorded_cancelled}` | the scripting API itself (`script_allocation`, `answer_pending_allocation`, `dials_of_allocation`; `SimSharedGuestNetworkOwner::{with_allocation_dial, allocation_dial}`) | 1 / sim unit | BC | passes today |
| CP `src/guest_network/quint_tunnel_session.rs` (13 `#[quint_test]`, one per named run of `checks.toml`, plus `#[quint_run]`) | Quint conformance of `specs/quint/operator-tunnel/tunnel_session.qnt` (main `tunnel_conf`); every invariant is replayed per step; see "Conformance driver" below | 3 / `integration-tests`, host_pure | BC | 11 runs replay, 2 pending on 03-01, `#[quint_run]` ignored (see "Conformance driver status") |

Counts: 95 tests run on metal in the tunnel filter for control-plane, cli and sim with `integration-tests`, and 29 CLI tests with `integration-tests,kvm-tests`; all pass (pending ones via `should_panic`). The scripted-guest file now has 7 tests. Error/edge share is above 60 %.

## Wave: DISTILL / [REF] WS strategy

Walking skeleton = `an_operator_reaches_a_vm_service_listener_and_the_node_gains_no_listener`: real `run_server` (serve) + deploy of a VM Service with a declared listener + `commands::tunnel::tunnel` with injected stdio + request/response byte round trip against a real guest peer, with the listening-socket set unchanged (D4). Architecture of Reference: driving = `tunnel()` and the route; driven-internal real (owner, observation, intent); driven-external fakes only at port boundaries (sim seam in the default lane). Tests never spawn `overdrive`; `ssh`/`scp`/`herdr` are EDD (E19-E22).

## Wave: DISTILL / [REF] Adapter coverage

| Adapter | Real-I/O scenario | Covered by |
|---|---|---|
| `HostSharedGuestNetworkOwner::dial_allocation` over vsock | YES | CLI guest-lane session/teardown/routing tests; CP owner tests over the sim seam |
| `OwnerDial` bound/unbound | partial | route tests (bound); unbound `NotServing` is a fixture-default, covered through `AppState::new` composition |
| Operator HTTPS + HTTP/1.1 upgrade (axum/hyper, reqwest h1-only) | YES | CLI guest-lane tests (real serve) |
| `SimSharedGuestNetworkOwner` / `SimGuestStreamDial` `dial_allocation` | n/a (sim adapter at the port) | scripting API (sim unit tests) and `tunnel_scripted.rs` |

## Wave: DISTILL / [REF] Scaffolds (production, exact pinned shapes, RED by `panic!("RED scaffold: ...")`)

overdrive-core `guest_transport/dial.rs`: `GuestAllocationDial`, `GuestStream::into_split`, `GuestReadHalf`, `GuestWriteHalf`. `GuestAllocationDial` impls on `HostSharedGuestNetworkOwner`, `OwnerDial`, `SimSharedGuestNetworkOwner`, `SimGuestStreamDial`. Control-plane `src/tunnel/{mod,wire,select,supervisor}.rs` (`TunnelRefusal`, wire codec, `select_tunnel_allocation`, `TunnelSupervisor`, `SessionPermit`; `TunnelSupervisor::new` and `FrameDecoder::new` are real), `ControlPlaneError::Tunnel` with an exhaustive `to_response` arm, `api::TunnelQuery`, `handlers::tunnel_workload`, route `GET /v1/workloads/{id}/tunnel` (+ regenerated `api/openapi.yaml`), `AppState.{guest_alloc_dial,tunnels}`. CLI `Command::Tunnel`, `commands/tunnel.rs` (`TunnelArgs`, `tunnel`, `TunnelCliError`, `ended_text` implemented for real), `CliError::Tunnel`, `ApiClient::open_tunnel`, `TunnelStream`. Not scaffolded (would force edits in every impl, DELIVER): `GuestStreamIo::split` and the two object traits, the `ServerHandle::shutdown` tunnels stage. Test support (DISTILL-owned): the sim scripting API (`SimGuestStreamDial::{script_allocation, answer_pending_allocation, dials_of_allocation}`, `SimDial::allocation`, `SimSharedGuestNetworkOwner::{with_allocation_dial, allocation_dial}`; `dial_allocation` is real in both sim adapters, no production change), the wire client and gated dial in `owner_acceptance/tunnel_harness.rs`, the `hyper-util` dev-dependency of the control-plane crate (in-memory HTTP/1.1 connection), and the `tunnel-peer` guest subcommand in `crates/overdrive-testing/{src/guest_app.rs,bin/guest_peer.rs}`.

Flagged choices: `PortNotDeclared.declared: Vec<ListenPort>`, `NoRunningInstance { workload: WorkloadId, observed: Vec<AllocState> }` (user ruling 2026-11-29; its message names `overdrive workload restart <id>`); `AppState::new_with_workflow_engine` gained a required `Arc<dyn GuestAllocationDial>` (source-scan test forbids post-construction assignment), two `workflow_e2e` tests updated.

## Wave: DISTILL / [REF] Test placement

Pure and owner/route in the control-plane default lane (`tests/acceptance`, source-local `owner_acceptance`), `host_pure`. Serve-booting and real-kernel bodies in `tests/integration` with guest group `cgroup-default`; no `native_launcher`. `cargo xtask placement-lint` passes.

## Wave: DISTILL / [REF] Driving adapter coverage

`overdrive tunnel` (CLI): clap surface (acceptance), the library entry `tunnel()` with injected stdio (guest lane). Route `GET /v1/workloads/{id}/tunnel`: through `tunnel()` and the route tests. Real `ssh`/`scp`/`herdr` ProxyCommand: EDD E19 (shell, listener delta, refusals), E20 (512 MiB x2, half-close, concurrent sessions), E21 (`herdr --remote`, image prerequisite unmet), E22 (stop, serve restart, poweroff, boot_id after restart); all `pending`, not captured.

## Wave: DISTILL / [REF] DD-9 regression test

`owner_acceptance/tunnel_dial.rs::a_retire_between_resolution_and_admission_never_changes_the_dials_refusal`. There is no deterministic seam: `dial` has no `.await` between its two lock acquisitions, so the window is a thread race. The test hammers by-address `dial` from OS threads against an Active lease whose quota is full, while the lease is retired through existing ports. Before the retire every dial is `Capacity`, after it `NotServing`. Only outcomes impossible on the fixed owner count as failures: an admitted flow against the retired lease, or `NoSession` where `NotServing` is the correct verdict. `Capacity`, `NotServing` and the legitimate teardown outcomes (`Quiesced`, `Unreachable`) are tallied and not counted. The race uses 2 to 4 threads and 60 cycles (first-cycle failure on today's owner), well inside the default-lane budget. On today's code it failed in cycle 0 in 6 of 6 metal runs (2-3 `NoSession` each) and is pending on that assertion message. Observable differs from the suggested oracle: today's wrong result is the typed refusal (`NoSession` for `NotServing`), not a flow held on a retired CID.

## Wave: DISTILL / [REF] Red classification

Every pending test is RED with cause MISSING_FUNCTIONALITY: it reaches its first call into a scaffold and panics with the scaffold's message (`RED scaffold: ...`), so no test is broken by import, fixture or setup. Caveat: because the scaffolds panic, the assertions after the first scaffold call are not exercised until DELIVER; the DELIVER crafter activates one test at a time, removes the marker and confirms the semantic RED before changing production code. DD-9 is RED on a real assertion. The 13 conformance runs are RED at their first projection: `adm` reads `TunnelSupervisor::live_count()`, a scaffold, so no handler runs before DELIVER implements the supervisor; the driver compiles and was exercised only up to there (the `Unimplemented action` failure of an unmapped action was found and fixed this way). DELIVER removes the markers when the supervisor, the route and the owner dial land and must then replay the 12 runs and the randomized traces.

## Wave: DISTILL / [REF] Conformance driver

`src/guest_network/quint_tunnel_session.rs` (control-plane crate, `cfg(all(test, feature = "integration-tests"))`, `placement!(host_pure)`), per testing.md § "Quint conformance" and the user's ruling of 2026-11-29. Holds the production owner composition (`HostSharedGuestNetworkOwner` over `SimGuestFlowIo` with its address pool) as the by-allocation dial of the production `AppState`, serves the real route over real HTTP/1.1 (in-memory transport) and plays the operator client with the pub `tunnel::wire` codec. The module doc carries the full action-to-driving-port table and the projection. Checklist: (1) gate is only `integration-tests`; no `cfg(any())`; (2) the driver struct holds the owner composition (`Fixture`); (3) every `step` action is mapped, none is empty, `switch!` has no `_` arm (an unmapped action fails the run: `Unimplemented action`); the server-internal pump and conductor actions map to letting the production runtime run to idle and are compared through the projection; (4) `State` fields: `adm` ← `TunnelSupervisor::live_count()`, `ls` ← `GuestAddressPool::lease_observation()`, `slot`/`dAlloc` ← `flow_observation()` (`CidObservation.held_flows`, summed over the leased CIDs / the allocation whose CID holds one), client variables ← the wire client (`cGot` and `cOut` from frames decoded off the wire; `cSent` counts the frames written and its real check is the guest-side `gGot`); (5) the guest variables read the sim guest's vsock far side, marked `conformance-lint: sim-arbiter-ok`, paired Tier-3 scenario in the guest lane; (6) spec referenced in place; `#[quint_test]` for each of the 12 runs plus `#[quint_run]`; (7) the spec module has a `step` relation; no `quint` CLI is spawned. `cargo xtask conformance-lint` passes. The one test seam is `GatedDial`, a `GuestAllocationDial` decorator in test code that holds a dial at the port boundary so the lease churn the model interleaves between admission and dial can be driven; it installs no production effect.

## Wave: DISTILL / [REF] Blockers and gaps for DESIGN or the user

Earlier blockers 1 (conformance driver), 2 (no default-lane tunnel to a simulated guest) and 3 (`NoRunningInstance` workload id) are resolved by the 2026-11-29 rulings and the work above.

1. **Resolved.** The metal box has space again; the final check, placement-lint, conformance-lint, clippy and both tunnel test runs pass after the last edits.
2. **Resolved by the C7 pin.** The real owner over `SimGuestFlowIo`, with the seam's sim guest as arbiter of `gGot`/`gShut`/`evReset`, is what C7 now pins; `ls` reads `GuestAddressPool::lease_observation()`; `slot` and `dAlloc` read `CidObservation.held_flows`.
3. **`la` is not projected.** The production pool never re-leases an address inside the bound its cursor allows (V4), so the model's re-lease at the same address has no production image; `NoWrongInstance` is observed through `dAlloc`. `none` and `released` are one image (a released lease is absent from the pool).
4. Test-only dev-dependency `hyper-util` for the control-plane crate: approved in DESIGN.
5. Node-slot `Capacity` cell dropped (65,536 slots cannot be filled through ports in the time bound); `LogicalTimestamp` has no pinned total order (selection proptests use a single writer); a pending write on a split half cannot be provoked through the sim (abort test covers pending read plus post-abort writes).
6. Capacity refusal before 101 is not a guest-lane test (4,096-session cohort); `client_vanishes_mid_dial` and `shutdown_cancels_dial_in_flight` are driven at the route level and in the driver, not as a race through production.
7. A node never places two replicas of one Service, so multi-instance selection is proven by the pure proptests and `--alloc` pinning only.
8. `GuestReset` on a guest crash is asserted per C6; it could race `AllocationEnded`, DELIVER confirms.
9. Mandate-12 (Python-pilot step/DSL criteria) and the 15-item AT-completeness audit are not applicable as written to Rust tests; the completeness intent is covered by the scenario table against every AC, boundary scenario and Quint run.
6. **`ServerHandle::shutdown` is not drivable in the default lane.** A `ServerHandle` exists only from `boot_server` (the `integration-tests` composed rig), and no accessor reaches its `AppState`, so the new scripted test drives the stage's own call (`tunnels.shutdown()`) over the production owner and a scripted guest session. That the stage runs ahead of the owner stop inside `ServerHandle::shutdown` is checked by the through-`serve` CLI test `shutting_down_serve_ends_an_open_tunnel_with_the_serve_shutdown_cause`; a default-lane test of the handle itself would need a new test accessor, which is the user's to add.
7. **`AllocState` ordering.** `NoRunningInstance.observed` is ordered by `AllocState` declaration order; `AllocState` gains no `Ord` derive. The selection test asserts that order through a local rank.
8. `ended_text(Completed)` is `unreachable!` (never displayed), so `ended_text` is no longer a `const fn`.

## Wave: DISTILL / [REF] DD-10, DD-11, DD-12 coverage (added 2026-11-30)

Paths: CP = `crates/overdrive-control-plane`, SIM = `crates/overdrive-sim`. Activating step: 03-01 implements DD-10 and DD-11 (the lease watch, the conductor's select and sample, the retire-before-stop order in every stop arm); 05-01 activates the conformance runs. Every pending body is complete and executable; the marker is removed by the activating step.

| Test (file::name) | Covers | Shape | State and red classification |
|---|---|---|---|
| CP `src/guest_network/owner_acceptance/tunnel_lease_watch.rs::{retiring_the_lease_wakes_the_watch_with_no_stream_call_pending, the_watch_stays_ended_through_teardown_and_release, a_lease_already_retired_released_or_never_granted_reads_ended_at_once, an_unbound_or_dropped_owner_dial_reads_ended, a_sibling_allocations_retire_does_not_end_the_watch, a_watch_outlives_the_stream_that_was_dialled_after_it}` | C4 `watch_lease` / `AllocationLeaseWatch` (wake with no call pending, monotone, already-ended / absent / never granted / unbound / dropped, keyed by allocation, outlives the stream); A-LEASEWATCH, G-2 | BC / UP | pending, 03-01. RED `MISSING_FUNCTIONALITY`: first call is the `watch_lease` scaffold (`RED scaffold`) |
| CP `src/action_shim/guest_activation_acceptance.rs::stop_allocation_retires_the_lease_before_the_driver_stops_the_vm` | G-2 / A-STOPORDER / DD-11: at `driver.stop`, lease Retiring and a tunnel dial `NotServing` (production shim, recording driver sampling the pool and the owner's `dial_allocation`) | BC | pending, 03-01. RED semantic: "retire the lease before driver.stop" (lease still Admitted today) |
| same file `::{a_refused_running_row_write_retires_the_lease_before_the_vm_is_stopped, a_failed_mtls_install_retires_the_lease_before_the_vm_is_stopped, a_refused_activation_retires_the_lease_before_the_vm_is_stopped, a_restart_successors_unwind_retires_the_lease_before_the_vm_is_stopped}` | the sibling `driver.stop` arms (audit below) | BC | pending, 03-01. RED semantic, same message |
| same file `::stop_allocation_keeps_the_teardown_release_and_terminal_row_order` | G-2 "otherwise unchanged": row still Running at stop, then lease released, no CID, row Terminated | BC | passes today and after |
| CP `src/guest_network/owner_acceptance/tunnel_scripted.rs::{an_idle_session_ends_allocation_ended_when_its_lease_is_retired, a_retired_lease_ends_the_session_with_no_guest_event_at_all, a_guest_reset_after_the_lease_retired_ends_allocation_ended_not_guest_reset, both_directions_closed_after_the_lease_retired_is_not_completed}` | C3 rule 4 / DD-10; Quint `service_stop_idle_session`, `service_stop_mid_transfer`; within the 1 s end deadline, 3 seeds | BC | pending, 03-01. RED semantic on the test's own assertion (today the conductor reads no lease: no end, `GuestReset`, or `Completed`) |
| same file `::{a_guest_reset_with_the_lease_still_active_stays_guest_reset, a_clean_guest_close_with_the_lease_still_active_stays_completed}` | DD-10 lease fact keyed by allocation: a sibling's retire changes nothing | BC | passes today and after |
| CP `src/guest_network/quint_tunnel_session.rs` | 13 `#[quint_test]` (new: `service_stop_idle_session`) plus `#[quint_run]` | BC | see "Conformance driver status" below |

Test support added (DISTILL-owned): `SimGuestStreamDial::retire_allocation_lease(&AllocationId)` (SIM `adapters/guest_stream_dial.rs`; records the retire and ends any `AllocationLeaseEnd` it handed out, built on the pinned `AllocationLeaseWatch::channel` / `ended_now`), the sim `watch_lease` on `SimGuestStreamDial` and `SimSharedGuestNetworkOwner` (the latter delegates), the recording driver's `StopSample` probe and `refuse_next_write` hook in the action-shim fixture, and `GatedDial::watch_lease` delegating to its inner dial. Until the crafter implements the core constructors, the sim `watch_lease` panics through their `RED scaffold` (it is reached only once the conductor reads a watch); `retire_allocation_lease` alone touches no scaffold.

**Scaffolds added** (exact C4 shapes, each `panic!("RED scaffold: ...")`): `AllocationLeaseWatch { is_ended, ended, ended_now() -> Self, channel() -> (AllocationLeaseEnd, Self) }` (Debug, Clone) and `#[derive(Debug)] AllocationLeaseEnd { end(&self) }` (idempotent, sync; dropping it also ends the watch) in `overdrive-core::guest_transport::dial` (the C4 constructors DESIGN pinned 2026-11-30); `GuestAllocationDial::watch_lease` on the trait and on `HostSharedGuestNetworkOwner`, `OwnerDial`, `SimSharedGuestNetworkOwner`, `SimGuestStreamDial` (the two sim impls are test support, not scaffolds).

**`driver.stop` audit** (`action_shim/mod.rs`): `StopAllocation` (stop then retire: RED), the refused-Running-write arm (stop then retire: RED), `fail_closed_on_mtls_install_with_guest` (RED), `fail_closed_on_guest_network_activation` (RED), `cleanup_restart_successor` (RED); `reclaim_guest_network` and `cleanup_restart_predecessor` already retire first (not tested separately; their order is unchanged by 03-01). The three fail-closed and refused-write arms run before the workload is released to run, so a tunnel can reach them only in a narrow window; they are covered because the design says every stop arm. No seeded `overdrive-sim` stop-order invariant is named by the design (G-2 names acceptance with a recording driver plus the seeded owner-over-`SimGuestFlowIo` tunnel invariant, which the Quint driver replays), so none was added.

### Conformance driver status (measured on metal, after the DD-12 conductor merge in the spec)

Driver changes: `ObserveTerm`, `ObserveLeaseEnded`, `SendEnd` and `EndDeadline` are no longer mapped; `ConductorDeadline` is (enabled only with a stalled client; advances the injected clock past the 1 s END write deadline and runs the runtime); the conductor's end is the trigger handler's runtime turn. `SrvReadGuest`, `SrvFlush`, `SrvSendHalfClose`, `Idle` run the runtime and move only model-only variables. Fidelity fixes found by replay: `init` rebuilds the composition on a used driver (randomized runs replay many traces through one driver); `CliStall` is the operator's, so a connection opened later starts stalled; the response head held on a stalled wire (`WireClient::held_status`) is the server's decision that `refused` and `est` project; the guest's forwarded half-close frame before `END` is skipped.

- **Replay, no marker (11 of 13 named runs):** `bulk_both_ways_completes`, `client_half_close_first`, `guest_half_close_first`, `guest_reset_mid_transfer`, `serve_shutdown_mid_transfer`, `serve_shutdown_client_stalled`, `replaced_between_select_and_dial`, `early_responder_no_reader`, `capacity_refused_before_101`, `client_vanishes_mid_dial`, `shutdown_cancels_dial_in_flight`.
- **Pending on 03-01 with a semantic RED (2):** `service_stop_idle_session` and `service_stop_mid_transfer`, `#[should_panic(expected = "State invariant failed")]`. Both diverge at `Retire`: model `ph ended, slot 0, adm false`; production `ph est, slot 1, adm true` (the conductor reads no lease fact). DD-10 and DD-11.
- **`#[quint_run]` randomized: `#[ignore]`d, cannot be a deterministic RED** (gap 1 below). Measured: seed `0xac0a1514` replays all 100 traces; seed `0x7b64c31b` replays about 80 and then diverges at `Retire` then `DialRefused` (production dials a retired pool lease until the owner's teardown, the G-2 promise 03-01 implements). Traces with an established session and a `Retire` diverge as above.
- No run needs a driver pause seam any more.

## Wave: DISTILL / [REF] Gaps for DESIGN or the user (2026-11-30)

1. **The randomized conformance run is not a deterministic RED.** `quint-connect` reads `QUINT_SEED` at compile time (`option_env!`), so each build draws its own seed, and whether a trace reaches `Retire` (the only divergence left) depends on it: one measured seed passes 100 traces, another diverges. A `should_panic` marker would be flaky and an unmarked run would break the lane, so the run is `#[ignore]`d with its reason. Options for the user: fix `QUINT_SEED` in the lane's environment (a config addition, so the user's to make), or accept the ignore until 03-01, which removes the marker.
2. **No pinned way for the owner to learn the pool's retire.** C6 step 1 is `GuestAddressPool::retire` (the shim's `retire_guest_network_lease`), and G-2's promise is that every watch is ended once that call returns; `HostSharedGuestNetworkOwner` and `GuestAddressPool` are separate objects composed in `AppState`. The tests drive the pool's retire alone and expect the watch to flip; how the owner reads the pool (a pool handle in the owner, or a pool-to-owner notification) is the crafter's, but it changes the owner's constructor, so `Composition` in `owner_acceptance/support.rs` is the crafter's to update with it.
