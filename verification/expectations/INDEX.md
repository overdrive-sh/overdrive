# Expectations — master status table

Surfaces: **O** operator CLI · **R** reconciler/convergence · **D** dataplane/kernel · **E** end-to-end · **X** build/supply-chain.
Status: `pending | satisfied | partial | broken | unanchored-claim | out-of-scope` (see `../README.md`).

| ID | Surface | Expectation | KPI | Anchors | Status |
|---|---|---|---|---|---|
| [O01](O01-kind-rejection-guidance/) | O | Job/Schedule + probe rejected with actionable guidance | K5 | S-SHCP-PARSE-05/06, CLI-12..14 | `pending` |
| [O02](O02-alloc-status-probes-section/) | O | `workload describe` renders a Probes section for a Service | K4 | S-SHCP-CLI-01..06 | `pending` |
| [E01](E01-coinflip-service-honest-early-exit/) | E | coinflip-as-Service honest EarlyExit, never `(took live)` | K1 | S-SHCP-RECON-04, INT-CLI-01, CLI-07..11 | `pending` |
| [O03](O03-deploy-udp-service-accepted-udp-intent/) | O | `overdrive deploy <udp-spec>` accepted; intent carries `Proto::Udp` | K1 | S-04-A, roadmap 01-05, ADR-0060, ADR-0061, US-04 | `satisfied` |
| [E02](E02-udp-service-reverse-path-vip-sourced/) | E | deployed UDP service's reply sourced from VIP, not backend IP | K1 | S-04-A, K1, roadmap 01-03, ADR-0060, ADR-0061, US-04 | `pending` (remote-path) |
| [E03](E03-ca-full-chain-verifies/) | E | full Root → Intermediate → SVID chain verifies under `openssl verify` | K1 | S-04-07, ADR-0063 D1, built-in-ca K1 | `pending` |
| [E04](E04-workload-reachable-at-canonical-address-mtls/) | E | a mesh workload is reachable at its canonical `workload_addr:service_port` over mTLS, end to end | K1 | S-WS, roadmap 03-02, GH #241, canonical-address design + ADR | `pending` |
| [E05](E05-dial-by-name-ping-pong-mtls/) | E | two services dial each other by name; counters advance on a ~10s cadence; each hop is mTLS'd | K-DBN-3 | S-DBN-PINGPONG, roadmap 03-02, ADR-0072 REV-2, GH #243, slice-02 | `pending` |
| [O04](O04-ca-refuse-to-start-actionable-error/) | O | control plane refuses to start on root-key decrypt failure with an actionable, cause-distinct error (no silent re-mint) | K3 | S-02-06/07, ADR-0063 D3/Earned-Trust, journey error_paths step 1 | `pending` |
| [O05](O05-ca-issued-certificates-audit-row/) | O | every issuance observable as an `issued_certificates` audit row via `workload describe`; no silent issuance | K1 | S-05-03/04, ADR-0063 D6, journey step 4 | `pending` |
| [D01](D01-ca-root-key-never-plaintext-at-rest/) | D | root CA private key never plaintext at rest (byte-scan IntentStore) | K3 | S-02-02, ADR-0063 D2/D4, built-in-ca K3 | `pending` |
| [O07](O07-liveness-probe-drives-restart/) | O | a declared liveness probe reaches the reconciler's restart decision | K1 | ADR-0080 D1/D2 + "A third instance", ADR-0055, ADR-0057 §132-134 | `pending` (captured; sub-claim 4 refuted) |
| [O08](O08-workload-resources-human-readable-refusal-and-describe/) | O | a mistyped workload size is refused in words that name the remedy, and `workload describe` reads the declared size back in canonical units | K-size (feature delta) | AC-1.3/1.5, AC-2.3/2.8, D-3/D-4, DD-7, ADR-0339, ADR-0343 | `satisfied` |
| [O09](O09-allocation-ids-are-opaque-and-the-newest-allocation-is-current/) | O | allocation ids are opaque and fixed-length, and `workload describe` presents the newest allocation as current | none | feature-delta random-allocation-identity 1/3.5/3.6, ADR-0411, ADR-0413 | `satisfied` |
| [O10](O10-superseded-allocations-are-retired-and-deletion-leaves-no-rows/) | O | superseded allocations are gone from `workload describe`, the Job Attempt column counts by ordinal, retired SVID failures stay counted in one line, and a delete completes only once no allocation row remains | none | feature-delta terminal-alloc-retirement sections 3.1b, 3.7 and 5, ADR-0415, ADR-0417, ADR-0419, ADR-0447, ADR-0449, GH #320 | `pending` |
| [E06](E06-vm-job-deploy-reaches-running/) | E | a `[job]` + `[vm]` deploy reaches Running through the production `VmDriver` path | K4 | S-VM-39, roadmap 03-04, K4, DWD-24, ADR-0083, ADR-0082 | `satisfied` |
| [E07](E07-vm-job-calls-exec-service/) | E | one VM Job calls one VM Service and receives the expected reply through the built default-feature product | Q9 | S-GTI-01, DESIGN Q9, ADR-0088, ADR-0089 | `pending` |
| [E08](E08-vm-service-guest-health/) | E | a VM Service reaches Stable from guest HTTP/TCP results and serves its exact reply to a VM client Job through the built product | K1/K2 | S-SVM-01, US-SVM-1/2, ADR-0090/0091, GH #257 | `satisfied` — [independent audit](../../docs/feature/service-kind-vm-workloads/deliver/review-e08-evidence.md) |
| [E09](E09-vm-service-tcp-truthfulness-100/) | E | 100 paired VM TCP success/failure journeys are truthful to VM peer Jobs | K1 | S-SVM-25, US-SVM-1, ADR-0090, GH #257 | `pending` |
| [E09-v2](E09-v2-vm-service-tcp-truthfulness-20/) | E | 20 paired VM TCP journeys at concurrency 10 cycle through one persistent control-plane process with bounded overlap and scoped cleanup | K1 | S-SVM-25, US-SVM-1, ADR-0090/0083, GH #257/283, S-VLL-12 | `satisfied` — [step 01-03 different-fox audit](../../docs/feature/vm-lifecycle-latency/deliver/review-01-03-evidence.md) approved the 20/20 point-in-time capture |
| [E10](E10-vm-service-http-cross-driver-status/) | E | historical pre-cut Exec/VM comparison expectation | K2 | S-SVM-26, US-SVM-2, ADR-0032/0059/0078/0090/0093/0099/0100, GH #257 | `out-of-scope — pre-cut cross-driver artifact; historical evidence retained` |
| [E11](E11-vm-service-readiness-traffic-recovery/) | E | readiness withdraws and restores VM peer-Job Service traffic within interval + timeout | K3 | S-SVM-27A/B/C, US-SVM-3, GH #257 | `satisfied` — [independent audit](../../docs/feature/service-kind-vm-workloads/deliver/review-e11-evidence.md) |
| [E12](E12-vm-service-liveness-restart-describe/) | E | VM liveness failure invokes the existing restart policy visibly through describe | — | S-SVM-28, US-SVM-3, GH #257 | `satisfied` — [independent audit](../../docs/feature/service-kind-vm-workloads/deliver/review-e12-evidence.md) |
| [E13](E13-vm-service-inferred-tcp-startup/) | E | zero declared probes retain inferred guest-targeted TCP behavior observed by complementary VM client Jobs | — | S-SVM-29, US-SVM-1, ADR-0058/0090, GH #257 | `satisfied` |
| [E14](E14-vm-service-post-greenfield-cut/) | E | post-cut checked-in healthy VM Service reaches Stable and its VM client receives the exact guest reply through the Service frontend with owned cleanup | K1/K2 | S-SVM-01, US-SVM-1/2, remove-legacy-exec-workload-driver feature-delta post-cut event, roadmap 03-01 | `satisfied` — [E14 different-fox review](../../docs/feature/remove-legacy-exec-workload-driver/deliver/review-03-01.md) |
| [E15](E15-public-ingress-operator-journey/) | E | an operator-supplied public hostname, chain and key serve a VM Service's streamed response to an external TLS 1.3 client through the gateway with kernel TLS armed on both legs | — | S-PIG-01 / AT-PIG-E2E-1, OUT-PIG-PUBLIC-REQUEST, ADR-0244, ADR-0239 | `pending` |
| [E16](E16-node-local-volume-survives-restart-and-reboot/) | E | a VM workload's node-local volume keeps its data through a node reboot; `describe` shows the volume and a typed reason when the pool is too small | — | VD-2 (ADR-0311), VD-8 (ADR-0317), VD-9 (ADR-0318), GH #348 | `pending` (claim authored; reboot needs the host owner's authorisation) |
| [E17](E17-vm-guest-resolves-public-names-through-its-default-resolver/) | E | a VM guest resolves the dev box's real public names through its default resolver and connects, and a nonexistent name fails with a definite "Name does not resolve" in well under the guest resolver timeout | K-GPD-1, K-GPD-2 | AC-1, AC-3, AC-4, V-4 (guest-public-dns-resolution), GH #382 | `satisfied` (2026-11-28, d83f7d571, independent review) |
| [E18](E18-opted-in-vm-guest-creates-a-vm-and-a-plain-guest-has-no-virtualization/) | E | an opted-in VM's guest creates a VM (`/dev/kvm` passes the API and create-VM probe, `svm` present) and a plain VM's guest on the same node has no `vmx`/`svm` and no working `/dev/kvm` | — | AC-4, AC-5, P-5 (nested-virtualization-for-vm-workloads), GH #347 | `satisfied` (2026-11-30, 815cb678, independent review) |
| [E19](E19-operator-ssh-shell-through-tunnel-and-refusals/) | E | OpenSSH reaches a shell in a VM Service through `ProxyCommand overdrive tunnel`, creating no listener, and every refusal names its cause | K1/K4/K5 | operator-tcp-tunnel US-OTT-1, US-OTT-4, ADR-0372/0365/0370 | `partial` (not demonstrated as authored: tunnel exit 0 after shell `exit`; stdin-EOF-alone and no-retained-record edge cases) |
| [E20](E20-operator-tunnel-bulk-transfer-and-concurrent-sessions/) | E | two 512 MiB files move opposite ways at once byte-exactly, stdin EOF completes a remote command, two sessions coexist | K2 | operator-tcp-tunnel US-OTT-2, ADR-0374/0367 | `partial` (claim 3 concurrent sessions held weakly) |
| [E21](E21-operator-tunnel-remote-dev-tool-attach/) | E | `herdr --remote herdr-box` attaches through the tunnel (needs an image with herdr and sshd) | K6 | operator-tcp-tunnel US-OTT-2, D10, ADR-0372 | `satisfied` |
| [E22](E22-operator-tunnel-teardown-and-replacement-instance/) | E | an open tunnel ends with a classified cause and nothing left behind; a tunnel after restart lands on the new instance | K3/K5/K7 | operator-tcp-tunnel US-OTT-3, US-OTT-4, ADR-0377/0371 | `partial` (sub-claim 3 guest-initiated clean close not demonstrated) |
| [E23](E23-operator-deletes-a-workload-and-nothing-it-owned-stays-on-the-node/) | E | `overdrive workload delete` retires a Job, a Service (observed SERVICE_MAP/REVERSE_NAT_MAP/BACKEND_MAP entries gone, VIP returned) and a workload with a volume (`--volumes`; the head completes after one `serve` restart), and leaves a neighbouring workload untouched | K1, K2 | workload-deletion US-WD-1b..6, DD-6/7/9, DoD 3 (user ruling 2) | `satisfied` (narrowed: observed surfaces only; restart claim = head completes after one restart, erase resumption seen in attempt 3 only; see README "Known gap and what is not claimed" and F-1/F-2) |
| [E24](E24-gateway-refusal-event-is-visible-at-default-verbosity/) | O | when the gateway refuses a hostname because another workload answers at its address, `overdrive serve` prints one event at its default verbosity naming Route, expected Service and selected workload, with no request content | K3 | gateway-upstream-identity-pinning US-GUIP-2, Q2, DDD-8, C-4, ADR-0410 | `partially-satisfied` (event name not printed by the default formatter) |
| [E25](E25-refused-delete-of-a-routed-service-names-the-withdraw-command/) | E | `overdrive workload delete` of a Service a public Route names is refused with the exact `overdrive route withdraw <id>` command; the withdraw prints `Route '<id>' withdrawn.` and the `Endpoint:` line; the same delete then succeeds; a second withdraw says `was already withdrawn` | none (feature outcome KPIs) | refuse-delete-of-a-routed-service US-RDR-2 AC2.1/AC2.2, US-RDR-1 AC1.1/AC1.2, DDD-4, DDD-5 | `satisfied` (SHA `47fb773e`, native metal) |

## Feature coverage

- **service-health-check-probes** — O01, O02, E01 (operator + e2e surfaces).
  The in-process behaviour is covered by the four test tiers; these capture
  the operator-observable and qualitative slice those tiers under-serve.
- **udp-service-support** — O03 (deploy-accepted + udp-intent), E02 (the K1
  reverse-path-VIP-source proof). The in-process logic and the Tier-3 wire
  path are covered by the test tiers (notably the passing
  `reverse_nat_udp_e2e.rs`); these capture the operator-observable deploy
  half and the qualitative end-to-end #163-guard slice those tiers
  under-serve. E02 is the design-time `why` for the
  `reverse_nat_udp_e2e.rs` regression alarm (Stabilize doctrine).
- **built-in-ca** (GH #28) — E03 (full chain verifies under `openssl verify`,
  the walking-skeleton K1 proof), O04 (refuse-to-start on root-key decrypt
  failure with an actionable, cause-distinct error — K3 guardrail / Earned
  Trust), O05 (issuance observable as an `issued_certificates` audit row; no
  silent issuance), D01 (root key never plaintext at rest — K3 byte-scan). The
  in-process logic (CertSpec single-URI-SAN policy, SimCa DST determinism,
  AEAD envelope roundtrip, the `Ca` trait host/sim equivalence) is covered by
  the gated `integration-tests` Rust tiers (`ca_cert_spec_policy.rs`,
  `sim_ca_deterministic.rs`, `rcgen_ca_*.rs`, `ca_equivalence.rs`,
  `ca_boot_and_audit.rs`, `schema_evolution/{root_ca_key,issued_certificate_row}.rs`);
  these four expectations capture the operator/reviewer-observable slice those
  tiers under-serve. All `pending` **by design**: the CA is library-complete and
  proven by the gated tiers, but is intentionally not wired into the operator
  binary this phase (D-CA-4). Unblocked by **#215** (boot-side: wire `boot_ca`
  into `overdrive serve` → D01/O04) + **#35** (consumer-side: SVID issuance on
  alloc-start → E03/O05). Executed at SHA `2f4eccd4`; see
  `docs/evolution/2026-06-06-built-in-ca.md`.
- **canonical-workload-address-inbound-tproxy** (GH #241) — E04 (a mesh
  workload reachable at its canonical `workload_addr:service_port` over mTLS,
  end to end, the K1 round-trip proof). The in-process round-trip through the
  PRODUCTION-installed inbound nft-TPROXY rule is covered by the Tier-3 keystone
  `crates/overdrive-control-plane/tests/integration/canonical_address_inbound_walking_skeleton.rs`
  (with a test PKI seam); E04 captures the black-box operator-observable slice
  that tier under-serves. `pending` **by design**: the black-box mesh-mTLS
  E-surface capture needs a converged full-system two-workload deploy with the
  PRODUCTION workload-identity CA proven black-box, provided by **#227** (the
  disposable full-system Lima VM EDD harness) on **#75** (the Image Factory OS
  image). Neither has landed, so E04 cannot be captured against the built binary
  yet.
- **dial-by-name-responder** (GH #243, ADR-0072 REV-2) — E05 (two services dial
  each other by name; both counters advance on a ~10s cadence over a 60s window;
  each hop intercepted + mTLS'd — the operator-runnable bidirectional proof,
  K-DBN-3). The in-process dial-by-name loop is covered by the Tier-3 modules
  `crates/overdrive-control-plane/tests/integration/dns_responder_walking_skeleton.rs`
  (single-direction, GREEN) and `dns_responder_ping_pong.rs` (the bidirectional
  RED scaffold, with a test PKI seam); E05 captures the black-box
  operator-observable slice those tiers under-serve. `pending` **by design**: the
  black-box bidirectional mesh-mTLS E-surface capture needs a converged
  full-system two-workload deploy with the PRODUCTION workload-identity CA proven
  black-box, provided by **#227** (the disposable full-system Lima VM EDD
  harness) on **#75** (the Image Factory OS image) — the SAME precondition as
  E04. The example specs `examples/dial-by-name-responder/{a,b}.toml` + a real
  on-disk staged Rust ping-pong bin are READY for the capture; neither harness
  has landed, so E05 cannot be captured against the built binary yet.

- **probe-idx-per-role / ADR-0080 Stage 1** — O07 (a declared liveness probe
  reaches the reconciler's restart decision, observed black-box through
  `overdrive deploy` + `overdrive workload describe`). The three fixtures
  `examples/liveness-{absent,fails,holds}-service.toml` differ from each other by
  ONE input each, so the diff is attributable: no liveness probe → not
  restarted; a declared failing one → restarted. That is ADR-0080 § D1 seen from
  outside the binary, and it is the surface the in-process tiers structurally
  could not cover — the readiness/liveness acceptance suites hand-build a
  `ServiceAllocFact` the production hydrate cannot produce (ADR-0080 § "Why
  nothing caught it"). Status `pending` **by design**: evidence IS captured
  (`executed_in_lima: true`, SHA `86d6331b`), but sub-claims 1–3 pass while
  sub-claim 4 is **refuted** — a Service whose liveness probe targets its own
  demonstrably-serving listener is restarted too, because TCP probes are issued
  from the control plane's network namespace and the workload's socket lives in
  the allocation's own `ovd-ns-NNNN`. That reachability gap **predates ADR-0080**
  and Stage 1 did not cause it; Stage 1 is what makes it operator-visible. The
  verdict is left to a different-fox adversarial audit rather than self-stamped,
  and `partial`/`broken` are not claimed because the legend requires a linked
  issue and issue creation needs explicit user approval (CLAUDE.md § "Deferrals
  require GitHub issues"). O07 deliberately does NOT claim ADR-0080 § D4
  (`Stable` stops only the startup role): no allocation reaches `Stable` here,
  since the startup probe is unreachable for the same reason.

- **microvm-driver-cloud-hypervisor** (GH #42) — E06 (a `[job]` + `[vm]` deploy
  reaches Running through the production `VmDriver` path — S-VM-39 seen from
  outside the binary). This is the catalogue's **K4 instrument**, assigned by
  name in `feature-delta.md:2427`: *"A real `overdrive serve` + `overdrive
  deploy` in the verification catalogue — `verification/harness/run-expectation.sh`
  — Per slice"*. K4 is the feature's binary pass/fail bar, and the surface no
  in-process tier can cover: the Tier-3 witness
  `job_plus_vm_spec_is_accepted_and_its_allocation_reaches_running`
  (`crates/overdrive-cli/tests/integration/vm_boot_failure_vocabulary.rs`,
  step 03-04 / `4243e849`) does boot a real guest and reach Running, but it
  reaches the composition root through the `integration-tests`-gated helper
  `run_with_dataplane_and_vm_artifacts` — so by construction it cannot answer
  whether an *operator* can get there.

  **First expectation in this catalogue whose execution substrate is NOT
  Lima.** Its checked-in `execution-substrate` declares `native-metal`. It
  boots a real Cloud Hypervisor guest, which needs x86_64 + nested
  KVM; Lima on Apple Silicon has neither, so the runner uses `cargo xtask metal
  run --` against `$OVERDRIVE_METAL_TARGET` (`.claude/rules/testing.md` §
  "bare-metal KVM box"). Consequence, stated rather than hidden:
  Historical pinned manifests predate substrate declarations and therefore
  retain their old `executed_in_lima: true` value. Fresh captures record
  `execution_substrate: native-metal` and `executed_in_lima: false`; the
  historical `evidence/execution_substrate.txt` remains the accurate record
  for the already-reviewed capture.

  Status `satisfied` — capture SHA `fff9fe16`, `runner_exit_code: 0`, all four
  sub-claims pass and a different-fox adversarial audit (2026-08-19, reading
  only the `evidence/`) confirmed it. A `[job]` + `[vm]` deploy is accepted
  (`Accepted.`, exit 0), the allocation reaches `Running` within ~2s, a real
  `cloud-hypervisor` guest is spawned (`new_hypervisors=1 / new_run_dirs=1 /
  new_scopes=1`), and teardown leaks nothing. **K4 now reads MET** on the
  shipped binary's own argv. The road there is the K4 story, worth keeping:

  - SHA `655ac964` — **refuted**. The allocation sat at `Failed` for the full
    90s ceiling — *"driver internal error: no vm driver composed on this
    node"*. The shipped binary had no operator-reachable way to compose a `Vm`
    driver: the `[vm]` boot-artifact seam was `#[cfg(feature =
    "integration-tests")]`, reachable by no argv/env/config. Exactly the shape
    the feature's risk register predicted — *"the mechanism composes but no
    production path reaches it"* (`feature-delta.md:2445`).
  - SHA `6b6ffb12` — **green (pre-confinement)**. Step 03-07 (DWD-25 /
    ADR-0083 §§D3a-D3c) made VM composition unconditional (gated on
    `Vmm::probe`) and moved artifacts per-allocation into the spec's own
    `[vm]` block; the runner reached Running unmodified.
  - SHA `fff9fe16` — **green (post-confinement, current)**. The confinement
    work (ADR-0082 fourth amendment) then added two create-time preconditions
    on the operator data-dir — same filesystem as the rootfs master (FICLONE is
    intra-filesystem, fails closed on EXDEV) and traverse-by-the-dropped-uid
    (`OVERDRIVE_VMM_UID=4200`) — which the appliance meets by construction
    ("one VM data partition") but E06's ephemeral `mktemp` serve data-dir did
    not on the shared box. The runner (commit `fff9fe16`) co-locates the
    data-dir on the master's partition and grants `0711` traverse, modelling
    the appliance; the black-box operator surface is unchanged and the in-tree
    S-VM-39 witness passes at HEAD, so this is substrate-modelling, not a
    product accommodation. Both preconditions are temporary — overdrive-fs
    (GH #97) supersedes them.

- **guest-stack-transparent-mtls-intercept** (GH #222) — E07 is the sole EDD
  expectation. It drives the built default-feature product over the one
  checked-in `examples/guest-stack-transparent-mtls-intercept/` bundle: one
  `[service]` + `[vm]` callee and one `[job]` + `[vm]` caller whose successful
  result depends on receiving the exact reply. E07 remains `pending` until a
  fresh post-cut VM-to-VM capture is independently reviewed; the retained
  pre-cut receipt is historical and is not current evidence.
  Strict D7 framing/counters/capture/TLS/kTLS and all boot-failure, diagnostic,
  C4a, restart/reclamation, stop/idempotency, sibling, nft/FIB, cleanup, and
  replay contracts remain exclusively in Rust integration/component/native
  tests and have no catalogue expectation.
  Runtime evidence is accepted only from a native, non-virtualized x86_64 KVM
  host after the canonical metal Run/Sync/supported-direct-bootstrap boundary
  acquires `/run/lock/overdrive-metal-shared.lock` before any shared-tree
  mutation. Run holds it through final probes; raw unleased writers are
  prohibited. Nested KVM is forbidden and Lima is compile-only. E07's README
  pins its public command/result boundary. The regenerated roadmap/DEVOPS
  handoff must retain the universal writer lease before capture; evidence is
  invalid until then.

- **service-kind-vm-workloads** (GH #257) — E08 is the sole black-box walking
  skeleton. E09–E13 are bounded non-walking-skeleton modes of the same
  checked-in root example: E09-v2's exact 20-pair functional K1 TCP sample at
  concurrency 10, eight-cell K2 HTTP
  cross-driver matrix, timed K3 readiness/peer-traffic transition, liveness
  restart through describe, and zero-declared-probe compatibility pair. All
  drive the built default-feature `overdrive serve` + `overdrive deploy
  <SPEC>` path on native metal and observe only CLI, workload traffic, and
  cleanup surfaces. Service traffic is generated by seven checked-in plaintext
  `[job] + [vm]` clients resolving `*.svc.overdrive.local`; the bundle's one
  E07-style `prepare.sh` installs their static client binary in its
  marker-owned private rootfs. Those binaries hold no SVID and succeed only on
  the byte-exact VM guest reply through the Service frontend. E10's four
  `[service] + [exec]` fixtures remain cross-driver controls, never client
  Jobs. A direct host request to `workload_addr` is not accepted as traffic
  evidence. E10 is `satisfied` after the
  [step 01-03 different-fox audit](../../docs/feature/vm-lifecycle-latency/deliver/review-01-03-evidence.md)
  approved its retained 8/8 raw-cell point-in-time capture: all six
  startup-failure PTY summaries contain their typed numeric HTTP cause, omit a
  separate success-only `Accepted.` prefix, exit 1, and retain the per-cell
  recovery, stop, stale-session-refusal, and cleanup observations required by
  its corrected same-allocation settlement contract;
  E13 remains `satisfied` following native execution and the
  [independent final evidence audit](../../docs/analysis/review-02-04-final-evidence.md);
  step 02-04 is [APPROVED](../../docs/feature/service-kind-vm-workloads/deliver/review-02-04.md).
  E08 is `satisfied` following its native-metal capture and
  [independent evidence audit](../../docs/feature/service-kind-vm-workloads/deliver/review-e08-evidence.md).
  E11 is `satisfied` following its fresh native-metal capture and
  [independent evidence audit](../../docs/feature/service-kind-vm-workloads/deliver/review-e11-evidence.md).
  E12 is `satisfied` following its native-metal capture
  and [independent evidence audit](../../docs/feature/service-kind-vm-workloads/deliver/review-e12-evidence.md).
  E09-v2's
  20-pair/concurrency-10 sample is functional acceptance only; its remote owner
  has a 600s setup-and-trials budget plus 60s cleanup grace.

## Adding an expectation

1. `mkdir verification/expectations/<SURFACE><NN>-<slug>/` with a `README.md`
   (scenario + `- Anchor:` lines + verification block + `Status: pending`).
2. Add an optional `runner.sh` that drives the **built** `overdrive` binary on
   the declared substrate. Lima runners may use the `od` helper; native-metal
   runners must use the qualified metal path and declare `native-metal` in an
   `execution-substrate` file.
3. Add a row here.
4. Run `harness/run-expectation.sh <ID>`, review the evidence adversarially,
   then set the status in the expectation's `README.md`.

E09-v2 is `satisfied` after the
[step 01-03 different-fox audit](../../docs/feature/vm-lifecycle-latency/deliver/review-01-03-evidence.md)
approved its fresh 20/20 point-in-time capture under GH #283's independent
failure submission during sibling cleanup and restored 600s owner/60s
stop-observation windows. Its prior capture remains historical. Detailed VM
lifecycle timing is an in-process test gate.
