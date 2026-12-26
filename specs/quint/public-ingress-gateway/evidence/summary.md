# Quint evidence — `public-ingress-gateway`

Written by `cargo xtask quint check --subsystem public-ingress-gateway --record`; do not edit. `cargo xtask quint verify-evidence --subsystem public-ingress-gateway` checks it against the specs.

| | |
|---|---|
| Result | 40 of 40 check(s) matched `expect` |
| Run | `3105776-1798305341.244`, 2026-12-26T17:15:41.243845888Z → 2026-12-26T17:15:51.335721472Z |
| Jobs | 64 |
| Carried over | 31 check(s) were not re-run by this run: their inputs are unchanged since the run named in their `run_id` in summary.json |
| Git | `44ec76098a961705a4122a2434911571c43bebc3` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| identity-safety-tlc | gateway_identity.qnt | identity_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 6.9 | 0.0 | 6.9 |  |
| identity-run-issue-hold | gateway_identity.qnt | identity_conf | run `issue_hold` | evaluator | run | holds | holds | PASS | 1 | 1.5 | 0.0 | 1.5 |  |
| identity-run-reissue-near-expiry | gateway_identity.qnt | identity_conf | run `reissue_near_expiry` | evaluator | run | holds | holds | PASS | 1 | 1.3 | 0.0 | 1.3 |  |
| identity-run-disable-races-inflight-issue | gateway_identity.qnt | identity_conf | run `disable_races_inflight_issue` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| identity-run-audit-failure-no-hold | gateway_identity.qnt | identity_conf | run `audit_failure_no_hold` | evaluator | run | holds | holds | PASS | 1 | 1.3 | 0.0 | 1.3 |  |
| identity-run-restart-reissue | gateway_identity.qnt | identity_conf | run `restart_reissue` | evaluator | run | holds | holds | PASS | 1 | 1.5 | 0.0 | 1.5 |  |
| identity-hazard-no-epoch-check | hazard/gateway_identity_hazards.qnt | identity_bugNoEpochCheck | invariant `StaleEpochNeverHolds` | tlc | exhaustive | violation | violation | PASS | 1 | 6.6 | 0.0 | 6.6 | [traces/identity-hazard-no-epoch-check.txt](traces/identity-hazard-no-epoch-check.txt) [traces/identity-hazard-no-epoch-check.tlc.txt](traces/identity-hazard-no-epoch-check.tlc.txt) |
| application-safety-tlc | gateway_application.qnt | app_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 8.8 | 0.0 | 8.8 |  |
| application-run-replace-valid | gateway_application.qnt | app_conf | run `replace_valid` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| application-run-route-withdraw-drain | gateway_application.qnt | app_conf | run `route_withdraw_drain` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| application-run-late-probe-after-supersession | gateway_application.qnt | app_conf | run `late_probe_after_supersession` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| application-run-failed-candidate-not-restaged | gateway_application.qnt | app_conf | run `failed_candidate_not_restaged` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| application-run-restart-owner-ends-connections-and-restages | gateway_application.qnt | app_conf | run `restart_owner_ends_connections_and_restages` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| application-hazard-retire-while-leased | hazard/gateway_application_hazards.qnt | app_bugRetireWhileLeased | invariant `DrainRetainsUntilLeasesZero` | tlc | exhaustive | violation | violation | PASS | 1 | 9.3 | 0.0 | 9.3 | [traces/application-hazard-retire-while-leased.txt](traces/application-hazard-retire-while-leased.txt) [traces/application-hazard-retire-while-leased.tlc.txt](traces/application-hazard-retire-while-leased.tlc.txt) |
| application-hazard-restage-failed | hazard/gateway_application_hazards.qnt | app_bugRestageFailed | invariant `FailedCandidateNotRestaged` | tlc | exhaustive | violation | violation | PASS | 1 | 9.3 | 0.0 | 9.3 | [traces/application-hazard-restage-failed.txt](traces/application-hazard-restage-failed.txt) [traces/application-hazard-restage-failed.tlc.txt](traces/application-hazard-restage-failed.tlc.txt) |
| application-hazard-restart-keeps-leases | hazard/gateway_application_hazards.qnt | app_bugRestartKeepsLeases | invariant `DrainRetainsUntilLeasesZero` | tlc | exhaustive | violation | violation | PASS | 1 | 9.6 | 0.0 | 9.6 | [traces/application-hazard-restart-keeps-leases.txt](traces/application-hazard-restart-keeps-leases.txt) [traces/application-hazard-restart-keeps-leases.tlc.txt](traces/application-hazard-restart-keeps-leases.tlc.txt) |
| receipt-safety-tlc | selection_receipt.qnt | receipt_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 332.1 | 0.0 | 332.1 |  |
| receipt-run-commit-then-select | selection_receipt.qnt | receipt_conf | run `commit_then_select` | evaluator | run | holds | holds | PASS | 1 | 3.7 | 0.0 | 3.7 |  |
| receipt-run-abandoned-reservation-rolled-back | selection_receipt.qnt | receipt_ok | run `abandoned_reservation_rolled_back` | evaluator | run | holds | holds | PASS | 1 | 3.7 | 0.0 | 3.7 |  |
| receipt-run-replacement-reuses-backend-id | selection_receipt.qnt | receipt_conf | run `replacement_reuses_backend_id` | evaluator | run | holds | holds | PASS | 1 | 3.7 | 0.0 | 3.7 |  |
| receipt-run-serve-restart-replacement | selection_receipt.qnt | receipt_conf | run `serve_restart_replacement` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| receipt-run-different-workload-takeover | selection_receipt.qnt | receipt_conf | run `different_workload_takeover` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| receipt-run-departure-retires-the-association | selection_receipt.qnt | receipt_conf | run `departure_retires_the_association` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| receipt-run-reverse-nat-conflict-rejected | selection_receipt.qnt | receipt_conf | run `reverse_nat_conflict_rejected` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| receipt-run-receipt-waits-for-publish-guard | selection_receipt.qnt | receipt_ok | run `receipt_waits_for_publish_guard` | evaluator | run | holds | holds | PASS | 1 | 3.7 | 0.0 | 3.7 |  |
| receipt-run-restart-destroys-receipts | selection_receipt.qnt | receipt_conf | run `restart_destroys_receipts` | evaluator | run | holds | holds | PASS | 1 | 3.7 | 0.0 | 3.7 |  |
| receipt-hazard-publish-early | hazard/selection_receipt_hazards.qnt | receipt_bugPublishEarly | invariant `IdentityReadableOnlyAfterCommit` | tlc | exhaustive | violation | violation | PASS | 1 | 14.6 | 0.0 | 14.6 | [traces/receipt-hazard-publish-early.txt](traces/receipt-hazard-publish-early.txt) [traces/receipt-hazard-publish-early.tlc.txt](traces/receipt-hazard-publish-early.tlc.txt) |
| receipt-hazard-stale-assoc | hazard/selection_receipt_hazards.qnt | receipt_bugStaleAssoc | invariant `AssociationFollowsProgrammedWorkload` | tlc | exhaustive | violation | violation | PASS | 1 | 28.4 | 0.0 | 28.4 | [traces/receipt-hazard-stale-assoc.txt](traces/receipt-hazard-stale-assoc.txt) [traces/receipt-hazard-stale-assoc.tlc.txt](traces/receipt-hazard-stale-assoc.tlc.txt) |
| receipt-hazard-rnat-share | hazard/selection_receipt_hazards.qnt | receipt_bugRnatShare | invariant `ReverseNatKeyOneVip` | tlc | exhaustive | violation | violation | PASS | 1 | 22.1 | 0.0 | 22.1 | [traces/receipt-hazard-rnat-share.txt](traces/receipt-hazard-rnat-share.txt) [traces/receipt-hazard-rnat-share.tlc.txt](traces/receipt-hazard-rnat-share.tlc.txt) |
| receipt-hazard-take-any | hazard/selection_receipt_hazards.qnt | receipt_bugTakeAny | invariant `ReceiptMatchesIntent` | tlc | exhaustive | violation | violation | PASS | 1 | 16.4 | 0.0 | 16.4 | [traces/receipt-hazard-take-any.txt](traces/receipt-hazard-take-any.txt) [traces/receipt-hazard-take-any.tlc.txt](traces/receipt-hazard-take-any.tlc.txt) |
| receipt-hazard-keep-departed | hazard/selection_receipt_hazards.qnt | receipt_bugKeepDeparted | invariant `NoAssociationWithoutGeneration` | tlc | exhaustive | violation | violation | PASS | 1 | 30.2 | 0.0 | 30.2 | [traces/receipt-hazard-keep-departed.txt](traces/receipt-hazard-keep-departed.txt) [traces/receipt-hazard-keep-departed.tlc.txt](traces/receipt-hazard-keep-departed.tlc.txt) |
| relay-safety-tlc | relay_exchange.qnt | relay_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 7.1 | 0.0 | 7.1 |  |
| relay-run-exchange-cl-keepalive | relay_exchange.qnt | relay_conf | run `exchange_cl_keepalive` | evaluator | run | holds | holds | PASS | 1 | 1.5 | 0.0 | 1.5 |  |
| relay-run-early-response-closes | relay_exchange.qnt | relay_conf | run `early_response_closes` | evaluator | run | holds | holds | PASS | 1 | 1.3 | 0.0 | 1.3 |  |
| relay-run-drain-with-inflight-body | relay_exchange.qnt | relay_conf | run `drain_with_inflight_body` | evaluator | run | holds | holds | PASS | 1 | 1.3 | 0.0 | 1.3 |  |
| relay-run-half-close-after-request-read | relay_exchange.qnt | relay_conf | run `half_close_after_request_read` | evaluator | run | holds | holds | PASS | 1 | 1.6 | 0.0 | 1.6 |  |
| relay-run-upstream-close-mid-body-aborts | relay_exchange.qnt | relay_conf | run `upstream_close_mid_body_aborts` | evaluator | run | holds | holds | PASS | 1 | 1.3 | 0.0 | 1.3 |  |
| relay-run-close-delimited-clean-end | relay_exchange.qnt | relay_conf | run `close_delimited_clean_end` | evaluator | run | holds | holds | PASS | 1 | 1.5 | 0.0 | 1.5 |  |
| relay-run-public-close-mid-request-aborts | relay_exchange.qnt | relay_conf | run `public_close_mid_request_aborts` | evaluator | run | holds | holds | PASS | 1 | 1.5 | 0.0 | 1.5 |  |
| relay-hazard-relay-past-boundary | hazard/relay_exchange_hazards.qnt | relay_bugRelayPastBoundary | invariant `NoBytePastMessageBoundary` | tlc | exhaustive | violation | violation | PASS | 1 | 7.1 | 0.0 | 7.1 | [traces/relay-hazard-relay-past-boundary.txt](traces/relay-hazard-relay-past-boundary.txt) [traces/relay-hazard-relay-past-boundary.tlc.txt](traces/relay-hazard-relay-past-boundary.tlc.txt) |

## Inputs (sha256)

- `checks.toml` `7b580d129034e5871517ddf956f614fbc6d460e30fab79500cd6b55223f9c0cc`
- `gateway_application.qnt` `8d8901dde3b7d57098d677d0ca736f1df6c20fefac1b85a5f2d339d4841d002e`
- `gateway_identity.qnt` `72d5628c65cfe3ed0cd9a15f40e63e99fbf31b2fa842962aa10a80986e1138d7`
- `hazard/gateway_application_hazards.qnt` `07859274ca2584c0b6330945472d347860b67043de7f040150fbc7ea0cb2c708`
- `hazard/gateway_identity_hazards.qnt` `8f20fea9bd951d560500a55396dbebbaa261511c7a1381866d3876510200a253`
- `hazard/relay_exchange_hazards.qnt` `b4459b6534cb0f15548b0eb8f3e0fd80f7822e1845e2abb764219e123273f3b6`
- `hazard/selection_receipt_hazards.qnt` `04181999a649658bda33fdbbf8eaefadd2b5692e32df1f5a1604031a58d5a53f`
- `relay_exchange.qnt` `fbf429a5dceb87b2e9f32617f755f78fb4f22e176e9bb0b14fae321d109c6261`
- `selection_receipt.qnt` `b827897a82d026c645ad4bdfa56c530193bcd6369436444887528094562617c9`
