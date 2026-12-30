# Spike gate decisions — restart-history-across-replacement

## V-10 — a live VM always has its supervision claim and its cgroup scope (ADR-0440)

**Gate: PROMOTE** (2026-12-30). V-10 held on native metal, kernel `7.0.0-48-generic`, real `VmDriver` and Cloud Hypervisor v56.0.0. Findings: `findings-lost-execution.md`; probe and logs: `spike-scratch/restart-history-lost-execution/increment-a/`.

Conditions carried into DISTILL and DELIVER:

- restate the V-10 premise as the two measured facts (claim held until `release_supervision` after the terminal-write attempt; a live VMM's scope cannot be removed);
- the reclamation executor's row re-read is mandatory and gets a test;
- the `KilledNotReaped` interval is guarded at layer 2 and was code-read, not produced;
- a `serve` crash window and a real store write failure were not produced.
