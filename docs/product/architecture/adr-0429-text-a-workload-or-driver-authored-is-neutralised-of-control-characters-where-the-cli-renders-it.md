# ADR-0429: Text a workload or driver authored is neutralised of control characters where the CLI renders it

## Status

**Accepted 2026-12-30** (decision D7 of `restart-history-across-replacement`; user ruling 2026-12-30: render-time neutralisation approved unchanged). It is independent of ADR-0427, ADR-0428, ADR-0430, ADR-0431 and ADR-0432: it may be accepted, rejected or deferred without affecting them, and they do not depend on it. It amends no accepted ADR.

## Context

`overdrive workload describe` and the Job and Service deploy output print row and event text with the format macros, unmodified. The sinks, in `overdrive-cli/src/render.rs`:

- `render_row_cause_detail` (the typed reason's `human_readable()`, which embeds driver and guest text for several causes, and the row's `error`);
- the termination-history renderer of `workload describe` (each retained entry's reason text, `detail` and `stderr_tail` lines; it replaces the former `last terminated:` block, ADR-0432);
- `format_job_failed_summary` (`stderr_tail` lines);
- `format_service_failed_block` (`render.rs:1661`), reached from the Service deploy failure path (`commands/deploy.rs`, the `ServiceSubmitEvent::Failed` arm) and printed by `main.rs`: the reason text, the last attempt's reason and `detail` (single-line fields), and the tail twice, as `  last-event: {detail}` and `  stderr_tail: "{detail}"` (`render.rs:1748-1753`). Both print a multi-line tail inline: raw newlines with no indent, and the quoted form does not escape a quote. Under this decision `last-event:` is a single-line field and `stderr_tail:` is a multi-line value under its own header, so the quoted inline form is replaced.

The bytes come from the guest. The capture keeps its last bytes and lines (`BoundedCapture`, `overdrive-core/src/traits/vmm.rs`) and converts with a lossy UTF-8 decode, which preserves ESC, CSI and OSC sequences and a bare carriage return. Two further properties make the text an injection vector beyond terminal escapes:

- `str::lines()` splits on newlines and strips the carriage return of a CRLF pair, so a CR is not visible to a per-line check made after splitting.
- Several sinks interpolate `detail` or `human_readable()` into a single `    field: {value}` line without splitting. A newline in the value starts a new output line at column zero, and a guest can write `\n    restarts: 0` or `\n    reason: ...` so that the line reads as a platform field.

A workload that writes such bytes before it exits can therefore retitle the window, move the cursor and overwrite earlier lines to hide a failure, write the clipboard on terminals that honour OSC 52, or forge a platform field line. The exposure exists today for the current terminal row's `error:` and stderr lines. ADR-0427 makes the termination history, which carries up to ten entries of guest-influenced text, live on every `describe` of a workload that has ended an allocation, so the surface grows when ADR-0427 ships; this decision does not gate it.

The stored row is verbatim by design; a termination record carries its row's text truncated to a byte bound with a flag, not altered (ADR-0430). The API carries it as JSON; serde_json escapes C0 controls but emits DEL (U+007F) and the C1 range (U+0080 to U+009F, including the CSI introducer U+009B) raw. The one place the bytes become active is the terminal, and no CLI path prints guest JSON text to a terminal: every CLI output of row or event text goes through the sinks above.

The probe `last=fail (...)` text (`format_probe_last_status`) and the `startup probe ... failed: {last_fail}` reason carry only a probe's reason: an HTTP status code, a fixed name, a timeout, or the client error's `Display`, which for `hyper_util`'s legacy client is a fixed kind (`client error (Connect)`) and embeds no response bytes (`client_error_to_reason`, `overdrive-worker/src/probe_runner/http_prober.rs`). They carry no guest-authored bytes and are not sinks of this decision.

## Decision

**The CLI neutralises terminal control characters and newline forgery in every piece of workload- or driver-authored free text it writes, at the point it renders it.**

1. Every `char::is_control()` character other than line feed and horizontal tab (C0, DEL, and the C1 range including U+009B) is replaced in the output by a visible, non-control escape of that character. A carriage return is among them, and it is replaced before the text is split into lines, so the CR of a CRLF pair is replaced and not stripped.
2. A single-line field (`reason:`, `detail:`, `error:` when single-line, `last-event:`, the last attempt's `detail:`) renders its value with line feed also replaced by a visible escape, so no guest text can begin a new output line.
3. A multi-line value (`stderr_tail` in the history, the Job summary and the Service failure block; a multi-line `error`) renders line by line under its own field header, each line behind a fixed continuation indent that is deeper than the indent of any platform field in that output, so no guest line can begin at a platform field's indent.
4. After rendering, no line contains ESC or any control character other than the tab, and no line that carries guest text begins at a platform field's indent.

Stored rows, the wire body, the broadcast events and the API stay verbatim. The neutralising function lives in the CLI crate and is applied at each interpolation of the sink list above; its exact form and the spelling of the escape are the crafter's.

## Alternatives considered

- **Sanitise at the capture seam (`BoundedCapture`, the exit observer's `keep_last_n_lines`).** Rejected. It covers only `stderr_tail`, not `detail` or reason text that the driver and the host author, and it would rewrite evidence ADR-0078 records verbatim; a non-terminal consumer (a JSON client, a log pipeline) then loses the true bytes, and a second sink added later in any crate is unprotected again. The seam also sits in `overdrive-core`, which would take a presentation concern.
- **Neutralise in the control-plane handler that builds the wire body.** Rejected: it has the same verbatim-evidence cost, and no CLI path prints the JSON text to a terminal, so the rule is needed only where the CLI renders.
- **Do nothing (leave the pre-existing exposure).** The cost saved is one function and one render acceptance. The exposure already exists on the current terminal row's text and grows by the history sink when ADR-0427 ships. An untrusted workload controls bytes that reach the operator's terminal on the live crash path.
- **Also neutralise bidirectional-override and zero-width format characters (`Cf`).** Not proposed here: it widens the class to defend display spoofing rather than terminal control, with no demonstrated path on the appliance, and the user can add it as a separate decision.

## Consequences

Positive: one rule at the one place the bytes become active; stored evidence and API consumers are unchanged; every sink in the list is covered by the same function.

Negative: cost is one function plus one render acceptance over the four sinks. Coloured stderr from a workload is shown with its escape sequences spelled out rather than interpreted; an operator who wants the raw bytes reads the API body. A new sink that prints row or event text without the function reopens the exposure, so the rule is checked by one render acceptance over `workload_describe`, the Job failure summary and the Service deploy failure block.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0078, ADR-0427, ADR-0430, ADR-0432.
