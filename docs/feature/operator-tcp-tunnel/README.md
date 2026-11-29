# operator-tcp-tunnel

Operator TCP tunnel to a declared TCP listener of a running VM Service (`overdrive tunnel`), for SSH and herdr access.

- Source issue: overdrive-sh/overdrive#381
- Research: `docs/research/networking/operator-tcp-tunnel-comprehensive-research.md`
- Classification: new functionality, cross-cutting (CLI + operator API + guest stream dial), brownfield.
- Starting wave: DISCUSS.
- Mutation testing: none (project-wide disabled).

## User rulings (2026-11-29)

- Operator client-certificate verification is not enforced today (`crates/overdrive-control-plane/src/tls_bootstrap.rs:538`, `with_no_client_auth()`). The tunnel ships with today's auth posture; the "refused without a valid operator mTLS identity" criterion is a tracked limitation on #81, not delivered by this feature.
