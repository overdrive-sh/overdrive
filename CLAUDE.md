## Development Paradigm

This project follows the **object-oriented** paradigm. Use @nw-software-crafter for implementation.

## Trunk-based development

We push straight to `main`. There are no pull requests and no long-lived
feature branches. Commits on `main` that belong to an unfinished feature are
normal and are not a problem to report.

## Implement to the design — never invent API surface

When implementing against an accepted design (an ADR, `brief.md`, a
feature-delta, a roadmap step), match the design's **exact public API
shape**. Do **not** invent new public surface — a new method, type, enum
variant, trait, or parameter — to make tests green or to fill a gap the
design left underspecified. The design is a contract, not a suggestion;
an implementation that adds API the ADR did not call for has *diverged*,
even if every test passes.

When the design specifies a *model* but not the exact *signature* (e.g.
"the transient is the step's `Err` re-driven by the engine" without the
function shape), the gap is **not** licence to improvise. **STOP and
surface the gap** to the user / orchestrator and get the shape pinned —
never reach for the nearest mechanism that compiles. A subagent that
grades itself on "tests green" will invent surface; that is the failure
mode this rule exists to prevent.

**Scope — interface contracts, not internal structure.** The line is
nWave's: *architecture owns WHAT, the crafter owns HOW*. The design pins
**interface contracts**: the public and cross-crate API (pub types, traits
and their methods, variants of public enums, port and composition-root
signatures), wire and persisted formats, config and CLI surface,
ownership, lifecycle and state meanings, invariants, and the error
taxonomy an owner branches on. It does **not** pin internal structure:
private functions and their parameters, module-private types and
visibility, or how internal state is threaded. The crafter decides those,
and the DELIVER reviewer checks them against the contract. Test-support
surface (fixtures, test-local port implementations, sim scripting used
only by tests) is DISTILL's to shape, not DESIGN's. A gap in internal
structure or test support is **not** a blocker and is never routed back
to DESIGN; a review finding about internal structure is a note for the
DELIVER reviewer, not a DESIGN finding.

**This rule governs implementation, not design.** Producing the contract
is DESIGN's job: the architect defines whatever interface the correct design
needs — new methods, types, variants, errors, ports — and pins it in the
feature delta. An architect never picks a weaker design to avoid adding API,
and never treats "new public surface" as a reason to stop. What `.claude/rules/design.md`
asks of the architect is to *surface* the contract it defined, not to avoid
defining one.

This binds three roles:

- **Crafters**: build only the API the design names. If you need an
  interface-contract primitive the design doesn't specify, return a
  blocker — do not add a public method/type/variant on your own
  initiative.
- **Orchestrators dispatching crafters**: point the crafter at the
  authoritative design (the ADR / feature-delta / roadmap step) and
  forbid inventing API. Do **not** pre-explore the codebase or restate
  the signature yourself — the crafter reads the design and is bound by
  the crafter rule above; duplicating that read is wasted work. The
  orchestrator's job is to not *loosen* the contract: granting latitude
  ("pick the cleanest shape," "add a variant if needed") *causes*
  divergence — do not.
- **Reviewers / orchestrators accepting work**: verify the output
  against the design's API shape, not just "tests pass." A green suite
  over a divergent API is a rejection, not an approval.

**Precedent** (the `workflow-result-error-model` feature, ADR-0065):
crafters twice invented surface the ADR did not sanction — a
`TerminalErrorKind::Retryable` variant (a "terminal error" that wasn't
terminal, flatly contradicting the ADR's "retryable never reaches the
return type"), then a second `ctx.run_retryable` step method instead of
the ADR's single `ctx.run`. Both compiled and passed their tests; both
were design divergences caught only in adversarial review and by the
user, and both cost a rework cycle. The cost of surfacing a gap is one
message; the cost of inventing past it is a wrong contract that
propagates until someone notices.

**Agents propose, the user adds.** The same discipline covers tests, test
lanes, tooling, xtask subcommands, build variants and validation items: an
agent never adds one on its own initiative, including inside a review fix. It
surfaces the addition as a proposal with its production-reachable failure, its
runtime and validation cost, and the cheaper alternatives, and the user decides.
See `.claude/rules/design.md` § "No unrequested scope — agents propose, the
user adds".

## Overdrive runs on its own appliance OS — design for that threat model

Overdrive ships as an immutable appliance OS with a pinned kernel (ADR-0068):
no SSH, no operator shell, no third-party daemons. Only Overdrive writes the
node's kernel state — nft tables, routes, BPF programs and maps, cgroups,
network namespaces, vsock CIDs. Design, model and validate for that
environment, not for a general-purpose Linux host.

- **Do not design for foreign software mutating Overdrive's kernel state.**
  "firewalld flushes the table", "another process detaches the BPF link",
  "an admin deletes the route" are general-purpose-host assumptions. They are
  not design drivers, Quint fault actions, validation items or trust-boundary
  statements. Where the image itself could do it (for example a network
  manager that deletes routes it did not create), the fix is the image
  configuration, not runtime defence.
- **Do not design for a root-level compromise.** An attacker with root on the
  node owns it; a recovery path does not change that.
- **Do design for Overdrive's own failures.** A crash mid-sequence, a restart,
  and one Overdrive component's bug leaving another's state partial are real.
  Converge-on-boot and observe → diff → converge (`.claude/rules/reconcilers.md`)
  exist for these, and precisely because there is no operator to repair the
  node by hand.

When a proposed recovery, audit, fence or retry path defends only against an
actor that cannot exist on the appliance, drop it.

## Vendored components — our Cloud Hypervisor fork and the Linux 7.0 source

Two upstream projects are vendored as git submodules under `vendors/`:

- **`vendors/cloud-hypervisor`** — Overdrive's own Cloud Hypervisor fork
  (`overdrive-sh/cloud-hypervisor`, branch `main`: upstream `main` plus our commits on top).
  Overdrive runs **only** with this fork; there is no supported path for a
  stock or third-party Cloud Hypervisor binary. Do not design probes, error
  variants, capability checks or fallbacks that detect or tolerate another VMM
  build. When the platform needs VMM behaviour the fork lacks, change the fork.
- **`vendors/linux`** — the Linux source at tag `v7.0`, the kernel Overdrive
  runs. It is a read-only reference: every design claim about kernel behaviour
  is read and cited there (`.claude/rules/design.md` § "Ground every kernel
  claim in the Linux source Overdrive runs"). It is excluded from the metal
  sync. ADR-0068 (amended 2026-10-10) and `.claude/rules/testing.md`
  § "Kernel matrix" name 7.0 as the pinned kernel.

### A guest reset ends the VMM — enforced by the launcher passing upstream's flag

The VMM must end when the guest resets, instead of rebooting the guest in
place. Spike V-30 (`docs/feature/netns-density-295/spike/`) showed that
without this, a guest PID-1 crash under `panic=1` reboots the guest inside the
same VMM process with the same CID and launch token, invisibly to the driver,
and a crash loop never charges a restart budget. The fork keeps upstream's
`--guest-reset-action` default (`reset-vm`); the fork carries no change for
guest reset. Overdrive's launcher (`build_confined_command`,
`crates/overdrive-host/src/vmm.rs`) passes upstream's
`--guest-reset-action exit-vmm` on every launch, which routes the guest-reset
dispatch to the VMM exit path rather than `vm_reboot`. Do not rely on
supervising the `vm/rebooting` event from the driver; that works but is a race.

Two related facts from the same spike:

- **Host flows are reset by the single-holder close.** When the VMM is the
  only holder of its `/dev/vhost-vsock` fd, the fd closes at VMM exit and the
  kernel's orphan sweep (`vhost_vsock_dev_release`, `drivers/vhost/vsock.c`)
  resets every host flow to that guest. A kernel CID claim is not needed for
  that.
- **Never keep a claim-holder copy of the VMM's vhost-vsock fd past VMM
  exit.** While another process holds a copy, the orphan sweep does not run and
  host flows stay ESTABLISHED to a dead guest.

## Repository structure

Workspace crates live under `crates/` (plus `xtask/` for build tooling).
Each crate declares `package.metadata.overdrive.crate_class` per
ADR-0003; the dst-lint gate (`xtask/src/dst_lint.rs`) scans only
`crate_class = "core"` crates for banned real-infra calls.

| Crate | Class | What's in it |
|---|---|---|
| `overdrive-core` | `core` | Newtypes, error types, **port traits** (`Clock`, `Transport`, `Entropy`, `Dataplane`, `Driver`, `IntentStore`, `ObservationStore`, `Llm`). No I/O. No `tokio`, `rand`, or `std::net` in the dependency graph — if it would fail dst-lint, it can't live here. |
| `overdrive-host` | `adapter-host` | Production bindings from the core port traits to the host OS / kernel / network (`SystemClock`, `OsEntropy`, `TcpTransport`, etc.). Reconciler and policy crates MUST NOT depend on this — depending on `overdrive-host` is the explicit opt-in to real I/O. |
| `overdrive-sim` | `adapter-sim` | `Sim*` bindings for the same traits, the seeded DST timeline harness, and the invariant catalogue. Owns the simulated clocks and seeded entropy — nothing else should. See ADR-0004. |
| `overdrive-store-local` | `adapter-host` | `LocalStore` (single-node `IntentStore` over `redb`). |
| `overdrive-testing` | `adapter-host` | Shared real-infra test fixtures (netns, veth, topology). Linux-only items. Dev-dependency only — never `[dependencies]`. See `.claude/rules/development.md` § "Shared real-infra test fixtures — overdrive-testing". |
| `overdrive-cli` | `binary` | Operator CLI entry point; `eyre`-based error reporting. |
| `xtask` | `binary` | Build/lint/DST runner (`cargo xtask …`). Allowed to touch the filesystem and wall-clock; not scanned by dst-lint. |

**The sim/host split is load-bearing, not cosmetic.** `overdrive-core`
depends only on the trait surface; wiring crates (future
`overdrive-node`, `overdrive-control-plane`, gateway) pick host impls
for production and sim impls under tests. Anything that would put
`tokio::net::*`, `Instant::now`, or `rand::thread_rng` on a
`core`-class compile path fails dst-lint at PR time.

The four valid crate classes are `core | adapter-host | adapter-sim |
binary` — nothing else. Adding a new crate means picking one of those
up front and declaring it in the crate's `Cargo.toml`.

Non-code layout:

- `docs/whitepaper.md` — SSOT for platform design (§ references in
  ADRs and rules point here).
- `docs/product/architecture/adr-*.md` — accepted architectural
  decisions. Editing an ADR or supersession goes through the
  architect agent, not inline.
- `docs/product/architecture/brief.md`, `docs/product/commercial.md`
  — SSOT for scope and commercial shape (tenancy, licensing, tiers).
- `docs/feature/{slug}/{wave}/…` — in-flight nWave artifacts (discuss
  → distill → design → deliver). Temporary; archived into
  `docs/evolution/` when the feature is finalised.
- `docs/research/` — research notes and evidence.
- `.claude/rules/{development,testing}.md` — project-wide Rust and
  testing discipline. These override defaults for agents working in
  this repo.

## Rust library conventions

Every library crate that defines its own error type also exposes a matching
`Result` alias alongside it, so call sites never have to name the error type:

```rust
/// Result alias used throughout the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;
```

Usage:

- Internal code writes `fn foo(...) -> Result<Foo>` (no error generic), and
  `?` propagates anything that converts via `thiserror`'s `#[from]`.
- Cross-crate callers either write `overdrive_core::Result<T>` or import
  the alias. They never re-declare `std::result::Result<T, SomeError>`.
- Override the default when a function returns a different error type
  explicitly: `fn bar() -> Result<Bar, OtherError>`.
- Binary boundaries (`overdrive-cli`, `xtask`) drop this pattern and return
  `eyre::Result<T>` instead — see `crates/overdrive-cli/src/main.rs`.

This keeps the typed-error discipline from `.claude/rules/development.md`
intact while removing the noise of repeating the error type at every call
site.

## CLI verb — `overdrive deploy <SPEC>`, never `overdrive job submit`

The operator command to apply a workload TOML spec is **`overdrive
deploy <SPEC>`** (e.g. `overdrive deploy dns-resolver.toml`). It is a
top-level `Command::Deploy { spec, detach }` in
`crates/overdrive-cli/src/cli.rs`.

`overdrive job submit` **does not exist** as a user-facing verb. It was
the real command until commit `17f633e2` ("refactor: rename
job-specific identifiers to workload-generic naming", May 11 2026),
which promoted it to top-level `overdrive deploy`. The `Job` subcommand
now carries only `list` and `stop`. The internal handler surface was
renamed to track the verb in #193: the module is
`crates/overdrive-cli/src/commands/deploy.rs` (`commands::deploy`), the
handlers are `deploy` / `deploy_streaming` (plus the per-workload-kind
`deploy_streaming_job` / `deploy_streaming_service`), the arg/output
types are `DeployArgs` / `DeployOutput` / `DeployStreamingOutput`, and
the integration tests live in `tests/integration/deploy.rs`. No
`job::submit` / `SubmitArgs` surface remains in the crate. When writing
operator-facing docs, journeys, or examples, the only correct verb is
`overdrive deploy <SPEC>`. Do not copy `job submit` from older phase
docs.

## Two distinct certificate authorities — do not conflate them

`overdrive serve` wires **two independent CAs**. They share nothing but
the `rcgen` library and are easy to mix up (this has already cost a
debugging detour):

- **Operator / control-plane HTTPS CA** —
  `tls_bootstrap::mint_ephemeral_ca()`
  (`crates/overdrive-control-plane/src/lib.rs:1392`). Backs the operator
  mTLS surface the CLI connects to (Talos-shape operator auth, D-CA-5 /
  [#81](https://github.com/overdrive-sh/overdrive/issues/81)). **Ephemeral
  by design and staying that way** — it is NOT the workload-identity root
  and is out of scope for any built-in-CA / SVID work.
- **Workload-identity CA** — `RcgenCa::new(OsEntropy, ca_subject)`
  (`lib.rs:1754`), now backed by the **persistent, KEK-sealed root**
  `ca_boot::boot_ca` (`lib.rs:1768`, ADR-0063 /
  [#215](https://github.com/overdrive-sh/overdrive/issues/215) boot-side,
  closes D-OC-4). Signs the SVIDs issued to workloads. On boot, `boot_ca`
  runs the Earned-Trust probes (KEK-resolve, envelope-decrypt) then
  generate-or-adopt: the first boot generates the P-256 root, envelope-seals
  the key under the operator KEK (injected via `config.kek` —
  `SystemdCredsKeyring` in production, `SimKek` under test) and persists it
  to the `IntentStore`; every later boot decrypts and adopts the SAME root.
  A boot failure propagates as the typed `ControlPlaneError::CaBoot` and
  refuses to start (never flattened to `Internal`). This was a **single-cut
  replacement of the prior ephemeral per-boot root** — there is no longer an
  ephemeral workload root; the `RcgenCa` holds the adopted persistent
  root/intermediate and the `IssueSvid` executor mints leaves off it.

When reasoning about "the persistent CA," "boot the CA," "root key at
rest," or any SVID-issuance path, the subject is the **workload-identity**
CA (`boot_ca` / `RcgenCa`), never `mint_ephemeral_ca`. Only the
operator/control-plane HTTPS CA is ephemeral now; the workload root is
persistent and KEK-sealed. "`serve` boots the ephemeral CA" is true ONLY
of the operator CA — name which one, or the distinction is lost.

## "Cert rotation workflow" = external ACME, NOT internal SVID reissue

The **cert-rotation `Workflow`** named as the canonical/first workflow
example — whitepaper §18, `.claude/rules/workflows.md` § "Codebase
precedent", and the `cert_rotation` body in `.claude/rules/development.md`
§ "Workflow contract" — refers to **external ACME / public-certificate**
rotation: the genuine four-step `request → wait-for-DNS-propagation →
validate → publish` sequence. Multiple ordered side-effecting steps plus a
real propagation wait → genuinely workflow-shaped (the textbook Bar-2
case).

It does **NOT** describe **internal workload-SVID reissue**. Minting a
workload SVID is a *single* synchronous `Ca::issue_svid` call. By
workflows.md's own decision rule a single idempotent side-effecting call
is a **reconciler action** (`Action::IssueSvid`, already live in
`SvidLifecycle`), not a workflow — "only when the reconciler would
coordinate three or more external calls that must complete as a unit does
the sequence cross into workflow territory." Internal SVID reissue has no
DNS wait, no validate/publish, and (pre-Phase-5 revocation) no second
step to coordinate.

GH [#40](https://github.com/overdrive-sh/overdrive/issues/40) ("cert
rotation as first internal workflow") and ADR-0067's #40-boundary section
**conflated the two** — they pasted the external "wait-for-DNS-propagation"
shape onto internal SVID rotation, which has no such step. If you see
internal SVID rotation described as a journaled `ctx.run(...)` workflow,
that is the conflation; the distinction above governs. (#40 / ADR-0067 /
the workflows.md precedent still carry the conflated wording pending
correction.)

Services cannot share an endpoint.

## Workload identity model — workloads hold NOTHING; the kernel does mTLS

mTLS in Overdrive is **kernel-mediated** (eBPF sockops + kTLS,
[#26](https://github.com/overdrive-sh/overdrive/issues/26)). The
consequences, easy to get wrong:

- **Workloads are identity-unaware and hold NO SVID material** — no cert,
  no key. They open ordinary sockets; the kernel-side BPF programs
  terminate/originate TLS transparently using material the platform
  supplies. There is no SPIRE-agent-style workload-held copy.
- **The worker / control-plane `IdentityMgr` holds the `SvidMaterial`**
  (cert PEM/DER + `leaf_key` + serial + `not_after`) **in memory**
  (`Arc<RwLock<BTreeMap<AllocationId, SvidMaterial>>>`); the kernel is the
  consumer.
- **The durable `issued_certificates` audit row persists only the
  *facts*** — `spiffe_id, serial, issuer_serial, not_before, not_after,
  node_id, issued_at` (`crates/overdrive-core/src/ca/issued_certificate_row.rs`).
  It carries **no cert bytes and no private key**, so it cannot reconstruct
  a usable SVID.

Implications when reasoning about restart/rotation: **do not say "the
workload still holds a valid SVID"** — it never held one. On a
control-plane restart the in-memory hold (`IdentityMgr`) is lost; only the
audit-row facts survive. Whether the *operative* crypto survives a CP
restart (kernel-held / pinned, à la the bpffs HoM pinning discipline) or
must be re-supplied by the control plane is a **#26-coupled, Tier-3-spike
question** — do not assume it without confirming the kernel/kTLS survival
semantics on a real kernel.

## East-west mTLS tests — the egress DIALER speaks PLAINTEXT; the captured leg's encryption flips by direction

The workload-identity model above has a load-bearing **testing** corollary
that is easy to get exactly backwards. A test (or any client) that dials a
mesh peer — by name, by VIP, by frontend `F` — on the **EGRESS** path MUST
speak **plaintext** over an ordinary `TcpStream`. It models an
identity-unaware workload: the workload opens a normal socket and the agent
transparently *originates* the mTLS on the inter-agent **leg-B → leg-C**
hop. The egress capture lands on the agent's **plaintext, workload-facing
leg-F** — so a test client that speaks rustls TLS toward the dialed address
opens a **second, peerless TLS session that leg-F never terminates**: its
`ClientHello` tunnels through as plaintext, no `ServerHello` ever returns,
and the handshake **stalls → RST**. No error, no rejection — just a hang.

This is the **opposite** of the INBOUND keystone
(`canonical_address_inbound_walking_skeleton.rs`): there, a *peer-originated*
connect to the workload's address is captured at **prerouting → leg-C** (a
TLS leg), so an external rustls peer legitimately plays the *originating*
agent's leg-B and its TLS terminates at leg-C. **Do NOT copy the keystone's
"client presents TLS" dial shape onto an egress / dial-by-name test** — the
captured leg has the opposite encryption role (leg-F plaintext, not leg-C
TLS).

Consequences for writing an egress mesh test:

- **The dialer is plaintext.** `TcpStream::connect` → `write_all(REQUEST)`
  → read `RESPONSE`; keep a byte-distinct REQUEST/RESPONSE litmus so the
  assertion proves the real server→client reply pipe, not an echo. No
  client-side rustls, no client SVID, no SNI.
- **Prove the hop is mTLS'd on the INTER-AGENT wire, not the client
  handshake.** Because the client is plaintext by design, the AC's "the
  peer wire carries TLS 1.3 application_data records (`0x17`) with zero
  cleartext" is observed on the **leg-B ↔ leg-C** segment (e.g. `ss -K` /
  kTLS, `tcpdump`, or a wire-scan of the records — the
  `WireScan { to, from, plaintext: 0 }` shape), NOT from the dialer. Drop
  this and a future cleartext-passthrough regression on the Mesh path
  slips past the test.
- **The server side still holds SVIDs.** Keep `mtls_identity_override` /
  the server `HeldServerIdentity` PKI — the *agent's* leg-B/leg-C need the
  material; only the *test client's* TLS is wrong.

**Precedent** (dial-by-name-responder 02-02): an egress walking-skeleton
test client copied the keystone's TLS-presenting dial shape and stalled at
the agent leg; the symptom ("no agent-side rejection, the handshake just
doesn't complete") survived a multi-layer investigation before a
population-diff probe — a *plaintext* dial to the same `F` round-tripped
byte-exact while the rustls dial stalled — pinned it as a test-harness
model error, not a datapath defect. RCA:
`docs/analysis/root-cause-analysis-dial-by-name-agent-originated-mtls-stall.md`.

## Mutation Testing Strategy

Mutation testing is **disabled**. DELIVER runs no mutation gate, per step or per feature.

## nWave design dispatches — priority scope

When dispatching `@nw-solution-architect` (or any DESIGN-wave agent) for a feature whose DISCUSS/DISTILL outputs enumerate prioritised open questions (P1, P2, …), include **all priorities** by default. Do not narrow scope to P1 only unless the user explicitly says so. State "all priorities (P1 + P2 …)" in the dispatch confirmation so the scope is visible.

## Roadmap validator warnings

`des.cli.roadmap validate` flags length-limit warnings (`STEP_NAME_TOO_LONG`, `CRITERIA_TOO_LONG`, `DESCRIPTION_TOO_LONG`) that are cosmetic and non-blocking — the validator exits 0 anyway. Overdrive roadmap ACs deliberately carry scenario-level specificity (test names, invariant names, proptest targets, kill-rate thresholds), and tightening them to the defaults would lose traceability. Ignore these warnings; do not ask the crafter to trim them.

## Declare where a Metal test runs on the test

Every new or renamed integration test carries its placement declaration
(`#[overdrive_test(...)]`, `placement!(host_pure)` or
`overdrive_test_default!(host_pure)`) in the same commit. There is no placement
table. `cargo xtask placement-lint` reports an unplaced test before any Metal
run. The forms, precedence and authoring rules are in
`.claude/rules/testing.md` § "Test placement".

## Build vertical slices through production entry points — never isolated mechanisms

Every feature must be **driven end-to-end through the production entry
points** — `overdrive serve` (the node boot / composition root,
`run_server`) and `overdrive deploy <SPEC>` (the only operator workload
verb) — by the time it lands. "Done" is NOT "the components compile,
pass their tests, and are *proven to compose in a test harness*." Done
is: a real `overdrive serve` + `overdrive deploy` exercises the
behaviour on the production path, with **no test-only wiring standing in
for a missing production call site.**

This is the **vertical-slice vs horizontal-layer** distinction, and it
is load-bearing. A vertical slice closes a real loop through production,
however thin. A horizontal layer builds a mechanism (a listener, a map,
a reconciler, a kernel program) and *defers the wiring that connects it
to a production path* — leaving infrastructure that stands up in
`run_server` and then receives nothing in a deploy. Build vertical
slices. A mechanism no production entry point can reach is dead code
wearing a green test suite.

The bar is specific and falsifiable, not a vibe:

- The behaviour runs in the binary's real composition (`run_server` /
  the action-shim / `start_alloc`), not only in a `#[test]` that
  assembles the pieces by hand.
- **No integration test installs a rule, binds a socket, programs a
  map, or supplies an address that production does not
  install/bind/program/supply itself.** A test that hand-installs the
  one production call site the feature left out is *the tell*: the
  mechanism was built, the wiring was not, and the feature is dead on
  the production path. (A `Sim*` adapter injected at a port boundary is
  fine — that is the port contract. Hand-installing a *missing
  production effect* is not.)

**If a feature cannot be driven through `serve` + `deploy`, that is
scope creep — not an acceptable deferral.** The corrective is to
**reduce the feature** until what remains closes a real loop through the
production paths, and push the rest into a *separate, later slice that
is itself production-drivable*. A feature whose end-to-end value is
gated on an un-built dependency is mis-sized: it has built more
infrastructure than any production path can exercise. Slice it so the
first cut is usable (the walking-skeleton discipline — `nw-spike`), even
when that loop is thinner than the grand design. Thinner-but-live beats
complete-but-dead.

This **complements** "No effort/time budget cuts" below — it does not
contradict it. This rule governs how a feature is *shaped and sized up
front* (vertically, around a production-drivable loop); that rule
forbids *abandoning committed step scope mid-execution*. Size the slice
to a real loop here; do not cut the sized scope there.

**Precedent** (transparent-mtls-enrollment, #236): the inbound
interception path (the leg-C `IP_TRANSPARENT` listener + accept loop +
server-side mTLS handshake + kTLS + splice) and the dial-by-name DNS
path were built, wired into
`start_alloc`, and exercised end-to-end by integration tests — yet
**neither could be driven through a real `serve` + `deploy`**. The
bidirectional Tier-3 test had to hand-install the inbound capture rule itself — *the exact
production call site the feature omitted* — so in a deploy the listener
stood up per allocation and received nothing. The mechanism composed in
a test; it was dead on the production path. The honest re-size: a thin
"canonical-address" slice (advertise the per-workload `workload_addr`,
install the inbound rule for it, route between the `/30`s) is the loop
that makes inbound *usable* through `serve` + `deploy`; intended-peer
pinning and the DNS daemon become later, independently-drivable slices.

**Symptoms during review:**

- An integration test that installs/binds/programs/supplies something
  `run_server` does not — and the feature ships anyway.
- A component wired into `run_server` / `start_alloc` that no production
  path ever feeds — "stands up per allocation," then receives nothing.
- "Proven to compose" / "the walking skeleton drives it" where the
  skeleton is a `#[test]`, not `overdrive serve`.
- A feature-delta whose "end-to-end flow" carries a `deferred` /
  `(#NNN daemon)` step on the *only* path that moves real traffic.

## No effort/time budget cuts

Roadmap `effort_hours` estimates are **advisory, not enforcement**. Do NOT defer scope mid-step on the basis "exceeds this slice's hour budget." Land the full work the step's acceptance criteria describe, however long it takes. If the work genuinely warrants a follow-up (e.g., a separate concern surfaces during implementation that's clearly out of the step's named scope), surface that to the user and ask — do not unilaterally ship a partial and log COMMIT EXECUTED PASS against an incomplete deliverable. The DES log is a contract; partial completions corrupt it.

## Deferrals require GitHub issues — AND user approval BEFORE creation

Every deferral surfaced during a wave dispatch — operator-tunable knobs, future-phase scope, follow-up cleanup, "we'll wire this later" — MUST be (1) surfaced to the user explicitly at the point it's introduced **and the user must approve before any issue is created or deferral language is written**, (2) if approved, captured as a GitHub issue (`gh issue create`) before the artifact lands, and (3) cited by issue number at every reference site. Hand-wavy forward pointers ("future ticket," "Phase 3+ slice," "future operator config surface") without a real issue number are forbidden — they compound across dispatches as the next reader treats the deferral as planned work and propagates the false reference.

**Agents MUST NOT unilaterally create GitHub issues.** The `gh issue create` command is a user-visible, shared-state action (§ "Executing actions with care" in the system prompt). Creating an issue without explicit user approval — even with good intent — is a violation. The correct flow is: surface the deferral to the user in a message, wait for approval, then create the issue. If the agent is a subagent that cannot message the user directly, it MUST surface the deferral as a blocker in its return message so the orchestrator can relay it.

**Clippy warnings, lint errors, and other code-quality findings are NOT deferrals — they are in-scope fixes.** Per `.claude/rules/development.md` and feedback memory: "clippy errors surfaced during a task get fixed in-scope, not classified as 'pre-existing' and left for the next person." An agent that encounters clippy `-D warnings` failures during its quality gate MUST fix them in the current commit, not create a tracking issue. The only exception is when the fix requires touching files explicitly outside the step's implementation scope AND the fix is structurally unrelated to the step's work (e.g., a lint regression in a crate the step never imported) — in that case, surface it to the user as a blocker with the specific errors and files, and let the user decide whether to expand scope or defer. Never create the issue unilaterally.

**Scope limitations are deferrals too.** Any wave can bound what a feature delivers below what an operator would reasonably expect. Examples:

- a cardinality cap: one Route, one hostname, one listener;
- a hardcoded limit with no config surface: connection counts, request counts, size ceilings;
- a restricted input channel: certificates only from files passed to `serve`;
- an unsupported protocol or workload kind.

Each such limitation needs a GitHub issue that tracks lifting it. Surface each limitation to the user as a proposed issue, naming the limitation, where it is pinned (ADR, feature-delta row, constant), and what lifting it would take. On approval, create the issue, or cite an existing one verified with `gh issue view <N> --comments` whose scope actually covers it, then record the issue number beside the limitation in the design artifact. Every limitation stated in the operator docs or blog post cites its issue. A limitation recorded only as a design envelope ("smallest quantified envelope", "first slice", "fixed finite limits") is not tracked. A reviewer who finds an untracked limitation blocks the artifact, exactly as for an untracked deferral.

**A property of the chosen mechanism is not a scope limitation.** A limitation withholds something a user of the feature would reasonably expect it to do. These are not limitations, and get no issue:

- an error caught at run time rather than build time because the compiler cannot see the fact (for example, one crate's build cannot see another crate's tests);
- the scope a mechanism is defined over (a guest shared within one module is the sharing contract, not a cap on sharing);
- a closed set that grows by adding an entry in the code (a registry of named groups);
- a choice made for correctness (serialising work that would race if run concurrently).

Ask: did the design leave out something the feature was asked to deliver, or that its user would expect to configure or extend? If not, there is nothing to track.

**Search for the planned mechanism before proposing an issue.** Many limitations are stand-ins for something the platform already plans to build. Before proposing a new issue, search the open issues (`gh issue list --state all --search …`, then `gh issue view <N> --comments`), the ADRs, and the roadmap for the mechanism that would remove the limitation. Ask what the platform intends to replace it with, not how to widen the stand-in.

- **If a planned mechanism exists, cite its issue.** Name the limitation as a stand-in until that issue lands. Do not create a duplicate.
- **Never propose widening a stand-in when a planned mechanism replaces it.** Your proposal must not point in a different direction from that mechanism.
- **A new issue must describe lifting the limitation in the platform's intended direction.** Ground it in the issues and ADRs you found, not in the shape of the stand-in.

Precedent (#54): the first gateway slice reads its certificate only from files passed as `serve` flags. An agent proposed "install certificates through the operator API" as the issue to lift this. Certificates are meant to be produced by the system itself, through the ACME producer in #57, so the limitation was already tracked there. The proposed issue would have recorded the wrong direction as planned work.

**Search issues and ADRs before you claim a defect or dead code.** Before calling behaviour a bug or a regression, calling code dead, or starting a diagnosis or spike to prove either, search the open and closed issues and the ADRs for the mechanism. Use `gh issue list --state all --search …`, then `gh issue view <N> --comments`, and grep `docs/product/architecture/`. A known, deferred gap is not a new finding. Cite its issue instead of rediscovering it.

The valid moves when tempted to write "deferred to a future X":

- **Drop the deferral language.** Unstated knobs are "not in scope" by default; the reader doesn't need a promise of a future slot. This does not apply to a scope limitation the design itself imposes (above); that needs an issue.
- **Fix it now.** If it's a code-quality issue (clippy, fmt, dead code, missing test) that surfaced during your step — fix it. It's not a deferral; it's your job.
- **Surface and ask.** Present the deferral to the user with the specific scope, affected files, and your recommendation. Wait for approval. On approval run `gh issue create`. Two minutes is the price of an honest forward pointer.
- **Cite an existing issue** verified by `gh issue view <N>` whose scope actually covers the deferred work — never invent, guess, or copy-paste an issue number.

Architects, crafters, and reviewers all enforce this: any of them spotting a deferral without an issue number must flag it in handoff and refuse to land the artifact until either the issue is created or the deferral language is dropped. The same applies to existing artifacts touched during a dispatch — fix the reference rather than propagate it.

This extends the *no aspirational docs* discipline (never document behaviour that is not implemented) to forward pointers as well as backward claims.

## Reading GitHub issues — always fetch comments (`--comments`)

When viewing a GitHub issue, **always pass `--comments`**: `gh issue
view <N> --comments` (or `gh issue view <url> --comments`). The bare
`gh issue view <N>` returns only the issue body and drops the entire
comment thread — and the comments are where the load-bearing context
usually lives: ratified decisions, scope corrections, research
findings, design-input updates, and "actually we're doing X instead"
reversals that never make it back into the original body. Reading the
body alone gives a stale or incomplete picture and leads to citing an
issue for the wrong scope.

This applies everywhere an issue is read: verifying an existing issue
before citing it (per the deferral rule above — "verified by `gh issue
view <N>`" means **`--comments`**), triaging, picking up work, or
answering a question about an issue's status. The same holds for PRs:
`gh pr view <N> --comments` when the review discussion matters. When in
doubt, fetch the comments — the cost is one flag; the cost of missing a
decision recorded only in a comment is propagating a wrong assumption.
