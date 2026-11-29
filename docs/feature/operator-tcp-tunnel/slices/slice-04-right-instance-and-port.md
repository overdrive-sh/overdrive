# Slice 04: always the live instance, only declared ports

Story: US-OTT-4. Job: J-OPS-006. Persona: Ana Moreno.

## Goal

After `overdrive workload restart herdr-box`, `ssh herdr-box` reaches the new instance; `overdrive tunnel herdr-box 5900` and a tunnel to a non-VM workload are refused with clear messages.

## In scope

- A tunnel opened after an instance replacement lands on a current Running instance of the named Service, never a stale or reassigned address (D8).
- Undeclared port refusal naming the declared ports (D6).
- Non-VM workload refusal (D6).
- A Service with several Running instances: deterministic documented choice; how the operator pins one is DESIGN Q5.

## Out of scope

Per-service authorization (#269). Load balancing across instances. Cross-node VMs (#317 unverified, see feature-delta). Live migration of an open tunnel to the new instance (an open tunnel ends per slice 03).

## Production entry points (D9)

Real `serve`, `deploy`, `overdrive workload restart` (ADR-0073), the verb. The instance identity is read from the guest (`boot_id`) in the EDD capture, and from the allocation identity in conformance. No hand-written allocation rows.

## Carpaccio taste tests

- End-to-end: restart, reconnect, observe the new instance.
- Demonstrable: `boot_id` before and after.
- Not infrastructure-only: operator sees a refusal or a new instance.
- Independent of 02 and 03; may ship before 03.
- Single outcome: the tunnel points where Ana means.

## Acceptance (from US-OTT-4)

Post-restart tunnel on the new instance; undeclared-port and non-VM refusals distinct; multi-instance choice deterministic and documented.

## DESIGN inputs (open)

Selection rule and `--alloc`-style pinning (Q5); research V4 (can `workload_addr` be re-leased between observation read and dial); whether undeclared-port refusal follows from "declared listener only" or needs an opt-in field (Q4).

## Dependencies

Slice 01; `workload restart` exists. Contract-shaping spike V4 in DESIGN.

## KPIs

K5, K7.

## Effort

About 1 day.
