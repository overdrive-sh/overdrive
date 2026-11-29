# Slice 03 — An opted-in deploy on a node that cannot nest fails with a named cause

> Feature: `nested-virtualization-for-vm-workloads`. Story: **US-NV-3**. Job: J-OPS-006. Builds on slice 01.

## Goal

An opted-in workload on a node that cannot provide nested virtualization never
reaches Running, and `workload describe` names why; plain workloads on that node
are unaffected.

## Learning hypothesis

An incapable node can be distinguished from a capable one in time to refuse
honestly. Falsified if the node's state cannot be observed before the guest starts
(the opted-in guest would boot without `/dev/kvm`), which would send DESIGN back
to question 2.

## Serve + deploy loop

`overdrive serve` on a node without exposed VMX/SVM (a Lima VM or the herdr box)
-> `overdrive deploy nested-probe.toml` -> `overdrive workload describe nested-probe`
shows a failure naming missing nested virtualization, never Running. `overdrive
deploy plain-probe.toml` on the same node reaches Running.

## Grounded producers of the state

- The node is itself a VM that does not receive VMX/SVM (a cloud instance, the herdr box, Lima).
- The node's KVM module has nested off through a wrong image configuration (Overdrive's own configuration, not foreign software).

## IN scope

- The named, honest outcome for the opted-in workload.
- Plain workloads unaffected.
- No guest started that was asked to nest and cannot.

## OUT of scope

- Multi-node placement by node capability (see Scope limitations in the feature-delta).
- A guest kernel lacking KVM on a capable node (DESIGN question 3 decides who reports it).
- Operator health conditions or alerting.

## Carpaccio taste tests

- End-to-end value: yes, the operator learns the cause from `describe`, not from a guest error.
- Thinnest: one incapable node, two workloads.
- Production data: the incapable state comes from a real node (Lima), not a fabricated flag.
- No test-only wiring: the node's state is observed by the production path.
- Dogfood moment: Ana tries it from the Lima VM she already has.

## Acceptance

AC-8 to AC-10 of US-NV-3.

## Dependencies

Slice 01. DESIGN question 2 (capability model, failure projection).

## Effort and reference class

About 2 days. Reference class: the existing named VM boot failures (kernel artifact
missing, confinement unavailable) and their `describe` rendering.

## Pre-slice spike

None.
