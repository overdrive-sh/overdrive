# ADR-0429: Text a workload or driver authored is neutralised of control characters where the CLI renders it

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D3 of `restart-history-across-replacement`). It is independent of ADR-0427 and ADR-0428 and may be accepted alone. It amends no accepted ADR.

## Context

`overdrive workload describe` and the Job and Service streaming output print row and event text with the format macros, unmodified: the typed reason's `human_readable()` (which embeds driver and guest text for several causes), the row's `detail`, and `stderr_tail` split into lines (`overdrive-cli/src/render.rs`: `render_row_cause_detail`, `render_last_terminated_detail`, `format_job_failed_summary` and the per-attempt rendering). The bytes come from the guest. The capture keeps its last bytes and lines (`BoundedCapture`, `overdrive-core/src/traits/vmm.rs`) and converts with a lossy UTF-8 decode, which preserves ESC, CSI and OSC sequences and a bare carriage return. `str::lines()` splits on newlines only. A workload that writes such bytes before it exits therefore reaches the operator's terminal: it can retitle the window, move the cursor and overwrite earlier lines to hide a failure, or, on terminals that honour it, write the clipboard (OSC 52). The exposure already exists for the current terminal row's own `error:` and stderr lines. ADR-0427 makes the `last terminated:` block, which has three sinks of its own (reason, detail and stderr lines), live on every crash and recovery, so the surface widens the day that decision ships.

The stored row is verbatim by design (ADR-0078: the snapshot carries the superseded row's fields verbatim) and the API carries it as JSON, where control characters are escaped by the encoder. The one place the bytes become active is the terminal.

## Decision

**The CLI neutralises terminal control characters in every piece of row or event free text it writes, at the point it renders it.** Every `char::is_control()` character other than line feed and horizontal tab (C0, DEL, and the C1 range including U+009B) is replaced in the output by a visible, non-control escape of that character. A lone carriage return is among them. After neutralisation, no rendered line contains ESC or any control character other than the tab. Stored rows, the wire body, the broadcast events and the API stay verbatim. The function lives in the CLI crate and is applied at each interpolation of row or event text in `render.rs`; its exact form and the spelling of the escape are the crafter's.

## Alternatives considered

- **Sanitise at the capture seam (`BoundedCapture`, the exit observer's `keep_last_n_lines`).** Rejected. It covers only `stderr_tail`, not `detail` or reason text that the driver and the host author, and it would rewrite evidence ADR-0078 records verbatim; a non-terminal consumer (a JSON client, a log pipeline) then loses the true bytes, and a second sink added later in any crate is unprotected again. The seam also sits in `overdrive-core`, which would take a presentation concern.
- **Neutralise in the control-plane handler that builds the wire body.** Rejected: it has the same verbatim-evidence cost, and the wire format is JSON, which already escapes the characters; only the terminal needs the rule.
- **Do nothing.** Rejected: an untrusted workload controls bytes that reach the operator's terminal on the live crash path.
- **Also neutralise bidirectional-override and zero-width format characters (`Cf`).** Not proposed here: it widens the class to defend display spoofing rather than terminal control, with no demonstrated path on the appliance, and the user can add it as a separate decision.

## Consequences

Positive: one rule at the one place the bytes become active; stored evidence and API consumers are unchanged; every current and later sink in `render.rs` is covered by the same function.

Negative: coloured stderr from a workload is shown with its escape sequences spelled out rather than interpreted; an operator who wants the raw bytes reads the API body. A new sink that prints row or event text without the function reopens the exposure, so the rule is checked by one render acceptance over the live describe and Job-summary paths.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0078, ADR-0427.
