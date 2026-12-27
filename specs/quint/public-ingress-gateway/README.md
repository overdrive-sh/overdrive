# Quint specification: public ingress gateway (public-ingress-gateway)

Model-checked specification of the concurrent, ordered and crash-sensitive protocols the public-ingress-gateway
DESIGN pins (`.claude/rules/design.md` § "Concurrent protocols carry a model-checked Quint specification"), and the oracle
DISTILL's `quint-connect` drivers replay (`.claude/rules/testing.md` § "Quint conformance"). Design text:
`docs/feature/public-ingress-gateway/feature-delta.md` § "Wave: DESIGN / [REF] Formal protocol model".

Scope: only the interleavings a prose review cannot enumerate. Route+key coherence, bind gating,
last-usable key preservation, identity-loss unbind, cold-boot order and shutdown ordering are single-task sequential
rules and are DISTILL seeded-sim or unit obligations, not modelled.

Every module is a state machine (state variables, `init`, `step`) with named runs for its critical scenarios; every
run is listed in `checks.toml` (`backend = "evaluator"`). Each design decision has one hazard instance in `hazard/`
(the decision's rule switched off through `OFF`), `expect = "violation"`.

Run (metal host, never a local build): `cargo xtask metal run -- cargo xtask quint typecheck`, then
`cargo xtask metal run -- cargo xtask quint check --subsystem specs/quint/public-ingress-gateway [--name <check>] [--ci]`
(`--subsystem` also accepts the bare directory name `public-ingress-gateway`; a value containing `/` is taken as a path).
Evidence of the last recorded run: `evidence/` (written only by `--record`, which re-runs only stale checks unless given `--full`; `cargo xtask quint verify-evidence --subsystem
public-ingress-gateway` fails when it no longer matches the specs).

## Modules, decisions, scenario -> named run

| Module | Decision | Safety invariants (`Safety`, TLC exhaustive on `*_ok`) | Named runs (main `*_conf`) |
|---|---|---|---|
| `gateway_identity.qnt` | ADR-0225 | `HoldImpliesAudit`, `StaleEpochNeverHolds`, `DisabledSlotIsEmpty` | `issue_hold` (happy path), `reissue_near_expiry`, `disable_races_inflight_issue`, `audit_failure_no_hold`, `restart_reissue` |
| `gateway_application.qnt` (drain, supersession, failed candidate) | ADR-0222; R-65 / Gate G-1 failed-candidate rule | `DrainRetainsUntilLeasesZero`, `SupersededResultNeverRestores`, `FailedCandidateNotRestaged` | `replace_valid` (supersede, drain, retire), `route_withdraw_drain`, `late_probe_after_supersession` (a superseded staged gate result is discarded), `failed_candidate_not_restaged` (a failed Route generation is not re-staged until the Route changes), `restart_owner_ends_connections_and_restages` (an owner restart ends every connection, empties every generation, clears the failed record, keeps the Route and the gid numbering, and the successor stages afresh) |
| `selection_receipt.qnt` | ADR-0232, ADR-0233, ADR-0344, ADR-0346, ADR-0347, ADR-0421 (supersede ADR-0234, ADR-0241; context ADR-0228, ADR-0242, ADR-0248; see below) | `IdentityReadableOnlyAfterCommit`, `AssociationFollowsProgrammedWorkload`, `ReceiptMatchesIntent`, `NoResidueAfterCleanup`, `RollbackPreservesPriorGeneration`, `EmptyIsNoBackend`, `ReverseNatKeyOneVip` (R-59), `NoAssociationWithoutGeneration` (ADR-0421) | `commit_then_select`, `replacement_reuses_backend_id`, `serve_restart_replacement` (S-PIG-71), `different_workload_takeover`, `departure_retires_the_association` (ends with the departed id absent from `ident` and a fresh id at the re-programmed endpoint), `reverse_nat_conflict_rejected`, `restart_destroys_receipts` (conformance-bound, `receipt_conf`); `abandoned_reservation_rolled_back`, `receipt_waits_for_publish_guard` (evaluator-only on `receipt_ok`, not replayed) |
| `relay_exchange.qnt` (conformance target) | ADR-0239 (context ADR-0245, ADR-0246, ADR-0247, ADR-0253, ADR-0254) | `NoBytePastMessageBoundary` | `exchange_cl_keepalive`, `early_response_closes`, `drain_with_inflight_body`, `half_close_after_request_read`, `upstream_close_mid_body_aborts`, `close_delimited_clean_end`, `public_close_mid_request_aborts` (main `relay_conf`) |

ADR-0228 is a single-owner rule (one dataplane owner), so it has no concurrent protocol and no hazard. ADR-0248 (ledger order) is a
single-task sequential connector rule covered by the seeded invariants S-PIG-37 and S-PIG-53; it is not modelled. ADR-0242's outcome
table is context for the receipt module, not a separate decision with a hazard.

## Hazards (one per decision)

| Decision | Hazard (OFF switch -> main) | Invariant that fails |
|---|---|---|
| ADR-0225 | `noEpochCheck` -> `identity_bugNoEpochCheck` | `StaleEpochNeverHolds` |
| ADR-0222 | `retireWhileLeased` -> `app_bugRetireWhileLeased` | `DrainRetainsUntilLeasesZero` |
| R-65 (G-1) | `restageFailed` -> `app_bugRestageFailed` | `FailedCandidateNotRestaged` |
| Owner restart | `restartKeepsLeases` -> `app_bugRestartKeepsLeases` | `DrainRetainsUntilLeasesZero` |
| ADR-0233 | `publishEarly` -> `receipt_bugPublishEarly` | `IdentityReadableOnlyAfterCommit` |
| ADR-0347 (R-C, re-association of the live id) | `staleAssoc` -> `receipt_bugStaleAssoc` | `AssociationFollowsProgrammedWorkload` |
| ADR-0232 | `takeAny` -> `receipt_bugTakeAny` | `ReceiptMatchesIntent` |
| ADR-0421 | `keepDeparted` -> `receipt_bugKeepDeparted` | `NoAssociationWithoutGeneration` |
| ADR-0239 | `relayPastBoundary` -> `relay_bugRelayPastBoundary` | `NoBytePastMessageBoundary` |

## Validation budget

See the header of `checks.toml` (single home).

## Abstraction

- Time is the injected SimClock (`now`, bounded); TTL/RENEW abstract the reused workload SVID half-life policy.
- `gateway_identity`: one slot, epoch-checked Issue Actions, a synchronous clear at disable (`disable_after_drain` =
  `begin_disable`, no waiting disable, no Drop Action), audit row written before the hold, volatile slot, durable audit rows. Environment actions: `audit_fail`, `advance_time`, `restart`.
- `gateway_application`: an admission object is `{gid, rg}` (generation id, Route generation); gateway-local gate result (`probe_result`) per
  staged token; leases are per-generation connection counts. A result for a superseded or discarded token changes
  nothing. Route activation does not depend on backend health or backend authentication: `probe_result` is the
  gateway-local gate verdict only (gateway identity usable, relay and sentinel connect probes, identity ensure_current, gate deadline, listener bind),
  and the model has no backend variable. `route_declare` is the owner's observation of a Route change; the owner
  records a failed candidate by its Route generation (`failed_rg`) and does not re-stage it until `route_declare`
  (or `route_withdraw`, which ends the Route) clears it. A result for a candidate whose Route the owner has not yet
  observed superseded may promote it (equivalent to the Route committing just after promotion); once observed, the
  result is discarded.
- `selection_receipt`: two Service keys, two guest addresses, two WORKLOAD identities (R-A: the dataplane never sees an
  allocation; a replacement allocation of a workload is a byte-identical `Backend`), <= 2 gateway sockets, backend sets drawn
  from a six-entry catalogue. The allocator memo is keyed by the endpoint only (R-C): a different workload at a memoised endpoint keeps the BackendId and re-associates it. `OneIdPerEndpoint` is not
  a separate invariant: it holds by the map type of the memo (one BackendId per endpoint), so it would be vacuous. The ghost `g.prog` records, per BackendId, the workload most recently committed for it. `receipt_ok` (exhaustive) bounds accepted `update_service` calls at 2 (`MAXUPD`), which also hosts the
  two evaluator-only runs (`abandoned_reservation_rolled_back` needs two accepted updates); `receipt_conf` bounds them at
  3 (`serve_restart_replacement` needs three: the apply, then the boot-resync apply and the replacement apply after `restart`); a rejected update changes
  nothing and is not counted. Post-commit orphan-cleanup debt and its retry are not modelled: no invariant depends on it.
- ADR-0421 (a BackendId's association retires with the id): in `update_apply` the ids of the Service's prior generation that no generation of the new outer map names (`departedIds`) leave `ident` and the ghost `g.prog` in the same step that releases their memo entries (`gcMemo`); in the phased path `commit` drops them from `g.prog` and `publish` from `ident`; `rollback` retires nothing. `read_identity` is enabled only while `ident` holds the selected id: a read of a retired id is the port's `BackendIdentityMissing`, not a model step; the run `departure_retires_the_association` ends on the state where the departed id is absent from `ident`, so the conformance driver can replay it. The earlier epoch fence was rejected by the user and is not modelled. Execution model: one `update_service` call is one atomic unit of work of the owner (it runs under the `service_apply_commit` write guard with no `.await`), which `update_apply` fuses; `settle_cleanup` (the BACKEND_MAP sweep, which releases no memo) is part of that unit. Cleanup deferral after a failed BACKEND_MAP removal (P-33) is not modelled, and the model retires the association and the memo together at the commit, as the implementation does.
- Boot ordering of the persisted `service_backends` rows against guest-address reissue after a serve restart is not modelled here; it is tracked by GH #424 (proposed direction ADR-0423), and SR-2 (a restart empties the pool, the allocator memo and every association together) is the only restart assumption this model makes.
- Model-only variables (the driver does not project them): see each file's header (`staged`, `inflight`, `leases`;
  identity `now`, ghosts; application `next_gid`, `route_on`, `route_gen`, `failed_rg`; receipt `outer`, `resv`, `infl`, `guard`, `ckey`, `memo`, `next_bid`, `taken`, `g`; `conf_step`).
  The single classification of every variable (projected accessor, port-return check, or model-only, with the value
  mappings) is in feature-delta "Formal protocol model", modules `gateway_application` and `selection_receipt`.
- `NoAllocationIdentity` and `AtMostOneHeld` are not modelled: both are type-level facts (the slot is keyed by node and is an `Option`, ADR-0225).

## Assumptions and discharging items

| Id | Assumption | Discharged by |
|---|---|---|
| A-K1 | The outer `SERVICE_MAP` slot replacement is atomic for the hook's lookup (`commit`). | V-GW-1, existing atomic-swap Tier-3 (`.claude/rules/testing.md`) |
| A-K2 | The pre-connect `SO_COOKIE` equals the cookie the hook reads (the intent key in `open`/`kernel_connect`). | V-GW-5 HELD (10/10 plain, 10/10 prepared, 7.0.0-38; `net/core/sock.c:2109-2113`, `net/core/filter.c:5151-5154 @ v7.0`) |
| A-K3 | A socket created by a `serve` task lies in the attach cgroup subtree (the hook fires for gateway sockets). | V-GW-2 HELD plus source: `cgroup_sk_alloc`, `kernel/cgroup/cgroup.c:7420-7431`, called from `net/core/sock.c:2330`; `connect4` runs against the socket cgroup (`kernel/bpf/cgroup.c:1694 @ v7.0`); end to end by AT-PIG-E2E-1 |
| A-3 | Every Service backend address lies in the guest prefix. | ADR-0190 consequence; GH #317 |
| GI-1 | `issue_and_audit` is the existing CA issue+audit path; an audit failure leaves no held material. | `audit_failure_no_hold` run replayed against the production path with a failing Sim ObservationStore write (S-PIG-51 / `ca_issuance` tests) |
| GI-2 | The injected clock is monotonic. | `SimClock` contract (unit) |
| GA-1 | The gateway-local gate result (`probe_result`) is delivered at most once per staged token. | The probe owner's unit-level test: completing a staged probe twice leaves the second ignored |
| SR-1 | The hook writes exactly one receipt per registered cookie and none for an unregistered one. | S-PIG-50 and the Tier-3 V-GW-1 run (control (d): `receipt=None` for an unregistered cookie) |
| SR-2 | `restart` empties the Service maps, memo, receipts and applied associations with the dataplane instance. | Source: `EbpfDataplane::new_with_pin_dir` (`crates/overdrive-dataplane/src/lib.rs:430-454`), allocator memo (`allocators/backend_id.rs:9-18`); DISTILL `restart_destroys_receipts` replay plus Tier-3 503-until-rehydrated check |

GA-2 (a lease is released exactly once) is dropped as an obligation: the lease is an RAII guard.

## Selection receipt conformance (D-PASS7-2)

The conformance owner is the real `EbpfDataplane` on native metal. `receipt_conf` therefore models only what that owner
can be driven through: the fused `update_apply` (update_begin; commit(true); publish), `update_rejected_rnat` (R-59 ReverseNatConflict; the only rejection: `update_service` never returns an identity error, R-C), `open`,
`kernel_connect_det` (no `pick`; empty and singleton healthy backend sets only), `take` with r == c, `read_identity`,
`cleanup`, `restart` (the `idle` stutter is excluded from `receipt_conf`). The results of `take` and `read_identity` are checked from the port returns, not projected;
the projected state is `identity[id]`, the intent count and the receipts per cookie (`live_receipts()`, R-33). The allocator releases a memo entry in the commit that retires its id (including an empty-set commit) and never recycles a number; `replacement_reuses_backend_id` pins the empty-set tail (memo released, the departed id's association retired, counter not recycled) (R-38, ADR-0421); `different_workload_takeover` pins that a different workload at a memoised endpoint re-associates the endpoint's BackendId (memo unchanged, counter not advanced), and that a receipt taken before the takeover and read after it resolves the new workload. The fine-grained phases and rollback live in
`receipt_ok` (exhaustive safety, and the two evaluator-only runs `abandoned_reservation_rolled_back` and
`receipt_waits_for_publish_guard`); they need a pause/fault seam the real owner lacks and are not conformance-replayed (R-36, P-32).

The pinned conformance projection (model variable to owner accessor) and the action-to-driving-port table for
`receipt_conf` live in one place: `docs/feature/workload-spiffe-identity/feature-delta.md` § "Formal protocol model".

Assumption A-WL (R-A): the control plane supplies the workload identity on every `Backend`; two allocations of one workload present equal identities. Discharged by the ADR-0344/0347 identity-derivation tests, not by this model.

## Relay (`relay_exchange.qnt`, conformance target)

`relay_exchange.qnt` is the CONFORMANCE TARGET: the pure `ExchangeMachine` over one connection (Public leg P keep-alive,
per-exchange Upstream leg U, one request per upstream connection). Phases: Idle -> Relay -> Idle (reuse) or Closed; there
is no Done phase, `conclude` (`finish()`) goes straight to Idle when `reusableOf` holds and otherwise to Closed. Atomic
body units, full-duplex exchange (the response may start before the request body ends), close-delimited responses,
the keep-alive reuse rule, close_notify and drain are modelled. Chunk framing and kTLS record framing/KeyUpdate are NOT
modelled: chunk framing is covered by property tests only (ruling 19), and the gateway never originates a KeyUpdate (ADR-0250).
Every named run is `#[quint_test]`-replayable. Bounds: 2 units, 2 exchanges per connection.

The action -> `ExchangeMachine` call table and the variable -> owner accessor table live ONLY in feature-delta
"Pinned observable projection for Quint conformance"; they are not repeated here. Model-only, not projected: `exch`,
`overread` (ghost for `NoBytePastMessageBoundary`), `ud_units`, `conf_step`. Upstream close before the head and
`force_abort` have no named run; they stay seeded-sim obligations.

The keep-alive reuse rule (a reused Idle always follows a complete, Length-delimited message) is the `conclude` guard
`reusableOf`; the named runs pin it through `expect` on `reusableOf`, so it carries no separate invariant. The decision's
hazard is `relayPastBoundary` (ADR-0239).

## Stutter and owner-autonomous steps (ruling 7)

The `idle` stutter exists only in the exhaustive mains (`identity_ok`, `app_ok`, `receipt_ok`,
`relay_ok`); each conformance main (`*_conf`) guards it with `not(REC)`, so no conformance step maps to "no call". In
`gateway_application.qnt`, `stage` and `retire` remain explicit steps; they are owner-autonomous (the owner performs
them itself and the driver yields until idle and asserts the postcondition via `application_status()`).

## Owner restart and the trace modules (dst-seed-exploration)

`restart_owner` is one environment event of the gateway: the old owner's `GatewayHandle::shutdown` plus the
successor's composition. Guard `noPendingRetire`; effect: `staged`, `current`, `draining` and `inflight` empty, every lease
zero, `failed_rg = 0`; `route_on`, `route_gen` and `next_gid` unchanged (the Route stays in intent and the gid numbering
continues). It is the `ConfStep` variant `restart_owner`. No crash restart is modelled. Execution model: one atomic step is
the whole shutdown, whose internal order the world cannot observe, so it is not split into `route_withdraw` plus `retire`.

`app_trace` (in `app_trace.qnt`) and `vol_trace` (in `../node-local-volume/vol_trace.qnt`) are the trace modules, each a file of one module beside the spec it wraps, importing it with a single `import ... .* from "./<spec>"` and declaring no `step`:
the instance the generated trace chunks import, one `t_<Name>` wrapper per mapped action (Quint imports are not
transitive), `start_trace` and the projection def. They add no invariant and no check; `cargo xtask quint typecheck`
covers them. No model check imports them, so editing one re-keys no check.

Assumptions A-K4, A-K5 and A-K6 and their discharging items: feature-delta "Assumptions and their discharging items".
