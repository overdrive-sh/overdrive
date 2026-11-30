# Slice 04: always the live instance, only declared ports

Story: US-OTT-4. Job: J-OPS-007. Persona: Ana Moreno.

## Learning hypothesis

If the tunnel is selected and dialled by allocation (newest Running allocation, or `--alloc`), then after any restart Ana lands on the new instance and never on a stale address or another workload's VM, and undeclared ports and non-VM workloads are refused distinctly; disproved if any post-restart tunnel reaches a non-current instance.

## Goal

After `overdrive workload restart herdr-box`, `ssh herdr-box` reaches the new instance; `overdrive tunnel herdr-box 5900` and a tunnel to a non-VM workload are refused with clear messages.

## In scope

- A tunnel opened after an instance replacement lands on a current Running instance of the named Service, never a stale or reassigned address (D8).
- Undeclared port refusal naming the declared ports (D6).
- Non-VM workload refusal (D6).
- The selection rule (newest Running allocation of the workload on this node, stated in the verb's help) and `--alloc <id>` pinning (a replaced or unknown pin is refused). A node never places two replicas of one Service, so the production-drivable case is the restart landing on the new instance; multi-row selection is proven by pure-function tests.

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

Post-restart tunnel on the new instance; undeclared-port and non-VM refusals distinct; selection rule deterministic and documented, `--alloc` pins.

## DESIGN decisions this slice needs (approved 2026-11-29)

DD-6 (dial by allocation, selection, stale-address hazard), DD-7 (any declared listener; no spec field), DD-9 (owner by-address dial atomicity, placed with the first slice that touches the owner dial).

## Dependencies

Slice 01; `workload restart` exists. V4 ran in DESIGN.

## KPIs

K5, K7.

## Effort

About 1 day.
