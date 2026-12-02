# RCA: `service-kind-vm-workloads/service.toml` crash-loops with exit 101 under its TCP startup probe

Date: 2026-12-02. Investigator: Rex (troubleshooter). Repo HEAD `8fb9f82d6`, native metal `ubuntu@151.115.99.251`, kernel `7.0.0-44-generic`, `substrate=native`.
Known issue: none. Searched `gh issue list --state all` for "broken pipe tcp probe guest example", "e08-server", "tcp probe reset linger guest dial": no hits. ADR-0173 (§ reset fidelity) documents the mechanism below as intended behaviour.

## 1. Symptom

`examples/service-kind-vm-workloads/service.toml` (`service-vm-e08`, guest binary `e08-server`) deployed under `overdrive serve`: every allocation ends `Failed ... crashed (exit Some(101), signal None)` about 1 s after READY, while the probe table still shows `startup probe[0] tcp 0.0.0.0:18081 last=pass` and `readiness probe[0] http ... last=pass` for each allocation. Seen in E16 attempt-2 (`evidence/attempt-2/03-serve-1.out`, alloc `alloc-service-vm-e08-0`) and in the forwarder-audit RCA (§ 4.3 "Case B"). Capture agent's hypothesis ("guest panics after the probe drops its connection") is confirmed.

## 2. Evidence (this RCA, run `d69d804154a27f812991a39f`, `run-example.sh run healthy`)

Guest console, preserved while the VM was alive (`/srv/vm/rca-exit101/console-alloc-service-vm-e08-0.log` on the box; the run dir is deleted at cleanup):

```
overdrive-init: beacon boundary tx READY
overdrive-init: beacon boundary rx EXEC

thread '<unnamed>' (77) panicked at .../examples/service-kind-vm-workloads/guest_server.rs:75:32:
write raw guest response: Os { code: 32, kind: BrokenPipe, message: "Broken pipe" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

Alloc 3 shows the follow-on (raw thread dead, `main`'s `raw.join().expect(...)` panics, PID 1 exits, VM powers off):

```
thread 'main' (76) panicked at .../guest_server.rs:153:16:
raw listener thread remains live: Any { .. }
overdrive-init: group-complete elapsed_ms=1028
overdrive-init: poweroff-requested elapsed_ms=1029
```

Describe output after the run: allocs `-0` ... `-5` all `crashed (exit Some(101))`; the probe lines keep reporting `last=pass`, because the probe's dial succeeds before the guest dies. Serve log of the E16 capture, same ordering (UTC 12:57:49): the probe dials 18080 and 18081 (`purpose="probe"`, `result=Ok(GuestStream ...)`), then `kind="host_dial" cause="stream_dropped"` at `.280274`, then `peer_eof`, and the VMM is reaped at `.369` (about 90 ms later).

### Population comparison (same guest binary, same host, same serve)

| Run | Probe | Result |
|---|---|---|
| `service.toml` | startup TCP 18081 (dial then drop) plus readiness HTTP 18080 | crash loop, exit 101, panic at `guest_server.rs:75` |
| `http-vm-204.toml` (run `5c65def79f6c5957c92bbf73`, `run case ... stable`) | startup HTTP `/ready` on 18080 (full request/response) | `Service ... is stable`, alloc `Running`, `Restarts 0`, probe `last=pass` |

The HTTP readiness probe on 18080 in `service.toml` is not the trigger (the control run exercises the same HTTP server code); the difference is the TCP dial-and-drop on the raw listener.

## 3. Hypotheses

| # | Hypothesis | Predicted | Falsified if | Verdict |
|---|---|---|---|---|
| H1 | Guest binary panics when the TCP probe drops its connection | guest console shows a panic in `serve_raw` | no panic text / different exit cause | CONFIRMED (panic at `guest_server.rs:75:32`, EPIPE) |
| H2 | Readiness HTTP probe also crashes the server | same panic with only an HTTP probe | `http-vm-204` stays up | REFUTED (stable, Running) |
| H3 | Product/driver/guest-network defect (the VM is killed from outside) | exit not from guest program | guest console shows its own panic and `poweroff-requested` from init | REFUTED |
| H4 | Environment (stale guest image, module mismatch) | boot failure, not exit 101 | READY accepted, panic is in program source | REFUTED (the `-38` vs `-44` module mismatch of the forwarder-audit RCA Case A is a different failure) |

## 4. Root cause

Five whys:

1. Why exit 101? `serve_raw` panics: `stream.write_all(BODY).expect("write raw guest response")` returns EPIPE (`examples/service-kind-vm-workloads/guest_server.rs:75`). The spawned thread dies and `main`'s `raw.join().expect(...)` (`:153`) panics, so PID 1's workload ends 101.
2. Why EPIPE? The accepted guest socket was already reset. The server ignores the read result (`let _ = stream.read(...)`, `:74`) and writes unconditionally to a peer that has gone.
3. Why reset? The startup TCP probe dials the guest and drops the stream without sending anything (`crates/overdrive-worker/src/probe_runner/mod.rs:613-623`, `Ok(Ok(stream)) => { drop(stream); ProbeOutcome::Pass }`). A host-opened flow dropped with a direction open ends as `StreamDropped` (`crates/overdrive-control-plane/src/guest_network/flow_owner.rs:817-819`), is not `ForwardOutcome::Completed`, so the guest owner does not clear linger (`crates/overdrive-init/src/guest_flow/owner.rs:727`) and the guest-side socket, created with `SO_LINGER {on, 0}` (`crates/overdrive-init/src/guest_flow/kernel_io.rs:673`, `set_linger(..., true)`), closes with RST toward the application. ADR-0173 states this is intended: abort/reset fidelity across the vsock flow.
4. Why was it not caught? The example guest was written and its evidence captured (E08/E13/E14, last approved 2026-09-15, `fb3eaae6c`) when TCP probes were host `connect()`+close (a FIN; a first write after FIN succeeds). The probe was re-routed through the guest flow owner in `7105b5807` (2026-10-27, "shared guest network density cut", Step 12-01, which added `drop(stream)` on the guest-dial path) on top of the guest transport `2f92c925d` (2026-10-24, which added the linger-reset pair sockets). Neither commit re-ran the E08 `healthy` journey; no test runs `service.toml` after the cut.
5. Why is the example fragile? It treats any I/O error on the accepted connection as fatal (`.expect` on `write_all`, `accept`, `read`) although the example's own startup probe is exactly a connect-and-close client.

Root cause: an example-program bug (the guest server panics on a client that connects and closes) exposed by a deliberate platform behaviour change (TCP probes now dial through the guest flow and a dropped stream is a guest-visible reset, ADR-0173). It is not a serve/driver/guest-network defect. The same guest also panics for any real peer that connects and resets, so the example is wrong independent of the probe.

Reach through production: yes, `overdrive serve` + `overdrive deploy service.toml`, reproduced 1/1 here and in two earlier sessions; it is a deliberate example-owned configuration, not a test seam.

Introducing commit: `7105b5807` (probe dial through guest owner plus drop), enabled by `2f92c925d` (linger-reset guest sockets). The guest source itself (`guest_server.rs`) is unchanged since `2d330816c` (2026-09-15).

## 5. Fix

Simplest correct (example only): make `serve_raw` and the other listener loops tolerate per-connection I/O errors, e.g. in `guest_server.rs:70-76` replace the unconditional `write_all(...).expect(...)` with `let _ = stream.write_all(BODY);`, and replace `.expect("accept raw connection")` / the HTTP `read`/`write` expects (`:72`, `:107`, `:87-88`, `:110-118`) with `match`/`continue` so a bad connection never takes the process down. Then re-run `run-example.sh run healthy` (expect Stable, `Restarts 0`, client `Succeeded`) and the E16 no-volume population.

Alternatives:
- Probe side (product): send nothing but drain and `shutdown(Write)` before dropping so the guest sees FIN. Rejected as default: ADR-0173 deliberately preserves reset fidelity, and a probe that closes cleanly would hide guest handling of resets.
- Switch `service.toml` to an HTTP startup probe like `http-vm-204.toml`. Works (control above) but leaves the server fragile against any reset peer.

Detection: add `run-example.sh run healthy` (or a stripped `service.toml` case) to a metal lane so example guests are exercised after probe-path changes; the crash is visible only on native metal (guest console), and was masked by `last=pass` in `describe`.

## 6. Confidence and state

Confidence high for the mechanism (panic text, line, control population, source path agree). The exact RST-vs-FIN wire step is source-supported (linger `{1,0}` plus non-Completed end) and not captured on the wire; a confirming probe would be `tcpdump` in the guest netns on 18081. Box state: example materialization removed by its own cleanup (`teardown deltas ... all 0`), no cloud-hypervisor or serve processes, VG `overdrive` unchanged (one 1 GiB LV `ovd-b360d226...`), console copier stopped; captures remain under `/srv/vm/rca-exit101/` (root-owned, readable).
