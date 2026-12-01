# Evolution — An operator reaches a VM Service's declared TCP listener with `overdrive tunnel`

**Feature:** `operator-tcp-tunnel` (GH #381). **Finalized:** 2026-12-01.
**Scope:** the `overdrive tunnel <WORKLOAD> <PORT> [--alloc <ALLOC_ID>]` verb, the `GET /v1/workloads/{id}/tunnel` HTTP/1.1 upgrade route, the length-framed wire after the upgrade, the owned-halves split of `GuestStream`, the owner's dial by allocation and its lease fact, the `TunnelSupervisor` and the serve-shutdown stage, and the stop-order change that retires the guest-network lease before the VM stops. Eighteen implementation steps in five phases.
**Waves run:** DISCUSS (2026-11-29), DESIGN (user approval 2026-11-29 and 2026-11-30), DISTILL (2026-11-30), DELIVER (2026-11-30 to 2026-12-01), then the EDD captures and the documentation on 2026-12-01.
The [feature contract and wave history](../feature/operator-tcp-tunnel/feature-delta.md), [roadmap](../feature/operator-tcp-tunnel/deliver/roadmap.json), [execution log](../feature/operator-tcp-tunnel/deliver/execution-log.json), [slices](../feature/operator-tcp-tunnel/slices/) and [spike findings](../feature/operator-tcp-tunnel/spike/) remain the delivery records. The research is [`operator-tcp-tunnel-comprehensive-research.md`](../research/networking/operator-tcp-tunnel-comprehensive-research.md).

## Summary

An operator can now open a private byte stream from their machine to a declared TCP listener of a running VM Service, carried over the existing operator HTTPS connection to `overdrive serve`. One `ProxyCommand overdrive tunnel herdr-box 22` line in `~/.ssh/config` gives `ssh` a shell, `scp` byte-exact transfers and `herdr --remote` an attach. The verb is stdio only and carries one connection per process. Nothing is bound on the node. The server answers `101` only after the guest dial paired, then both sides exchange `DATA`, `HALF_CLOSE` and `END{cause}` frames, so a Service stop, a replaced instance and a `serve` shutdown each reach the operator as one classified stderr line and a non-zero exit. Before the feature an operator had no way into a VM guest: no `exec`, `attach` or `console` verb, no guest NIC (ADR-0145), and public ingress carried only HTTPS on 443.

## Business context

GH #381 asked for a private, authenticated path to sshd in a VM Service so a herdr dev box can be reached without a public port (the raw-TCP ingress of #338 would expose sshd). It depends on #348 for a disk that survives restarts. The persona is Ana Moreno and the job is J-OPS-007. The outcome KPIs are K1 (one `ProxyCommand` line gives a shell), K2 (512 MiB each way, sha256-equal), K3 (stop and serve shutdown end a tunnel inside the bounds), K4 (no listener delta), K5 (six refusal classes, each its own message), K6 (`herdr --remote` attaches, conditional on an operator image) and K7 (a post-restart tunnel lands on the new instance).

User ruling 2026-11-29: operator client certificates are not verified today (`tls_bootstrap.rs:538`, `with_no_client_auth()`), so the tunnel ships with today's auth posture. The acceptance line "without a valid operator mTLS identity, the tunnel is refused" is not delivered and is tracked on #81.

## Key decisions

DD-1 to DD-9 were approved on 2026-11-29 and DD-10 to DD-12 on 2026-11-30. ADR-0372 to ADR-0379 are in `docs/product/architecture/`.

| ID | ADR | Decision |
|---|---|---|
| DD-1 | 0372 | `overdrive tunnel` is stdio only, one connection per process. A local-listener mode is tracked on #391. |
| DD-2 | 0373 | One HTTP/1.1 Upgrade (`overdrive-tunnel/1`), answered `101` only after the guest dial paired. Every refusal before `101` is a typed `ErrorBody`. The client is `http1_only` because the default ALPN negotiates h2 and the upgrade then fails (spike V2a). |
| DD-3 | 0374 | After `101` the stream carries length-framed `DATA`, `HALF_CLOSE` and `END{cause}`, because raw TLS close behaviour misclassifies endings (V2b). |
| DD-4 | 0375 | `GuestStream` gains an owned-halves split so each direction has its own pump. A serial relay delivered 0 bytes of a 64 MiB early reply (V1). |
| DD-5 | 0376 | The tunnel dials with `DialPurpose::Relay` and shares the 4,096 per-allocation relay quota. |
| DD-6 | 0377 | The tunnel dials an allocation, not an address, through the narrow port `GuestAllocationDial`. The handler selects the newest Running allocation deterministically, and `--alloc` pins one. |
| DD-7 | 0378 | Any declared TCP listener of a VM Service is tunnelable. No spec field is added. |
| DD-8 | 0379 | A `TunnelSupervisor` owns every live session. `ServerHandle::shutdown` cancels it first and waits until none is live. Each session has a 1 s `END` deadline. |
| DD-9 | none | `GuestStreamDial::dial` resolves, checks and admits under one lock acquisition. A user ruling folded this fix into the feature. |
| DD-10 | 0374, 0377 | The `END` cause for an allocation ending comes from the owner's lease fact (`GuestAllocationDial::watch_lease`), not from whichever guest event arrives first. |
| DD-11 | 0379 | Every stop path retires the allocation's guest-network lease before `driver.stop`. A stopping instance refuses new tunnel dials. |
| DD-12 | none | The Quint model merges its steps to production's atomic steps, including the conductor's whole terminal turn. |

Consequences the user accepted: a stop, a replacement, a quiescence and a control-session loss surface as one cause (`AllocationEnded`); a flood of mesh clients can make a tunnel answer `Capacity` and the reverse; declaring port 22 also makes it a Service listener.

### DELIVER-time rulings

- **Owner lease fact and retire-before-stop (DD-10, DD-11).** Step 03-01 first stopped on a design gap (below). The user approved the lease fact and the stop-order change on 2026-11-30, and 03-01 landed in `0a6716624`.
- **Same-step settle model merge (DD-12).** The conformance driver's per-step comparison diverged from a model that split production's atomic steps. The model was merged to production's steps and the driver remapped (`93c5b93fd`).
- **Lingering close.** The session permit is released only after the lingering close, inside the one terminal deadline, so a serve shutdown never returns while a session holds its operator connection and process exit cannot reset away an `END` the operator has not read (`a29343029`, C3 rule 5, ADR-0374).
- **Randomized run capped at 30 samples.** The `#[quint_run]` trace run is bounded to 30 samples to stay inside the lane's time budget (`a29343029`). `quint-connect` reads `QUINT_SEED` at compile time, so the run is not a deterministic RED; this was surfaced as a DISTILL gap and resolved by the cap and a five-seed confirmation in 05-01.

## Work completed

All 18 roadmap steps are `DONE`. The log holds 61 events.

| Phase | Steps | Landed |
|---|---|---|
| 01 Walking skeleton | 01-01..01-10 | Owner dial under one lock; frame encoder and decoder; the stream split; dial by allocation; allocation selection; `TunnelSupervisor`; the tunnel route; the `overdrive tunnel` verb (`ef8838896`) |
| 02 Bulk and concurrent | 02-01, 02-02 | Byte-exact duplex under load, early responder never stalls, independent concurrent sessions, vanished operator releases its session |
| 03 Clean teardown | 03-01, 03-02 | Lease fact and stop order; serve-shutdown tunnels stage (`cc89d9b35`) |
| 04 Right instance and port | 04-01, 04-02 | `--alloc` pin, replaced-between-selection-and-dial refusal, a refusal class per message |
| 05 Conformance and closure | 05-01, 05-02 | Quint driver replays 12 named runs and randomized traces; zero RED scaffolds remain |

Step commits run from `3fb17fc02` (owner dial fix) and `0ee0f5535` (encoder) through `4f67e7541` (closure). Preparatory commits: research and DISCUSS `b7a4823ce`, DESIGN `92d7d89f4`, DISTILL `c63a1c0b7`. Post-step fixes: `2c230087e` (refusals name ports and workloads as the operator types them) and `a874dbfa6` (test support compiles warning-free without `integration-tests`).

The execution log has points the reader should know:

- Steps 01-01, 01-09 and 03-01 each carry an earlier `BLOCKED_BY_DEPENDENCY` event (a 5 minute race test over the 120 s slow-timeout; acceptance-test defects; the C6 premise below) followed by a later GREEN and COMMIT.
- RED is logged `SKIPPED` for 01-06, 01-07, 02-01, 02-02, 04-02, 05-01 and 05-02. Each carries an `APPROVED_SKIP` or `NOT_APPLICABLE` reason: the tests were activated and GREEN in earlier steps, or the step is a confirmation or closure step. For 01-07 the crafter implemented before running the activated tests, and RED for those tests was proven at DISTILL.

## Reviews

An adversarial and a subtractive review ran after each slice. Slice 01 findings landed in `d11a2d987` (a guest-side write failure no longer cancels the downstream pump; operator EOF after `HALF_CLOSE` ends only the upstream direction; pending guest-lane tests key on a named assertion). Slice 03 findings landed in `a29343029` (the lingering close, the bounded randomized run). The documentation and blog post were reviewed by an independent reviewer and approved after two rounds. The review was ephemeral and no separate review artifact file exists, so this paragraph is the verdict record. The E19 to E22 captures each had a different-fox evidence review (see Verification).

## Issues encountered and lessons

- **The stop-order design gap (step 03-01).** DESIGN's C6 premise said the owner's abort precedes the guest's own events on a stop. On a real guest, a guest half-close or reset precedes the owner abort, and the abort is unobservable after a half-close. The probes (`.context/probe1.log`, `probe2.log`) showed a stop could end a session as `GuestReset` or `Completed`. The step stopped, the user approved DD-10 and DD-11, and the design was amended before 03-01 proceeded. Lesson: a cause derived from "which event arrives first" is only as true as the ordering, so take it from the owner's state fact.
- **Model and production fidelity took iterations.** The conformance driver found divergences at `Retire` between the model (`ph ended, slot 0`) and production (`ph est, slot 1`). Replay also found driver fidelity faults: `init` must rebuild the composition on a used driver, `CliStall` belongs to the operator, and the response head held on a stalled wire is the server's decision. DD-12 merged the model to production's atomic steps and the coverage trade-off is stated in the spec README. Lesson: replay is only as honest as the step granularity, and a randomized run needs a seed policy decided up front.
- **A git index commit mistake, fixed before push.** A commit was made with the wrong git index content; it was fixed before it was pushed.
- **Number collisions on rebase.** Main landed `nested-virtualization-for-vm-workloads` with ADR-0364..0371, job J-OPS-006 and E18. The tunnel's ADRs became 0372..0379, its job J-OPS-007 and its expectations E19..E22, with every reference updated and the Quint evidence re-recorded (`da5bb2583`). Lesson: a number minted in a wave artifact before the rebase is provisional.
- **A 1024 MiB guest reset under 512 MiB transfers.** The first E20 attempt failed with "the guest reset the connection" and mismatching digests; the evidence does not establish the cause, and the capture was repeated with a 4096 MiB guest. The failure is kept as evidence and the cause is not claimed.
- **Refusal text leaked internals.** The first product build rendered ports with Debug and the unknown-service refusal leaked the intent key; fixed in `2c230087e`.

## Verification

**Test lanes.** Closure step 05-02 records the tunnel suites, the guest-lane CLI tests, the owner-flows and guest-stream-dial tests, openapi, placement, conformance and dst lints, and workspace clippy green, and zero RED scaffold panics or pending markers remaining. Mutation testing is disabled for this repository (CLAUDE.md), so no mutation gate ran.

**Quint.** `specs/quint/operator-tunnel/` holds the model. The recorded evidence (`evidence/summary.md`, Quint 0.32.0, Apalache 0.56.1, kernel 7.0.0-38) shows 21 of 21 checks matched `expect`: safety, `DecoupledProgress` and `DrainProgress` hold; the five hazards (DD-3, DD-4, DD-6, DD-8, DD-10) each produce a violation; the named runs pass. The conformance driver replays the production owner and route (11 runs unmarked at DISTILL, the two stop runs activated by 03-01) and passes under the default seed and five randomized seeds (05-01). The evidence was recorded at `cc89d9b35` on a dirty worktree; DD-12 and later source changes since then are not re-recorded in that file, which `cargo xtask quint verify-evidence` is the authority on.

**Spikes.** V1 (the split is necessary), V2a and V2b (upgrade over `http1_only`, framed `END`), V3 (shutdown must cancel and wait) and V4 (re-lease floor 49,151 admissions) are proven facts on kernel 7.0.0-38 in `spike/findings-*.md`. V5 and V6 were not contract-shaping and were closed by DELIVER tests and the E19 capture.

**EDD captures** (native metal, kernel 7.0.0-38, source `22d9a8f52`, an sshd guest image built by `verification/harness/ssh-guest-image/prepare.sh` because the image factory #259 does not exist). Each had a different-fox review on 2026-12-01. No capture is claimed beyond its verdict.

| ID | Verdict | Held | Gap |
|---|---|---|---|
| [E19](../../verification/expectations/E19-operator-ssh-shell-through-tunnel-and-refusals/README.md) | `partial` | Shell, banner, `uname -r`; identical `ss -ltn` before, during and after; five refusals with five distinct stderr texts; stdout carries nothing on a refusal | The tunnel exited 129 after `exit` (OpenSSH hangs up its ProxyCommand); exit 0 appears only in a separate no-HUP run. "Stdin EOF alone does not end a live tunnel" and "no retained record" were not captured. |
| [E20](../../verification/expectations/E20-operator-tunnel-bulk-transfer-and-concurrent-sessions/README.md) | `partial` | 512 MiB `scp` each way overlapping 7.67 s, sha256 equal both ways; stdin pipe half-close, rc 0, sha256 equal | Concurrent sessions held weakly: only about one ping is provably inside the second session's window because of guest-clock skew. |
| [E21](../../verification/expectations/E21-operator-tunnel-remote-dev-tool-attach/README.md) | `satisfied` | `herdr --remote` attached through the tunnel and ran a command in the guest; `ss -ltn` byte-identical | None against the claim. Limits: the multi-line command was partly swallowed by herdr's first-run dialog. |
| [E22](../../verification/expectations/E22-operator-tunnel-teardown-and-replacement-instance/README.md) | `partial` | Stop gives the `AllocationEnded` line; `serve` restart gives the `ServeShutdown` line with nothing left; a restart lands on a new instance (`boot_id` differs) and the old allocation is refused naming `workload describe` | A guest-initiated clean close was not demonstrated. As authored it was mis-specified against the design: with the lease Active a VM reset is `GuestReset`, and only a guest-first clean close is `Completed`. `poweroff -f` gave "the guest reset the connection", which is design-correct. The post-restart `ss -ltn` baseline predates `serve`, so it was not compared to a pre-start baseline. |

E19, E20 and E22 are not stabilized as tests by this finalization; the clean-close case is held by the model and the acceptance tests, not by a capture.

## Documentation and blog

- How-to: `website/content/docs/how-to/tunnel-into-a-vm-service.mdx` (nav entry in `website/content/docs/how-to/meta.json`).
- Reference: the `overdrive tunnel` section of `website/content/docs/reference/cli.mdx`.
- Blog: `website/content/blog/a-private-tcp-tunnel-into-a-vm-service.mdx`.
- Commit: `54b121bb0`.
- Validation: `typecheck`, `lint`, `build` and `assert:one-index` pass. `test:blog` fails on a docs-search top-hit ranking assertion that reproduces without these changes and is unrelated to this feature (the same failure was recorded by the previous finalization).
- Reviewer verdict: approved after two rounds, as under "Reviews".

## Issues to close

- **GH #381.** `gh issue view 381 --repo overdrive-sh/overdrive --comments` shows the issue open with no comments. Against its acceptance list:
  - Deploy an sshd VM Service with `serve` and `deploy`: delivered (E19, E21).
  - `ssh` shell: delivered (E19, with the exit-status gap). `scp` byte-exact: delivered (E20 claim 1, 2). `herdr --remote` attaches: delivered (E21, `satisfied`).
  - Driven only through `serve`, `deploy` and the CLI; no public listener: delivered (E19 `ss -ltn` identical, E21).
  - Stopping the Service or restarting `serve` ends the tunnel with a clear error and leaves no state: delivered (E22 sub-claims 1 and 2).
  - **"Without a valid operator mTLS identity, the tunnel is refused": NOT delivered.** The user ruled on 2026-11-29 that it is a tracked limitation on #81.
  The feature therefore covers every acceptance criterion except the mTLS-identity refusal. Under `.claude/rules/finalize.md` an issue the feature only partly resolves is not closed: the user decides between commenting what was delivered and what remains (leaving #381 open), or closing it with a comment that names #81 for the undelivered line. No issue was closed or changed by this finalization.

## Remaining limitations

Each is recorded in the feature delta with its issue.

| Limitation | Issue |
|---|---|
| Client certificates are not verified; refusal without an operator identity is not delivered | #81 (open) |
| Any operator who can reach the endpoint can tunnel to any declared listener | #269 (open) |
| A tunnel reaches only a VM on the node the operator reaches | #317 (open) |
| Stdio only, no `--listen` local-listener mode | #391 (open) |

Mechanism properties, not limitations: one tunnel per process, the shared relay quota, and one `AllocationEnded` cause for stop, replacement, quiescence and control-session loss. Public exposure (#338) and private network access (#296, #77) are out of scope. The E21 image is operator-supplied until #259 lands.

## Permanent artifacts (Phase B)

Nothing was copied. The destination map's sources do not exist for this feature, and the repository keeps its design artifacts in permanent homes already:

- ADRs 0372 to 0379 are in `docs/product/architecture/` already (not duplicated into `docs/adrs/`).
- The journey is `docs/product/journeys/tunnel-into-a-vm-service.yaml` (no `discuss/journey-*.yaml` exists).
- No `design/architecture-design.md`, `component-boundaries.md`, `technology-stack.md`, `data-models.md` or `distill/walking-skeleton.md` exists: the design lives in `feature-delta.md`.
- Research: `docs/research/networking/operator-tcp-tunnel-comprehensive-research.md` (already permanent).
- Quint model: `specs/quint/operator-tunnel/`. Verification: `verification/expectations/E19..E22`. Spike probes: `spike-scratch/operator-tunnel-*`, kept until the implementation supersedes them.
- Code: `crates/overdrive-control-plane/src/tunnel/`, the guest-network owner, `crates/overdrive-core/src/guest_transport/dial.rs`, `crates/overdrive-cli/src/commands/tunnel.rs`.

Retained only in delivery history (not copied): `deliver/execution-log.json`, `deliver/roadmap.json`, `slices/*`, `spike/findings-*.md`, `README.md`, `feature-delta.md`.

## Finalization

- **Issues closed:** #381, closed 2026-12-01 with a comment linking this record and naming #81 for the undelivered operator-identity refusal (user ruling).
- **Metal cleanup:** done 2026-12-01. The E19–E22 evidence and the Quint evidence were pulled and committed first. The workspace's remote checkout on the metal box (`overdrive-worktrees/bf530aa8…`, bound to this worktree, 182 GB incl. its `target/` build cache and scratch) was removed with no process of it running. Box root disk: 677 GB used / 127 GB free before, 496 GB used / 308 GB free after.
- **Website validation and documentation review:** as under "Documentation and blog" and "Reviews".
- **Session files removed:** none to remove. `deliver/.develop-progress.json` and `.nwave/des/deliver-session.json` were already absent; `.nwave/des/commit.lock` and `.nwave/des/logs` are shared DES state, not this feature's session, and stay.
