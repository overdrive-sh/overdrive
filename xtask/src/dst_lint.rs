//! `dst-lint` — banned-API scanner for `crate_class = "core"` crates.
//!
//! Implements US-05 §6.1 / §6.2. Walks the `src/**/*.rs` of every core
//! crate in the workspace, parses each file with `syn`, and flags any
//! reference to a symbol listed in [`BANNED_APIS`]. Each violation is a
//! structured record with file, line, column, the banned path, and the
//! replacement trait — rendered in an rustc-style block on stderr.
//!
//! # Determinism boundary
//!
//! This module runs *inside* `xtask`, which is a binary crate
//! (`crate_class = "binary"`). The `Instant::now`, `File::open`, and
//! `std::process::Command` calls it would need live are in the caller,
//! not here — the functions in this module are pure transformations
//! over already-materialised `&str` source code and parsed
//! `cargo_metadata::Metadata`. That keeps the module itself trivially
//! testable against synthetic inputs (see `tests/dst_lint_self_test.rs`).

use std::path::{Path, PathBuf};

use color_eyre::eyre::{Context, Result, bail};
use syn::visit::{self, Visit};

// -----------------------------------------------------------------------------
// Banned APIs — single source of truth
// -----------------------------------------------------------------------------

/// Every path / type listed here is forbidden inside a `crate_class =
/// "core"` crate. Matched against the trailing segments of any
/// `ExprPath`, `TypePath`, or `UseTree::Name` the syn visitor walks.
///
/// The list mirrors the banned-API table in
/// `.claude/rules/testing.md` and `.claude/rules/development.md`.
pub const BANNED_APIS: &[(&str, &str)] = &[
    ("std::time::Instant::now", "Clock"),
    ("std::time::SystemTime::now", "Clock"),
    ("std::thread::sleep", "Clock"),
    ("tokio::time::sleep", "Clock"),
    ("rand::random", "Entropy"),
    ("rand::thread_rng", "Entropy"),
    ("tokio::net::TcpStream", "Transport"),
    ("tokio::net::TcpListener", "Transport"),
    ("tokio::net::UdpSocket", "Transport"),
];

/// Path prefixes whose use inside an `async fn` body in an
/// `adapter-host`-class crate is forbidden because they perform
/// blocking I/O on the tokio executor. Production code must use
/// `tokio::fs::*` (preferred — same syscall, async API) or
/// `tokio::task::spawn_blocking` (escape hatch — sync closure runs on
/// the blocking pool). Mirrors `.claude/rules/rust.md` §
/// Concurrency & async.
///
/// The set is matched as a *path prefix*: any source path that, after
/// segment alignment, starts with `std::fs::` is flagged. This catches
/// `std::fs::write`, `std::fs::create_dir_all`, `std::fs::read_to_string`,
/// `std::fs::File::create`, etc., without enumerating each leaf.
///
/// # Escape hatch
///
/// `tokio::task::spawn_blocking(|| { … })` runs its sync closure on the
/// blocking pool. The visitor does not flag `std::fs::*` references
/// inside a sync closure body, regardless of whether the closure is
/// lexically nested inside an `async fn` — see [`AsyncBlockingIoCollector`].
///
/// `#[cfg(test)]` items (modules and individual fns) are exempt — test
/// fixture setup may use sync `std::fs` without penalty per the rule.
/// The same exemption also covers the [`BANNED_APIS`] scanner above —
/// test helpers that synthesise `TickContext` inputs may call
/// `Instant::now`, `SystemTime::now`, etc. without flag. The
/// [`BANNED_TYPES`] (`HashMap` / `HashSet`) clause is **not** exempted:
/// iteration-order invariants per `.claude/rules/development.md` §
/// "Ordered-collection choice" still apply to test code that asserts
/// on DST trajectories.
///
/// # Why prefix instead of leaf
///
/// A prefix match keeps the rule honest as the standard library grows.
/// New blocking entry points appear (`std::fs::soft_link`,
/// `std::fs::try_exists`, …) without us updating an enum. The cost is
/// a possible false positive on a path like `my_crate::std::fs::*` —
/// acceptable since that is not a shape any sane code uses.
const BANNED_BLOCKING_IO_PREFIX: &str = "std::fs";

/// Replacement-trait label rendered in the help text for the
/// `std::fs`-in-async-fn lint clause. Conceptually paired with
/// `tokio::fs::*` and `tokio::task::spawn_blocking`, but the existing
/// `Violation` struct expects a single string.
const BANNED_BLOCKING_IO_REPLACEMENT: &str = "tokio::fs / tokio::task::spawn_blocking";

/// Type names whose iteration order is a per-process nondeterminism
/// source — banned in `crate_class = "core"` crates per
/// `.claude/rules/development.md` § "Ordered-collection choice".
///
/// Matched on the LAST segment of any `ExprPath` / `TypePath` the visitor
/// walks. This catches every common reference shape: bare `HashMap<K, V>`,
/// `collections::HashMap`, `std::collections::HashMap`, and the
/// expression form `HashMap::new()`.
///
/// # Escape hatch
///
/// A use site documented with `// dst-lint: hashmap-ok <reason>` on the
/// preceding line (or as a trailing same-line comment) is permitted —
/// see [`collect_hashmap_ok_lines`]. The justification text after the
/// keyword is mandatory in the rule but the scanner accepts any
/// trailing content (the reason is for human reviewers).
///
/// The defect class this catches is documented in
/// `docs/feature/fix-eval-broker-drain-determinism/deliver/rca-context.md`
/// (RCA root cause #5) and was landed as a project-wide rule in commit
/// `e50146a` (Step-ID 01-06).
pub const BANNED_TYPES: &[(&str, &str)] = &[("HashMap", "BTreeMap"), ("HashSet", "BTreeSet")];

/// Marker comment that suppresses [`BANNED_TYPES`] violations on the
/// next line (or the same line as a trailing comment). Format is fixed:
/// `// dst-lint: hashmap-ok` followed optionally by ` <reason>`.
const HASHMAP_OK_MARKER: &str = "dst-lint: hashmap-ok";

/// What kind of banned reference was found.
///
/// `BannedKind::Api` covers function / type symbols banned because the
/// real implementation is a determinism boundary (`Instant::now`,
/// `tokio::net::TcpStream`, etc.) — replacement is a trait under
/// dependency injection. `BannedKind::OrderedCollection` covers
/// `HashMap` / `HashSet`, banned because their iteration order is a
/// per-process nondeterminism source — replacement is the
/// corresponding ordered collection (`BTreeMap`, `BTreeSet`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannedKind {
    /// Determinism-boundary API listed in [`BANNED_APIS`].
    Api,
    /// Ordered-collection type listed in [`BANNED_TYPES`].
    OrderedCollection,
    /// Sync `std::fs::*` inside an `async fn` body — banned in
    /// `adapter-host`-class crates per
    /// `.claude/rules/rust.md` § Concurrency & async.
    BlockingIoInAsync,
    /// A redb transaction opened (`begin_write()` / `begin_read()`) in
    /// async context — banned in `adapter-host`-class crates per
    /// `.claude/rules/rust.md` § Concurrency & async.
    BlockingRedbInAsync,
    /// `"live"` literal in CLI render or command source — banned per
    /// the `workload-kind-discriminator` Slice 01 regression guard
    /// (US-06). The literal `"live"` was used as a hard-coded
    /// duration in render output for in-progress workloads; it must
    /// be replaced with a measured duration. This rule fires only on
    /// source files under `crates/overdrive-cli/src/render.rs` or
    /// `crates/overdrive-cli/src/commands/`.
    LiveLiteralBanned,
    /// `let _probe_runner = ...` or `let _ = probe_runner` patterns
    /// inside `crates/overdrive-control-plane/src/` — banned per
    /// GAP-5 from `.context/01-03-structural-gap-audit.md`. The
    /// pre-patch binary composition root constructed an
    /// `Arc<ProbeRunner>` from the Earned-Trust gate, then discarded
    /// it via `let _probe_runner = probe_runner;` — net effect: every
    /// production `ExecDriver::on_alloc_running` /
    /// `on_alloc_terminal` call took the trait-default no-op path
    /// because the driver was constructed *before* the runner and
    /// never threaded it via `.with_probe_runner(...)`. This clause
    /// is the structural defense against re-introducing the discard
    /// shape; the production composition must go through
    /// `compose_production_driver(...)`, which threads the runner
    /// via `ExecDriver::new(...).with_probe_runner(Arc::clone(&runner))`
    /// and returns `(Arc<dyn Driver>, Arc<ProbeRunner>)` so the
    /// destructure `let (driver, _) = compose_production_driver(...)`
    /// at the binary boundary discards a positional tuple slot (a
    /// structurally distinct pattern) rather than naming a bound
    /// variable. See GAP-4 + GAP-5 closure commit for the patch.
    UnderscoreBindingProbeRunner,
    /// The Earned-Trust gate helper at
    /// `crates/overdrive-control-plane/src/probe_runner_boot.rs`
    /// does not invoke `runner.probe().await` outside `#[cfg(test)]`
    /// context — the gate is structurally a no-op. Banned per GAP-3
    /// from `.context/01-03-structural-gap-audit.md` + ADR-0054 § 7.
    ///
    /// The pre-existing ProbeRunner-declaration scanner clause
    /// enforces that `impl ProbeRunner` declares `async fn probe`,
    /// but says nothing about whether the production composition
    /// root actually CALLS that method. Without this absence-check,
    /// someone deleting the `runner.probe().await` line from
    /// [`probe_runner_boot::compose_and_probe_runner_gate`] leaves
    /// the function still typechecking — it returns
    /// `Ok(Arc::new(ProbeRunner::new(...)))` and the Earned-Trust
    /// gate silently becomes a lie.
    ProbeGateInvocationMissing,
    /// The binary composition root at
    /// `crates/overdrive-control-plane/src/lib.rs` does not invoke either
    /// approved `probe_runner_boot` Earned-Trust gate helper outside
    /// `#[cfg(test)]` context — the gate helper is shipped but never
    /// reached from production. Banned per GAP-3 from
    /// `.context/01-03-structural-gap-audit.md` + ADR-0054 § 7.
    ///
    /// Belt-and-suspenders with [`Self::ProbeGateInvocationMissing`]:
    /// the inner scanner defends the helper's body, this one defends
    /// the helper's call site. Either failure means production boots
    /// without exercising the Earned-Trust gate.
    ProbeGateHelperUnused,
    /// A `LogicalTimestamp { .. }` struct literal in production source
    /// — banned per ADR-0077 § D7 Layer 2. Every durable observation
    /// write must derive its LWW counter from the row it replaces via
    /// [`LOGICAL_TIMESTAMP_REPLACEMENT`]; a struct literal mints a
    /// counter from nothing and re-opens the cross-restart regression
    /// the ADR exists to close (a fresh process restarts `tick` at 0
    /// while durable rows keep their high-water mark, so a
    /// tick-derived stamp loses every LWW comparison and the write is
    /// silently discarded).
    ///
    /// Exempt: `#[cfg(test)]` items and the defining
    /// `impl LogicalTimestamp` block. See
    /// [`logical_timestamp_literal_path_in_scope`] for the scanned
    /// scope — both crates' `src/` trees since ADR-0079 § D6 completed
    /// the staging.
    LogicalTimestampStructLiteral,
    /// A `LastTerminated { .. }`, `CrashFacts { .. }`,
    /// `AllocStatusRow { .. }` or `AllocStatusRowV3 { .. }` struct literal
    /// in production source — banned per ADR-0078 § Enforcement Layer 2.
    ///
    /// The crash-observability pair (`last_terminated`, `restart_count`)
    /// is computed by exactly one function,
    /// `CrashFacts::advance(prior, next_state)`, invoked by exactly one
    /// caller, `build_alloc_status_row`. A raw
    /// `AllocStatusRow { …, last_terminated: None, restart_count: 0 }`
    /// bypasses that net entirely: it compiles, satisfies every other
    /// lint, and silently resets the restart counter on every write.
    ///
    /// Exempt: `#[cfg(test)]` items, `src/testing/**`, the defining
    /// `impl` blocks, and the single sanctioned constructor
    /// [`ALLOC_ROW_SANCTIONED_CONSTRUCTOR`]. See
    /// [`crash_facts_literal_path_in_scope`] for the scanned scope.
    CrashObservabilityStructLiteral,
    /// A `"--disk"` string literal in production source outside the ONE
    /// sanctioned cloud-hypervisor argv renderer — DWD-09 clause 1
    /// (brief.md §113, §102: "the three `xtask dst-lint` clauses ... are a
    /// Slice 01 deliverable with an acceptance criterion, not a
    /// recommendation").
    ///
    /// `CloudHypervisorVmm::create` (`crates/overdrive-host/src/vmm.rs`) is
    /// the one function that renders the `cloud-hypervisor` argv; every
    /// other occurrence of the literal `"--disk"` in workspace source is a
    /// duplicated, driftable copy of that renderer.
    ///
    /// Exempt: `#[cfg(test)]` items, and the sanctioned renderer function
    /// itself (matched by file path AND function name — see
    /// [`is_ch_argv_renderer_file`] / [`CH_ARGV_RENDERER_FNS`]).
    CloudHypervisorDiskArgLiteral,
    /// A `"--landlock-rules"` string literal outside the sanctioned
    /// renderer — DWD-09 clause 2. See
    /// [`BannedKind::CloudHypervisorDiskArgLiteral`] for the shared
    /// mechanism; this clause is forward-looking — Landlock rule rendering
    /// is Slice 03 scope, so the literal does not exist in tree yet and the
    /// clause currently finds zero violations by construction.
    CloudHypervisorLandlockRulesArgLiteral,
    /// A `"--seccomp"` string literal outside the sanctioned renderer —
    /// DWD-09 clause 3. See [`BannedKind::CloudHypervisorDiskArgLiteral`]
    /// for the shared mechanism.
    CloudHypervisorSeccompArgLiteral,
    /// A `MemoryPlan { .. }` struct literal outside `overdrive-core` —
    /// DWD-09 clause 4, mirroring the ADR-0078 `LastTerminated { .. }`
    /// literal ban (brief.md §113: "`MemoryPlan` is never
    /// struct-literal-constructed | same clause, mirroring the ADR-0078
    /// `LastTerminated{}` literal ban already in tree").
    ///
    /// `MemoryPlan`'s two fields (`guest_bytes`, `cgroup_max_bytes`) are
    /// module-private, so rustc's own privacy rules already forbid this
    /// literal everywhere outside `overdrive-core::vm::config` — this
    /// clause is a structural, forward-looking guard against a future
    /// visibility relaxation (`pub(crate)` / `pub`) silently reopening the
    /// D2.3 invariant (`guest_bytes == cgroup_max_bytes` unrepresentable)
    /// that `MemoryPlan::derive` exists to enforce.
    MemoryPlanStructLiteral,
    /// `worker/exit_observer.rs`'s exit-observer loop body contains more
    /// than one `release_supervision` call, or contains one placed inside
    /// `match outcome` — DWD-09 clause 5 (brief.md §105a.3 / §113): "the
    /// exit observer's loop body contains EXACTLY ONE `release_supervision`
    /// call, sitting OUTSIDE `match outcome`" (S-VM-77).
    ///
    /// The structural guard against release-only-on-`Wrote` (NEW-1): a
    /// call placed inside a `match outcome` arm can trivially be scoped to
    /// only ONE `RetryOutcome` variant, silently leaving a `Failed` or
    /// `NoPriorRow` allocation claimed forever — SD-1's unstoppable-orphan
    /// failure reintroduced by the very fix meant to close it. Two calls
    /// (even both outside the match) risk a double-release race with a
    /// concurrent shim terminal-row arm in ways a single call at the
    /// bottom of the loop body does not.
    ///
    /// Path-scoped to `worker/exit_observer.rs` only — this clause does
    /// not walk the whole workspace for `release_supervision` call sites
    /// (the shim's terminal-row arms release too, per brief.md §105a.3's
    /// site table, and are out of this clause's scope by design).
    ReleaseSupervisionMisplacement,
    /// A RETIRED driver-start shape reappeared (DWD-24 / ADR-0032
    /// amendment 2026-08-16): either a `StartRejected` variant carrying a
    /// `reason: String`, or a `classify_driver_failure` function. Both
    /// were deleted in favour of the typed `DriverStartFailure` envelope
    /// and its total `From` conversion; neither is retained as a
    /// compatibility path.
    RetiredDriverStartGrammar,
    /// A named infra-CLI string literal argument to `Command::new` — banned
    /// per ADR-0085 D8 / DDD-10.
    ///
    /// The seven tools are `ip` / `nft` / `ethtool` / `sysctl` / `tc` /
    /// `bpftool` / `iptables`; the ban is the structural door-lock of the
    /// "subprocess-free veth provisioner" feature.
    ///
    /// The netlink/procfs mechanism swap removed every infra-CLI shell-out
    /// from the two impure shims (`veth_provisioner.rs`,
    /// `mtls_intercept.rs`); this clause permanently bans re-introducing
    /// one. It fires only on a `Command::new` call whose FIRST argument is a
    /// string literal equal to one of the seven named tools — NOT
    /// `Command::new` generically (banning all spawns would forbid the
    /// sanctioned Cloud Hypervisor + workload-driver spawns, which pass a
    /// *variable* binary, `Command::new(&wrapper[0])` /
    /// `Command::new(spec.driver.command())`).
    ///
    /// # Scope
    ///
    /// Dispatched over crates whose `crate_class ∈ {core, adapter-host}`,
    /// MINUS an explicit exclusion of `overdrive-testing` (a dev-dep-only
    /// Tier-3 fixture that legitimately shells `ip netns add` and never
    /// links into a production binary). `binary` (`overdrive-cli`, `xtask`)
    /// and `adapter-sim` (`overdrive-sim`) crates are out of scope by class.
    ///
    /// # Exempt
    ///
    /// `#[cfg(test)]` items and `bin/` tooling paths (mirrors dst-lint's
    /// src-only scan). A `// subprocess-ok: <reason>` marker on the
    /// use-site line or the line immediately above suppresses (mirrors
    /// `// dst-lint: hashmap-ok`); after this feature there are no
    /// sanctioned production uses.
    InfraSubprocessLiteral,
    /// A banned impurity symbol (`Instant::now`, `SystemTime::now`, any
    /// `tokio::*` / `rand::*` path, or raw `HashMap` / `HashSet`) reached a
    /// PURE surface of the `overdrive-reconcilers` crate — banned per ADR-0086
    /// D7 (purity firewall restored after the reconciler impls moved off the
    /// `crate_class = "core"` whole-crate scan).
    ///
    /// Moving the reconciler impls to a non-core crate removed the pure
    /// `reconcile` bodies from the [`BANNED_APIS`] whole-crate `core` scan. The
    /// pure diff is NOT the only pure surface that moved — the pure helpers it
    /// transitively calls (`backoff_for_attempt`, `plan_reclamation`,
    /// `classify_backend_address`, `project_*`) moved too and are NOT
    /// `reconcile` bodies, so a body-only scan would leave the diff's transitive
    /// pure call graph unscanned. This clause therefore scans the **ENTIRE**
    /// `overdrive-reconcilers/src/**` for the banned impurity symbols, with a
    /// **narrow allowlist for exactly the async `hydrate_*` methods** (the one
    /// legitimately-impure surface — they `.await` store reads through the
    /// injected [`HydrationContext`] ports). It covers `reconcile` AND every
    /// pure helper, closing the gap a body-only scan would leave.
    ///
    /// Exempt: `#[cfg(test)]` items (inline reconciler test modules synthesise
    /// `TickContext` inputs with `Instant::now` etc.) and any `async fn` whose
    /// name starts with `hydrate_` (the trait methods `hydrate_desired` /
    /// `hydrate_actual` AND the transitive async hydration helpers they call —
    /// e.g. `hydrate_workflow_actual_instances`, `hydrate_svid_actual_held`).
    /// `ReconcilerIsPure` (the DST twin-invocation invariant) is the behavioural
    /// backstop but is NOT sufficient alone — it shares one `TickContext` across
    /// both calls, so a wall-clock read bypassing `tick.now` would not reliably
    /// diverge; this static scan is the primary defence.
    ReconcilerImpurity,
}

/// A single banned-API usage found in a core-class crate source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// Path to the offending source file relative to the scan root.
    pub file: PathBuf,
    /// Line number (1-based) of the banned call.
    pub line: usize,
    /// Column number (1-based) of the banned call.
    pub column: usize,
    /// The banned path (e.g. `std::time::Instant::now`).
    pub banned_path: String,
    /// The replacement trait or type the crate should use instead.
    pub replacement_trait: String,
    /// Which kind of ban this is — disambiguates the help text rendered
    /// in the stderr block.
    pub kind: BannedKind,
}

/// Entry point for a scan.
///
/// Takes `source` and a human-readable `file` label, returns every
/// violation found. Parse errors bubble up as `Err` so callers can
/// distinguish "file didn't parse" from "file was clean".
pub fn scan_source(source: &str, file: impl AsRef<Path>) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let hashmap_ok_lines = collect_hashmap_ok_lines(source);
    let mut collector = Collector::new(&file, hashmap_ok_lines);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Pre-pass over raw source text — return the 1-based line numbers
/// that carry a `// dst-lint: hashmap-ok …` marker comment.
///
/// `syn` strips comments during parsing, so we cannot recover the
/// marker from the AST. A per-line text scan is sufficient because the
/// marker syntax is fixed: `//` followed by the [`HASHMAP_OK_MARKER`]
/// constant, with arbitrary trailing reason text.
///
/// A use site on line N is permitted if either line `N - 1` or line
/// `N` carries the marker (preceding-line and trailing same-line forms,
/// matching the `#[allow(...)]` attribute convention reviewers expect).
fn collect_hashmap_ok_lines(source: &str) -> std::collections::BTreeSet<usize> {
    // dst-lint: hashmap-ok the marker set is point-accessed only via
    // `contains`, never iterated; BTreeSet keeps determinism by default
    // even though correctness here would tolerate HashSet.
    let mut out = std::collections::BTreeSet::new();
    for (idx, line) in source.lines().enumerate() {
        if let Some(comment_start) = line.find("//") {
            let comment_body = &line[comment_start + 2..];
            // Trim leading whitespace from the comment body so
            // `// dst-lint: hashmap-ok` and `//   dst-lint: hashmap-ok`
            // both match.
            if comment_body.trim_start().starts_with(HASHMAP_OK_MARKER) {
                out.insert(idx + 1); // lines are 1-based externally.
            }
        }
    }
    out
}

// -----------------------------------------------------------------------------
// Visitor
// -----------------------------------------------------------------------------

/// `syn::visit::Visit` implementation that walks every path expression,
/// path type, and `use` tree, matching segments against [`BANNED_APIS`]
/// and the LAST segment against [`BANNED_TYPES`].
///
/// # `#[cfg(test)]` exemption
///
/// [`BannedKind::Api`] violations are suppressed inside any
/// `#[cfg(test)]`-attributed module, free fn, or impl method. Test
/// fixtures legitimately call `Instant::now`, `SystemTime::now`, and
/// other determinism boundaries to build `TickContext` inputs — the
/// rule in `.claude/rules/development.md` § "Reconciler I/O" bans
/// wall-clock inside `reconcile` *bodies*, not inside test helpers
/// that synthesise the inputs `reconcile` receives.
///
/// [`BannedKind::OrderedCollection`] is NOT exempted — iteration-order
/// invariants from `.claude/rules/development.md` § "Ordered-collection
/// choice" still apply to test code that asserts on DST trajectories.
struct Collector<'a> {
    file: &'a Path,
    violations: Vec<Violation>,
    /// 1-based line numbers carrying a `// dst-lint: hashmap-ok` marker.
    /// A [`BannedKind::OrderedCollection`] violation on line N is
    /// suppressed if `N - 1` or `N` is in this set.
    hashmap_ok_lines: std::collections::BTreeSet<usize>,
    /// Number of `#[cfg(test)]`-attributed items currently open. When
    /// non-zero, suppress [`BannedKind::Api`] flagging — test fixtures
    /// may legitimately use wall-clock / RNG APIs to synthesise
    /// reconciler inputs.
    cfg_test_depth: usize,
}

impl<'a> Collector<'a> {
    const fn new(file: &'a Path, hashmap_ok_lines: std::collections::BTreeSet<usize>) -> Self {
        Self { file, violations: Vec::new(), hashmap_ok_lines, cfg_test_depth: 0 }
    }

    /// If `segments` — joined by `::` — matches any banned entry (by
    /// suffix), record a violation at `(line, column)`.
    fn check_path(&mut self, segments: &[String], line: usize, column: usize) {
        let joined = segments.join("::");
        for (banned, replacement) in BANNED_APIS {
            if path_matches(&joined, banned) {
                // `#[cfg(test)]` exemption — suppress BannedKind::Api
                // violations inside test modules / fns. HashMap rule
                // is handled separately below and is NOT exempted.
                if self.cfg_test_depth > 0 {
                    return;
                }
                self.violations.push(Violation {
                    file: self.file.to_path_buf(),
                    line,
                    column,
                    banned_path: (*banned).to_string(),
                    replacement_trait: (*replacement).to_string(),
                    kind: BannedKind::Api,
                });
                // Stop after first match for this path — one banned
                // path cannot be two different banned entries.
                return;
            }
        }

        // [`BANNED_TYPES`] match on the LAST segment of the source path.
        // This catches every common reference shape (`HashMap<K, V>`,
        // `collections::HashMap`, `std::collections::HashMap`,
        // `HashMap::new()`) without the suffix-alignment caveat that
        // makes [`path_matches`] reject single-leading-segment forms
        // like bare `HashMap::new()`.
        if let Some(last) = segments.last() {
            for (banned, replacement) in BANNED_TYPES {
                if last == banned {
                    if self.is_hashmap_ok_suppressed(line) {
                        return;
                    }
                    self.violations.push(Violation {
                        file: self.file.to_path_buf(),
                        line,
                        column,
                        banned_path: (*banned).to_string(),
                        replacement_trait: (*replacement).to_string(),
                        kind: BannedKind::OrderedCollection,
                    });
                    return;
                }
            }
        }
    }

    /// Is the given 1-based line covered by a preceding-line or
    /// same-line `// dst-lint: hashmap-ok` marker?
    fn is_hashmap_ok_suppressed(&self, line: usize) -> bool {
        self.hashmap_ok_lines.contains(&line)
            || (line > 0 && self.hashmap_ok_lines.contains(&(line - 1)))
    }
}

/// A path in the source matches a banned entry when the source path
/// ends with the banned path, segment-aligned, *and* carries at least
/// two segments (so a locally-defined `fn now()` is not mistaken for
/// `std::time::Instant::now`). The leaf-only match reserved for
/// bare-function banned entries (`rand::random`, `rand::thread_rng`)
/// is handled by the exact-match branch only — these are always
/// imported as `use rand;` and called as `rand::random()`.
///
/// Examples:
///
/// - source `std::time::Instant::now` vs banned `std::time::Instant::now` → match (exact)
/// - source `Instant::now` (after `use std::time::Instant;`) vs banned
///   `std::time::Instant::now` → match (suffix, 2 segments)
/// - source `now` vs banned `std::time::Instant::now` → **no match** (single segment)
/// - source `crate::Instant::now` vs banned `std::time::Instant::now` → no match
///   (different alias — acceptable false negative; the lint is a best-effort
///   static check, not a full name-resolution pass)
fn path_matches(source: &str, banned: &str) -> bool {
    if source == banned {
        return true;
    }
    let banned_segs: Vec<&str> = banned.split("::").collect();
    let source_segs: Vec<&str> = source.split("::").collect();
    // Require segment alignment: banned ends with source.
    if source_segs.len() > banned_segs.len() {
        return false;
    }
    // A single-segment suffix would flag every local leaf name — reserve
    // those to the exact-match branch above.
    if source_segs.len() < 2 {
        return false;
    }
    let tail = &banned_segs[banned_segs.len() - source_segs.len()..];
    tail == source_segs.as_slice()
}

impl<'ast> Visit<'ast> for Collector<'_> {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_impl_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_mod(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        let segments = node.path.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>();
        if let Some(first) = node.path.segments.first() {
            let start = first.ident.span().start();
            self.check_path(&segments, start.line, start.column + 1);
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        let segments = node.path.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>();
        if let Some(first) = node.path.segments.first() {
            let start = first.ident.span().start();
            self.check_path(&segments, start.line, start.column + 1);
        }
        visit::visit_type_path(self, node);
    }
}

/// Free-function form of `AsyncBlockingIoCollector::has_cfg_test_attr`,
/// shared between the [`Collector`] (banned-API scanner) and the
/// [`AsyncBlockingIoCollector`] (`std::fs`-in-`async-fn` scanner). See
/// [`AsyncBlockingIoCollector::has_cfg_test_attr`] for the canonical
/// rustdoc — recognises only the `#[cfg(test)]` literal form to avoid
/// silently exempting production code via `#[cfg(any(test, …))]` or
/// `#[cfg(not(…))]` shapes that evaluate to false at compile time.
fn has_cfg_test_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        if !a.path().is_ident("cfg") {
            return false;
        }
        let mut found = false;
        let _ = a.parse_nested_meta(|meta| {
            if meta.path.is_ident("test") {
                found = true;
            }
            Ok(())
        });
        found
    })
}

// -----------------------------------------------------------------------------
// std::fs-in-async-fn lint clause (adapter-host crates)
// -----------------------------------------------------------------------------

/// Visitor that flags `std::fs::*` references inside an `async fn` body
/// in an `adapter-host`-class crate.
///
/// Tracks two pieces of context as it walks the AST:
///
/// - `inside_async`: the closest enclosing fn / closure / `async {}` block
///   is async. `std::fs::*` references are flagged only when this is
///   `true` AND `cfg_test_depth == 0`.
/// - `cfg_test_depth`: depth counter for `#[cfg(test)]` items currently
///   open. Tests use `std::fs` for fixture setup and the rule explicitly
///   exempts them.
///
/// The visitor relies on `syn` parsing the file pre-macro-expansion, so
/// `#[async_trait]` impls and `async fn` in trait impls (Rust 1.75+) both
/// look like a regular `async fn` to the syntactic walk.
struct AsyncBlockingIoCollector<'a> {
    file: &'a Path,
    /// Which blocking-call rule this walk enforces.
    rule: AsyncBlockingRule,
    violations: Vec<Violation>,
    /// Whether the closest enclosing fn / closure / `async {}` block is
    /// an async context.
    inside_async: bool,
    /// Number of `#[cfg(test)]`-attributed items currently open. When
    /// non-zero, suppress flagging — the rule exempts tests.
    cfg_test_depth: usize,
}

/// The blocking-call rule an [`AsyncBlockingIoCollector`] walk enforces.
/// Both rules share the async-context tracking; only the detection differs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AsyncBlockingRule {
    /// `std::fs::*` paths.
    StdFs,
    /// Zero-argument `begin_write` / `begin_read` method calls.
    Redb,
}

impl<'a> AsyncBlockingIoCollector<'a> {
    const fn new(file: &'a Path, rule: AsyncBlockingRule) -> Self {
        Self { file, rule, violations: Vec::new(), inside_async: false, cfg_test_depth: 0 }
    }

    /// Does `attrs` carry a `#[cfg(test)]` attribute? Recognises the
    /// canonical form only — `#[cfg(test)]`. More elaborate predicates
    /// (`#[cfg(any(test, …))]`, `#[cfg(not(…))]`) intentionally are not
    /// matched, because they may evaluate to false at compile time and
    /// would silently exempt production code from the rule.
    ///
    /// Thin wrapper around the free function [`has_cfg_test_attr`],
    /// shared between this collector and the banned-API [`Collector`].
    fn has_cfg_test_attr(attrs: &[syn::Attribute]) -> bool {
        has_cfg_test_attr(attrs)
    }
}

impl<'ast> Visit<'ast> for AsyncBlockingIoCollector<'_> {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if Self::has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        let was = self.inside_async;
        self.inside_async = node.sig.asyncness.is_some();
        visit::visit_item_fn(self, node);
        self.inside_async = was;
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if Self::has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_impl_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        let was = self.inside_async;
        self.inside_async = node.sig.asyncness.is_some();
        visit::visit_impl_item_fn(self, node);
        self.inside_async = was;
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if Self::has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_mod(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_expr_async(&mut self, node: &'ast syn::ExprAsync) {
        let was = self.inside_async;
        self.inside_async = true;
        visit::visit_expr_async(self, node);
        self.inside_async = was;
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        // A closure resets the async context to whatever the closure
        // *itself* declares. A sync closure inside `async fn`, e.g.
        // `tokio::task::spawn_blocking(|| { … })`, must NOT inherit the
        // surrounding async context — that closure body runs on the
        // blocking pool, which is the documented escape hatch.
        let was = self.inside_async;
        self.inside_async = node.asyncness.is_some();
        visit::visit_expr_closure(self, node);
        self.inside_async = was;
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if self.rule == AsyncBlockingRule::Redb
            && self.inside_async
            && self.cfg_test_depth == 0
            && node.args.is_empty()
        {
            let name = node.method.to_string();
            if REDB_TRANSACTION_OPENERS.contains(&name.as_str()) {
                let start = node.method.span().start();
                self.violations.push(Violation {
                    file: self.file.to_path_buf(),
                    line: start.line,
                    column: start.column + 1,
                    banned_path: format!(".{name}()"),
                    replacement_trait: BANNED_REDB_REPLACEMENT.to_owned(),
                    kind: BannedKind::BlockingRedbInAsync,
                });
            }
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if self.rule == AsyncBlockingRule::StdFs && self.inside_async && self.cfg_test_depth == 0 {
            let segments: Vec<String> =
                node.path.segments.iter().map(|s| s.ident.to_string()).collect();
            if let Some(first) = node.path.segments.first() {
                let start = first.ident.span().start();
                self.check_blocking_io(&segments, start.line, start.column + 1);
            }
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        if self.rule == AsyncBlockingRule::StdFs && self.inside_async && self.cfg_test_depth == 0 {
            let segments: Vec<String> =
                node.path.segments.iter().map(|s| s.ident.to_string()).collect();
            if let Some(first) = node.path.segments.first() {
                let start = first.ident.span().start();
                self.check_blocking_io(&segments, start.line, start.column + 1);
            }
        }
        visit::visit_type_path(self, node);
    }
}

impl AsyncBlockingIoCollector<'_> {
    /// Match `segments` (joined by `::`) as a *prefix* against
    /// [`BANNED_BLOCKING_IO_PREFIX`]. A prefix match catches every
    /// blocking entry point under `std::fs` — present and future —
    /// without enumerating each.
    ///
    /// Segment-aligned: `std::fs::write` matches `std::fs`; `std::fsx`
    /// (no such thing today, but) does not. The `use std::fs;`-shortened
    /// form `fs::write` also matches via the same suffix-of-banned-path
    /// rule used by [`path_matches`] — the source path `fs::write` ends
    /// with the suffix `fs::write` of the prefix `std::fs`, and segment
    /// alignment passes.
    fn check_blocking_io(&mut self, segments: &[String], line: usize, column: usize) {
        let joined = segments.join("::");
        if blocking_io_path_matches(&joined, BANNED_BLOCKING_IO_PREFIX) {
            self.violations.push(Violation {
                file: self.file.to_path_buf(),
                line,
                column,
                banned_path: joined,
                replacement_trait: BANNED_BLOCKING_IO_REPLACEMENT.to_owned(),
                kind: BannedKind::BlockingIoInAsync,
            });
        }
    }
}

/// Does a source path overlap the blocking-io prefix?
///
/// The check is two-direction:
///
/// 1. The source path ends with `prefix` (e.g. source `std::fs` matches
///    prefix `std::fs`; source `fs` after `use std::fs;` also matches
///    via the suffix-alignment rule used by [`path_matches`]).
/// 2. The source path *starts with* `prefix` followed by `::` (e.g.
///    source `std::fs::write` starts with `std::fs::`).
///
/// Either match flags the path. Single-segment leaves like `fs` alone
/// are NOT flagged — too easy to alias-clash with a local `fs` module.
fn blocking_io_path_matches(source: &str, prefix: &str) -> bool {
    if path_matches(source, prefix) {
        return true;
    }
    // Prefix match — `std::fs::write` starts with `std::fs::`.
    let with_sep = format!("{prefix}::");
    if source.starts_with(&with_sep) {
        return true;
    }
    // Suffix-of-prefix form: `use std::fs; … fs::write(…)` — source
    // path `fs::write` whose head segment `fs` is the trailing segment
    // of the banned prefix.
    let prefix_segs: Vec<&str> = prefix.split("::").collect();
    let source_segs: Vec<&str> = source.split("::").collect();
    if let Some(last_prefix_seg) = prefix_segs.last()
        && source_segs.len() >= 2
        && source_segs.first() == Some(last_prefix_seg)
    {
        return true;
    }
    false
}

/// Scan a single source file for the `std::fs::*` inside `async fn`
/// rule. Returns every violation found.
///
/// Used in two places:
///
/// 1. [`scan_workspace`] applies this to every `.rs` file under each
///    `adapter-host`-class crate's `src/` directory.
/// 2. The xtask self-test (`xtask/tests/dst_lint_async_fs_self_test.rs`)
///    drives synthetic source through this entry point directly.
///
/// # Errors
///
/// Propagates `syn::parse_file` failures so callers can distinguish
/// parse errors from "file was clean".
pub fn scan_source_async_fs(source: &str, file: impl AsRef<Path>) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = AsyncBlockingIoCollector::new(&file, AsyncBlockingRule::StdFs);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Method names that open a redb transaction. Every blocking redb cost
/// (`open_table`, `commit`, fsync) follows from the transaction one of
/// these returns, so flagging the root covers the chain.
const REDB_TRANSACTION_OPENERS: &[&str] = &["begin_write", "begin_read"];

/// Replacement rendered for a [`BannedKind::BlockingRedbInAsync`] violation.
const BANNED_REDB_REPLACEMENT: &str = "tokio::task::spawn_blocking";

/// Scan a single source file for blocking redb transactions in async context.
///
/// Flags a zero-argument `begin_write()` / `begin_read()` method call in an
/// `async fn`, `async {}` block or `async` closure. A sync closure (the
/// `spawn_blocking` shape) resets the async context; sync fns and
/// `#[cfg(test)]` items are skipped. There is no escape-hatch marker.
///
/// [`scan_workspace`] applies this beside [`scan_source_async_fs`] to every
/// `.rs` file under each `adapter-host`-class crate's `src/` directory. The
/// rule's known limits are named in `.claude/rules/rust.md` § "Concurrency &
/// async".
///
/// # Errors
///
/// Propagates `syn::parse_file` failures so callers can distinguish
/// parse errors from "file was clean".
pub fn scan_source_async_redb(source: &str, file: impl AsRef<Path>) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = AsyncBlockingIoCollector::new(&file, AsyncBlockingRule::Redb);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

// -----------------------------------------------------------------------------
// `"live"` literal grep gate (CLI render / command source)
// -----------------------------------------------------------------------------
//
// Slice 01 of `workload-kind-discriminator` (US-06). The literal `"live"`
// was used as a hard-coded duration in CLI render output ("(took live)")
// for in-progress workloads; this gate fires when any file under
// `crates/overdrive-cli/src/render.rs` or
// `crates/overdrive-cli/src/commands/` contains the bare `"live"`
// string-literal token in code (NOT in `//`, `///`, or `/* */`
// comments). Comments and docstrings are fine — they may explain the
// historical bug.

/// Rule label rendered in the violation help text. The rule name doubles
/// as a grep target so reviewers can find every reference.
const LIVE_LITERAL_RULE_LABEL: &str = "live-literal-banned: replace with a measured duration";

/// Rule label for the underscore-binding-probe-runner gate. The rule
/// name doubles as a grep target so reviewers can find every reference.
const UNDERSCORE_BINDING_PROBE_RUNNER_RULE_LABEL: &str = "underscore-binding-probe-runner: thread Arc<ProbeRunner> via \
     ExecDriver::new(...).with_probe_runner(Arc::clone(&runner))";

/// Tokenizer state for [`scan_source_live_literal`]. Module-scoped so
/// the function body stays free of item-after-statement clippy
/// complaints; the enum is implementation-private to the live-literal
/// gate.
enum LiveLiteralScanState {
    Code,
    LineComment,
    BlockComment,
    StringLit,
}

/// Scan a single source file for the `"live"` literal in code, ignoring
/// occurrences inside `//`-line, `///`-doc, and `/* */`-block comments.
///
/// Used in two places:
///
/// 1. [`scan_workspace`] applies this to render / command source under
///    the CLI crate.
/// 2. The xtask self-test (`xtask/tests/dst_lint_live_literal.rs`)
///    drives synthetic source through this entry point directly.
///
/// # Errors
///
/// Currently infallible — kept as `Result` for parity with the other
/// `scan_source_*` entry points in this module.
pub fn scan_source_live_literal(source: &str, file: impl AsRef<Path>) -> Result<Vec<Violation>> {
    use LiveLiteralScanState as State;

    let file = file.as_ref().to_path_buf();
    let mut violations = Vec::new();

    let bytes = source.as_bytes();
    let mut state = State::Code;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut current_string_start: Option<(usize, usize, usize)> = None; // (line, col, byte_idx_of_open_quote)
    let mut i = 0usize;

    while i < bytes.len() {
        let c = bytes[i];
        match state {
            State::Code => {
                if c == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    state = State::LineComment;
                    i += 2;
                    col += 2;
                    continue;
                } else if c == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                    state = State::BlockComment;
                    i += 2;
                    col += 2;
                    continue;
                } else if c == b'"' {
                    state = State::StringLit;
                    current_string_start = Some((line, col, i));
                }
            }
            State::LineComment => {
                if c == b'\n' {
                    state = State::Code;
                }
            }
            State::BlockComment => {
                if c == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    state = State::Code;
                    i += 2;
                    col += 2;
                    continue;
                }
            }
            State::StringLit => {
                if c == b'\\' && i + 1 < bytes.len() {
                    // Skip escape sequence: advance over the next byte.
                    i += 2;
                    col += 2;
                    continue;
                }
                if c == b'"' {
                    // String closes — inspect the literal between the
                    // opening quote and this position.
                    if let Some((open_line, open_col, open_idx)) = current_string_start.take() {
                        let inner = &source[open_idx + 1..i];
                        if inner == "live" {
                            violations.push(Violation {
                                file: file.clone(),
                                line: open_line,
                                column: open_col,
                                banned_path: "\"live\"".to_string(),
                                replacement_trait: LIVE_LITERAL_RULE_LABEL.to_string(),
                                kind: BannedKind::LiveLiteralBanned,
                            });
                        }
                    }
                    state = State::Code;
                }
            }
        }
        if c == b'\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
        i += 1;
    }

    Ok(violations)
}

/// Decide whether a path under a `crate_class = "binary"` (or otherwise)
/// crate is in scope for the `live-literal-banned` rule. The rule
/// targets only:
///
/// - `crates/overdrive-cli/src/render.rs` (or any file directly named
///   `render.rs` under the CLI crate's `src/`)
/// - any `.rs` file under `crates/overdrive-cli/src/commands/`
///
/// The check is path-string-based (substring match) for simplicity;
/// path normalisation is handled by the caller passing relative paths
/// rooted at the workspace.
fn live_literal_path_in_scope(rel_path: &Path) -> bool {
    let s = rel_path.to_string_lossy().replace('\\', "/");
    if s.contains("crates/overdrive-cli/src/render.rs") || s.contains("overdrive-cli/src/render.rs")
    {
        return true;
    }
    let is_rs = rel_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("rs"));
    if !is_rs {
        return false;
    }
    if s.contains("crates/overdrive-cli/src/commands/") {
        return true;
    }
    // Also accept the relative form (without the `crates/` prefix) for
    // when scan_workspace strips the crate root before invoking us.
    if s.contains("overdrive-cli/src/commands/") {
        return true;
    }
    false
}

// -----------------------------------------------------------------------------
// Underscore-binding-probe-runner scanner — GAP-5 closure
// -----------------------------------------------------------------------------
//
// Pre-patch the binary composition root at `crates/overdrive-control-plane/
// src/lib.rs::run_server_with_obs_and_driver` built `ExecDriver` BEFORE the
// `ProbeRunner` Earned-Trust gate ran, then discarded the resulting
// `Arc<ProbeRunner>` into `let _probe_runner = probe_runner;`. Net effect:
// every production `ExecDriver::on_alloc_running` / `on_alloc_terminal`
// invocation took the trait-default no-op path — the probe subsystem was
// structurally dead despite shipping green tests against the
// `with_probe_runner`-equipped fixture path.
//
// This scanner is the structural defense: any line under
// `crates/overdrive-control-plane/src/` matching either pattern
//
//   - `let _probe_runner` (bare or with type annotation or `=` continuation)
//   - `let _ = probe_runner`
//
// fails the gate. The legitimate destructure shape used inside
// `compose_production_driver`'s caller (`let (driver, _) = compose_production_driver(...)`)
// does NOT match either pattern: it discards a positional tuple slot, not a
// bound variable, and the helper's `Arc<dyn Driver>` retains the runner Arc
// via `.with_probe_runner(...)`. See GAP-4 + GAP-5 closure commit.
//
// Purely syntactic line scan with comment-aware tokenization (so a
// docstring or `//`-comment that names the literal pattern does not
// trigger). No `overdrive-*` import — keeps the xtask boundary intact
// per `.claude/rules/development.md` § "xtask is build / test / dev
// orchestration, NOT a runtime entry point".

/// Walk `source` line-by-line and flag any `let _probe_runner` or
/// `let _ = probe_runner` pattern outside `//`-line, `///`-doc, and
/// `/* */`-block comments.
///
/// Match shape (after comment stripping and whitespace normalisation):
///
/// - `let _probe_runner` — followed by anything (`;`, `:` for a type
///   annotation, `=` for an initialiser, end-of-line). Anchored on
///   the literal `_probe_runner` identifier; a `let _probe_runner_x`
///   distinct binding does NOT match.
/// - `let _ = probe_runner` — followed by `;`, `,`, `.method(...)`,
///   `?`, or end-of-line. Anchored on the literal `probe_runner`
///   identifier on the right-hand side.
///
/// The match is whole-token: `_probe_runner` matches but
/// `__probe_runner` and `_probe_runner_clone` do NOT (next char after
/// the match must be a non-identifier char).
///
/// # Errors
///
/// Currently infallible — kept as `Result` for parity with the other
/// `scan_source_*` entry points in this module.
pub fn scan_source_underscore_binding_probe_runner(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let mut violations = Vec::new();

    // Comment-strip pass: produce a per-line copy of `source` with
    // `//` line comments and `/* */` block comments replaced by spaces
    // (preserving line numbers and column offsets). String literals
    // are preserved as-is — neither pattern can legitimately appear
    // inside a string in production code, and false positives there
    // are acceptable.
    let stripped = strip_comments_preserving_layout(source);

    for (idx, line) in stripped.lines().enumerate() {
        let line_no = idx + 1;
        // Pattern 1: `let _probe_runner` as a whole-identifier match.
        if let Some(col) = find_whole_token(line, "let _probe_runner") {
            violations.push(Violation {
                file: file.clone(),
                line: line_no,
                column: col + 1,
                banned_path: "let _probe_runner".to_string(),
                replacement_trait: UNDERSCORE_BINDING_PROBE_RUNNER_RULE_LABEL.to_string(),
                kind: BannedKind::UnderscoreBindingProbeRunner,
            });
            continue;
        }
        // Pattern 2: `let _ = probe_runner` (whitespace flexible).
        if let Some(col) = find_let_underscore_equals_probe_runner(line) {
            violations.push(Violation {
                file: file.clone(),
                line: line_no,
                column: col + 1,
                banned_path: "let _ = probe_runner".to_string(),
                replacement_trait: UNDERSCORE_BINDING_PROBE_RUNNER_RULE_LABEL.to_string(),
                kind: BannedKind::UnderscoreBindingProbeRunner,
            });
        }
    }

    Ok(violations)
}

/// Tokenizer state for [`strip_comments_preserving_layout`]. Module-
/// scoped to satisfy `clippy::items_after_statements` — the enum cannot
/// live inside the function body.
enum StripCommentsState {
    Code,
    LineComment,
    BlockComment,
    StringLit,
}

/// Replace `//`-line and `/* */`-block comments in `source` with spaces,
/// preserving every newline so line and column numbers stay aligned with
/// the original source.
fn strip_comments_preserving_layout(source: &str) -> String {
    use StripCommentsState as State;
    let bytes = source.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let mut state = State::Code;

    while i < bytes.len() {
        let c = bytes[i];
        match state {
            State::Code => {
                if c == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    state = State::LineComment;
                    out.push(b' ');
                    out.push(b' ');
                    i += 2;
                    continue;
                } else if c == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                    state = State::BlockComment;
                    out.push(b' ');
                    out.push(b' ');
                    i += 2;
                    continue;
                } else if c == b'"' {
                    state = State::StringLit;
                    out.push(c);
                } else {
                    out.push(c);
                }
            }
            State::LineComment => {
                if c == b'\n' {
                    state = State::Code;
                    out.push(b'\n');
                } else {
                    out.push(b' ');
                }
            }
            State::BlockComment => {
                if c == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    state = State::Code;
                    out.push(b' ');
                    out.push(b' ');
                    i += 2;
                    continue;
                }
                out.push(if c == b'\n' { b'\n' } else { b' ' });
            }
            State::StringLit => {
                if c == b'\\' && i + 1 < bytes.len() {
                    out.push(c);
                    out.push(bytes[i + 1]);
                    i += 2;
                    continue;
                }
                if c == b'"' {
                    state = State::Code;
                }
                out.push(c);
            }
        }
        i += 1;
    }

    String::from_utf8(out).unwrap_or_else(|_| source.to_string())
}

/// Find the first byte offset of `needle` in `line` such that the byte
/// immediately following the match is NOT an identifier-continuation
/// character (letter, digit, or `_`). Returns `None` if no whole-token
/// match exists.
///
/// This guards against `_probe_runner_x` / `let _probe_runner_2` style
/// distinct identifiers being flagged when the rule targets exactly the
/// `_probe_runner` binding.
fn find_whole_token(line: &str, needle: &str) -> Option<usize> {
    let mut start = 0usize;
    while let Some(rel) = line[start..].find(needle) {
        let abs = start + rel;
        let end = abs + needle.len();
        let next_is_ident =
            line.as_bytes().get(end).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
        if !next_is_ident {
            return Some(abs);
        }
        start = abs + needle.len();
    }
    None
}

/// Find the first column of `let _ = probe_runner` on `line`, with
/// flexible whitespace around `_`, `=`, and `probe_runner`. The match
/// is whole-token on `probe_runner` (the byte after must not be an
/// identifier-continuation character).
fn find_let_underscore_equals_probe_runner(line: &str) -> Option<usize> {
    // Cheap pre-filter — if the line doesn't even contain `let` and
    // `probe_runner`, skip the regex-ish scan.
    if !line.contains("let") || !line.contains("probe_runner") {
        return None;
    }
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"let" {
            // Anchor: `let` must be preceded by start-of-line or
            // non-identifier char (so `width_let` doesn't trigger).
            let prev_ok = if i == 0 {
                true
            } else {
                let p = bytes[i - 1];
                !(p.is_ascii_alphanumeric() || p == b'_')
            };
            // Followed by whitespace (otherwise `letchar` etc. could match).
            let after = bytes.get(i + 3).copied();
            let after_ok = after.is_some_and(|b| b == b' ' || b == b'\t');
            if prev_ok && after_ok {
                // Scan past `let` + WS, expect `_`, then `=`, then
                // `probe_runner`.
                let mut j = i + 3;
                while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'_' {
                    // The `_` must be a whole token: next char NOT
                    // an identifier continuation.
                    let after_us = bytes.get(j + 1).copied();
                    let lone_underscore =
                        after_us.is_none_or(|b| !(b.is_ascii_alphanumeric() || b == b'_'));
                    if lone_underscore {
                        j += 1;
                        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                            j += 1;
                        }
                        if j < bytes.len() && bytes[j] == b'=' {
                            j += 1;
                            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                                j += 1;
                            }
                            // Now expect literal `probe_runner` as
                            // whole token.
                            let rest = &line[j..];
                            if rest.starts_with("probe_runner") {
                                let end = j + "probe_runner".len();
                                let after_id = bytes.get(end).copied();
                                let whole = after_id
                                    .is_none_or(|b| !(b.is_ascii_alphanumeric() || b == b'_'));
                                if whole {
                                    return Some(i);
                                }
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Decide whether `rel_path` is under
/// `crates/overdrive-control-plane/src/` — the scope of the
/// underscore-binding-probe-runner gate.
fn underscore_binding_probe_runner_path_in_scope(rel_path: &Path) -> bool {
    let s = rel_path.to_string_lossy().replace('\\', "/");
    let is_rs = rel_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("rs"));
    if !is_rs {
        return false;
    }
    s.contains("crates/overdrive-control-plane/src/") || s.contains("overdrive-control-plane/src/")
}

// -----------------------------------------------------------------------------
// ProbeRunner Earned-Trust gate absence scanners — GAP-3 closure
// -----------------------------------------------------------------------------
//
// The existing `inspect_probe_runner_earned_trust_method` scanner clause
// enforces that `impl ProbeRunner` declares `async fn probe(&self) -> ...`
// (the method *declaration*). GAP-3 from
// `.context/01-03-structural-gap-audit.md` documents the structural gap:
// declaring the method is not enough — the call sites that exercise the
// production probe path are equally load-bearing and equally easy to
// silently delete.
//
// Two structurally-distinct absence checks close the gap, both pure-syn
// walks (no `overdrive-*` import) per the xtask boundary in
// `.claude/rules/development.md` § "xtask is build / test / dev
// orchestration, NOT a runtime entry point":
//
//   - [`scan_source_probe_gate_invocation_present`] — walks
//     `crates/overdrive-control-plane/src/probe_runner_boot.rs` and
//     asserts that at least one `.probe()` method call exists outside
//     `#[cfg(test)]` context. Defends against someone deleting
//     `runner.probe().await` from
//     [`compose_and_probe_runner_gate`] (the gate body that runs the
//     Earned-Trust probe), which would render the gate a no-op
//     returning `Ok(Arc::new(ProbeRunner::new(...)))` without
//     actually probing the sacrificial adapter.
//
//   - [`scan_source_probe_gate_helper_invoked`] — walks
//     `crates/overdrive-control-plane/src/lib.rs` and asserts that
//     at least one call expression (function or method) names one of
//     the exact approved helpers `compose_and_probe_runner_gate` or
//     `compose_and_probe_runner_gate_with_reports` outside `#[cfg(test)]`.
//     Defends against someone deleting the helper's call site from
//     the binary composition root, which would mean the binary
//     never reaches the gate at all — even if the helper body
//     remained correct.
//
// Belt-and-suspenders: either invariant being broken means production
// boots without the probe gate. Both are workspace-level invariants
// (each fires at most once per workspace); both are dispatched from
// [`scan_workspace`].

/// Visitor that walks an AST and records whether a `.probe()` method
/// call appears outside `#[cfg(test)]` context.
///
/// `found_in_production` flips to `true` on the first `expr.probe()`
/// method call encountered while `cfg_test_depth == 0`. Subsequent
/// hits do not change state — the scanner answers a single yes/no
/// question.
struct ProbeMethodCallCollector {
    /// Did we find at least one `.probe()` method call outside
    /// `#[cfg(test)]`?
    found_in_production: bool,
    /// Depth of `#[cfg(test)]` items currently open. Same shape as
    /// [`Collector::cfg_test_depth`].
    cfg_test_depth: usize,
}

impl<'ast> Visit<'ast> for ProbeMethodCallCollector {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_impl_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_mod(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        // Match the literal method name `probe` — `probe_async`,
        // `probe_v2`, `probes`, etc. do NOT satisfy the contract. The
        // ADR-0054 § 7 surface is specifically `runner.probe().await`.
        if self.cfg_test_depth == 0 && node.method == "probe" {
            self.found_in_production = true;
        }
        visit::visit_expr_method_call(self, node);
    }
}

/// Walk `source` and produce a violation iff no `.probe()` method
/// call exists outside `#[cfg(test)]` context.
///
/// The contract is "at least one production call site exists" — the
/// scanner does not care WHICH expression receives the call; the
/// presence of `runner.probe().await` (or any other `<receiver>.probe()`
/// shape) outside `#[cfg(test)]` is sufficient. This is intentional:
/// the structural defense is against the call's disappearance, not
/// against alternative shapes that exercise the same probe path.
///
/// Returns at most one [`Violation`] (the absence check is
/// workspace-level, not per-call-site). Source files that cannot be
/// parsed by `syn::parse_file` produce an `Err` — callers may choose
/// to surface the parse failure or treat it as a soft skip.
///
/// # Errors
///
/// Propagates `syn::parse_file` failures so callers can distinguish
/// "file didn't parse" from "file was clean".
pub fn scan_source_probe_gate_invocation_present(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = ProbeMethodCallCollector { found_in_production: false, cfg_test_depth: 0 };
    collector.visit_file(&parsed);
    if collector.found_in_production {
        return Ok(Vec::new());
    }
    Ok(vec![Violation {
        file,
        line: 1,
        column: 1,
        banned_path: "missing call: runner.probe()".to_string(),
        replacement_trait: "ADR-0054 § 7 — Earned-Trust gate must invoke `.probe()`".to_string(),
        kind: BannedKind::ProbeGateInvocationMissing,
    }])
}

/// Visitor that walks an AST and records whether a call expression
/// (function-call or method-call) resolves to one of the exact approved
/// gate-helper names outside `#[cfg(test)]` context.
///
/// `found_in_production` flips to `true` on the first such match.
/// Matching is by trailing-segment identity, so both approved names
/// qualify unqualified (after `use ...::*;`) or as
/// `probe_runner_boot::<name>(...)`.
struct ProbeGateHelperCallCollector {
    found_in_production: bool,
    cfg_test_depth: usize,
}

impl<'ast> Visit<'ast> for ProbeGateHelperCallCollector {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_impl_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_mod(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if self.cfg_test_depth == 0
            && let syn::Expr::Path(path_expr) = &*node.func
            && path_expr.path.segments.last().is_some_and(|seg| {
                seg.ident == "compose_and_probe_runner_gate"
                    || seg.ident == "compose_and_probe_runner_gate_with_reports"
            })
        {
            self.found_in_production = true;
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        // Defensive: someone could conceivably write this as a method
        // call (`self.compose_and_probe_runner_gate(...)`) in the
        // future. Accept that shape too — the rule is "the literal
        // identifier appears as the called function name outside
        // `#[cfg(test)]`".
        if self.cfg_test_depth == 0
            && (node.method == "compose_and_probe_runner_gate"
                || node.method == "compose_and_probe_runner_gate_with_reports")
        {
            self.found_in_production = true;
        }
        visit::visit_expr_method_call(self, node);
    }
}

/// Walk `source` and produce a violation iff neither approved
/// Earned-Trust gate helper is called outside `#[cfg(test)]` context.
///
/// Matches only the exact helper names `compose_and_probe_runner_gate` and
/// `compose_and_probe_runner_gate_with_reports`, both unqualified and
/// qualified by `probe_runner_boot::`. A test-only call inside `#[cfg(test)]`
/// does not count. The production composition uses the latter to pass its
/// shared `GuestListenerReports` port while retaining the Earned-Trust gate.
///
/// Returns at most one [`Violation`]. Source files that cannot be
/// parsed by `syn::parse_file` produce an `Err`.
///
/// # Errors
///
/// Propagates `syn::parse_file` failures so callers can distinguish
/// "file didn't parse" from "file was clean".
pub fn scan_source_probe_gate_helper_invoked(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector =
        ProbeGateHelperCallCollector { found_in_production: false, cfg_test_depth: 0 };
    collector.visit_file(&parsed);
    if collector.found_in_production {
        return Ok(Vec::new());
    }
    Ok(vec![Violation {
        file,
        line: 1,
        column: 1,
        banned_path: "missing call: approved ProbeRunner Earned-Trust gate helper".to_string(),
        replacement_trait:
            "ADR-0054 § 7 — binary composition root must invoke the Earned-Trust gate helper"
                .to_string(),
        kind: BannedKind::ProbeGateHelperUnused,
    }])
}

/// Workspace-level dispatch for the GAP-3 absence checks. Resolves
/// the two structural points by absolute path under the
/// `overdrive-control-plane` crate root and runs the matching
/// scanner over each. Each call returns at most one violation; the
/// composite return surface is at most two.
///
/// When either file is missing entirely, emits a single violation
/// at the file's expected parent directory naming the missing
/// file — that shape catches an accidental file deletion (e.g.
/// during a misguided refactor) before the deeper scanner can fail
/// to find content.
fn scan_probe_gate_absence_checks(
    classes: &[(String, PathBuf, Option<String>)],
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();

    // Locate the overdrive-control-plane crate root. The workspace
    // shape guarantees at most one such crate; if it's missing the
    // GAP-3 invariants cannot apply and we emit nothing.
    let Some((_, root, _)) = classes.iter().find(|(name, _, _)| name == "overdrive-control-plane")
    else {
        return Ok(violations);
    };

    // Inner: probe_runner_boot.rs MUST exist and MUST contain at
    // least one `.probe()` method call outside `#[cfg(test)]`.
    let inner_path = root.join("src").join("probe_runner_boot.rs");
    if inner_path.is_file() {
        let source = std::fs::read_to_string(&inner_path)
            .with_context(|| format!("read {}", inner_path.display()))?;
        if let Ok(found) = scan_source_probe_gate_invocation_present(&source, &inner_path) {
            violations.extend(found);
        }
    } else {
        violations.push(Violation {
            file: inner_path,
            line: 1,
            column: 1,
            banned_path: "missing file: probe_runner_boot.rs".to_string(),
            replacement_trait: "ADR-0054 § 7 — Earned-Trust gate helper file must exist"
                .to_string(),
            kind: BannedKind::ProbeGateInvocationMissing,
        });
    }

    // Outer: lib.rs MUST call one of the approved Earned-Trust gate
    // helpers outside `#[cfg(test)]`.
    let outer_path = root.join("src").join("lib.rs");
    if outer_path.is_file() {
        let source = std::fs::read_to_string(&outer_path)
            .with_context(|| format!("read {}", outer_path.display()))?;
        if let Ok(found) = scan_source_probe_gate_helper_invoked(&source, &outer_path) {
            violations.extend(found);
        }
    } else {
        violations.push(Violation {
            file: outer_path,
            line: 1,
            column: 1,
            banned_path: "missing file: lib.rs".to_string(),
            replacement_trait: "ADR-0054 § 7 — binary composition root file must exist".to_string(),
            kind: BannedKind::ProbeGateHelperUnused,
        });
    }

    Ok(violations)
}

// -----------------------------------------------------------------------------
// Envelope scaffolding scanners — RED scaffolds per ADR-0048
// -----------------------------------------------------------------------------

// -----------------------------------------------------------------------------
// Envelope variant-construction scanner — Layer 2 of ADR-0048 § 2
// -----------------------------------------------------------------------------
//
// Walks `overdrive-core` source for `<Envelope>::V<N>(...)` literal
// expression patterns outside the defining module's own
// `impl VersionedEnvelope for <Envelope>` block (where `fn latest`
// and `fn into_latest` legitimately produce variants) and any
// `impl From<...> for <Envelope-related>` block. Purely syntactic
// (no `overdrive-*` import) per the xtask boundary in
// `.claude/rules/development.md` § "xtask is build / test / dev
// orchestration, NOT a runtime entry point".

/// Match heuristics for `<Envelope>::V<N>(...)`-shaped call expressions.
///
/// A call expression's callee path must satisfy:
///
/// - Exactly two path segments (e.g. `AllocStatusRowEnvelope::V1`).
/// - The penultimate segment's identifier ends with `Envelope`.
/// - The last segment matches `V<N>` for `N >= 1` (e.g. `V1`, `V2`, ...).
///
/// `Self::V1(...)` inside an `impl <Envelope>` block does NOT match
/// here (the penultimate segment is `Self`, not `<Envelope>`). This
/// keeps the `fn latest` / `fn into_latest` canonical impl shapes
/// from triggering the lint by accident — they construct via
/// `Self::V1(...)`, which is the textually-distinct pattern Layer 2
/// is happy to allow inside the defining module's own `impl` block.
fn is_envelope_variant_call(call: &syn::ExprCall) -> Option<String> {
    let syn::Expr::Path(path_expr) = &*call.func else { return None };
    let segments: Vec<&syn::PathSegment> = path_expr.path.segments.iter().collect();
    if segments.len() < 2 {
        return None;
    }
    let envelope_ident = segments[segments.len() - 2].ident.to_string();
    let variant_ident = segments[segments.len() - 1].ident.to_string();
    if !envelope_ident.ends_with("Envelope") {
        return None;
    }
    if !is_variant_v_n(&variant_ident) {
        return None;
    }
    Some(format!("{envelope_ident}::{variant_ident}"))
}

/// Is `ident` of the shape `V<digits>` with at least one digit?
fn is_variant_v_n(ident: &str) -> bool {
    let Some(rest) = ident.strip_prefix('V') else { return false };
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

/// Visitor tracking the enclosing-fn / enclosing-impl context.
///
/// A variant-construction call is suppressed (allowed) when *either*:
///
/// 1. The enclosing `impl` is an `impl From<...> for <X>` block — any
///    inter-version `From` conversion may legitimately wrap into a
///    variant of the destination envelope's payload type.
/// 2. The enclosing fn is named `latest` or `into_latest` — the trait
///    impl methods that construct variants by design. (Note: those
///    methods use `Self::V<N>(...)` per the in-repo convention and
///    therefore already fall outside the
///    [`is_envelope_variant_call`] heuristic. The fn-name allow-list
///    is here as a robustness backstop in case a future impl uses
///    the explicit `<Envelope>::V<N>(...)` form inside its own
///    `latest` / `into_latest` body.)
struct EnvelopeVariantCollector<'a> {
    file: &'a Path,
    violations: Vec<Violation>,
    /// Depth of currently-open `impl From<X> for Y` blocks.
    in_from_impl_depth: usize,
    /// Depth of currently-open `latest` / `into_latest` fn bodies.
    in_allowed_fn_depth: usize,
}

impl<'a> EnvelopeVariantCollector<'a> {
    const fn new(file: &'a Path) -> Self {
        Self { file, violations: Vec::new(), in_from_impl_depth: 0, in_allowed_fn_depth: 0 }
    }

    const fn is_allowed_context(&self) -> bool {
        self.in_from_impl_depth > 0 || self.in_allowed_fn_depth > 0
    }
}

/// Does `item_impl` represent `impl From<...> for <Y>`?
fn is_from_impl(item_impl: &syn::ItemImpl) -> bool {
    let Some((_, trait_path, _)) = &item_impl.trait_ else { return false };
    trait_path.segments.last().is_some_and(|seg| seg.ident == "From")
}

/// Is `ident` the name of a context that may construct envelope
/// variants — i.e. `latest` or `into_latest`?
fn is_allowed_fn_name(ident: &syn::Ident) -> bool {
    ident == "latest" || ident == "into_latest"
}

impl<'ast> Visit<'ast> for EnvelopeVariantCollector<'_> {
    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let pushed = is_from_impl(node);
        if pushed {
            self.in_from_impl_depth += 1;
        }
        visit::visit_item_impl(self, node);
        if pushed {
            self.in_from_impl_depth -= 1;
        }
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        let pushed = is_allowed_fn_name(&node.sig.ident);
        if pushed {
            self.in_allowed_fn_depth += 1;
        }
        visit::visit_item_fn(self, node);
        if pushed {
            self.in_allowed_fn_depth -= 1;
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        let pushed = is_allowed_fn_name(&node.sig.ident);
        if pushed {
            self.in_allowed_fn_depth += 1;
        }
        visit::visit_impl_item_fn(self, node);
        if pushed {
            self.in_allowed_fn_depth -= 1;
        }
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let Some(banned_path) = is_envelope_variant_call(node)
            && !self.is_allowed_context()
        {
            // Locate the head segment span for accurate reporting.
            if let syn::Expr::Path(path_expr) = &*node.func
                && let Some(first) = path_expr.path.segments.first()
            {
                let start = first.ident.span().start();
                self.violations.push(Violation {
                    file: self.file.to_path_buf(),
                    line: start.line,
                    column: start.column + 1,
                    banned_path,
                    replacement_trait: "<Envelope>::latest(payload) (codec-internal wrapping site)"
                        .to_owned(),
                    kind: BannedKind::Api,
                });
            }
        }
        visit::visit_expr_call(self, node);
    }
}

/// Scan `source` for `<Envelope>::V<N>(...)` literal call expressions
/// outside the defining module's own `impl From<...>` blocks and
/// `fn latest` / `fn into_latest` bodies.
///
/// Purely syntactic — no `overdrive-*` import per the xtask boundary
/// in `.claude/rules/development.md` § "xtask is build / test / dev
/// orchestration, NOT a runtime entry point".
///
/// Returns one [`Violation`] per offending site naming the file path,
/// line number, column, and offending construction pattern.
///
/// # Errors
///
/// Returns the empty vector on parse failure — the source is expected
/// to be `overdrive-core` `.rs` text that already type-checks via
/// `cargo check` before the lint runs. A parse failure means a
/// transient bad source (mid-edit, malformed merge); the lint is
/// best-effort and ignores it. Mirrors the convention used by the
/// other `scan_source_*` entry points in this module.
pub fn scan_for_envelope_variant_construction(source: &str, path: &Path) -> Vec<Violation> {
    let Ok(parsed) = syn::parse_file(source) else { return Vec::new() };
    let mut collector = EnvelopeVariantCollector::new(path);
    collector.visit_file(&parsed);
    collector.violations
}

/// Layer-2 coverage gate per ADR-0048 § 6.
///
/// Walks `<crate_root>/src/` for `enum *Envelope` definitions with
/// `V<N>(<Payload>)` variants; for each envelope, verifies that a
/// file exists at `<crate_root>/tests/schema_evolution/<envelope_snake>.rs`
/// and contains a `FIXTURE_V<N>: &str` constant for every historical
/// variant. Returns one [`Violation`] per missing fixture file or
/// constant. Purely syntactic (no `overdrive-*` import).
///
/// Closes the loop on the schema-evolution defense: without this
/// clause the structural defense degrades to "did the author
/// remember to add a fixture?" — a non-mechanical check that fails
/// open under reviewer fatigue (S-EV-06 closing-the-loop guarantee).
pub fn scan_for_envelope_fixture_coverage(crate_root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();
    let src = crate_root.join("src");
    if !src.exists() {
        return violations;
    }
    let Ok(rs_files) = collect_rs_files(&src) else { return violations };

    for rs in rs_files {
        let Ok(source) = std::fs::read_to_string(&rs) else { continue };
        let Ok(parsed) = syn::parse_file(&source) else { continue };

        for envelope in collect_envelope_definitions(&parsed) {
            let snake = envelope_name_to_snake_case(&envelope.name);
            let fixture_rel: PathBuf =
                ["tests", "schema_evolution", &format!("{snake}.rs")].iter().collect();
            let fixture_abs = crate_root.join(&fixture_rel);

            if !fixture_abs.is_file() {
                // Missing file — emit one violation per envelope at the
                // enum-definition site.
                violations.push(Violation {
                    file: rs.strip_prefix(crate_root).unwrap_or(&rs).to_path_buf(),
                    line: envelope.line,
                    column: envelope.column,
                    banned_path: format!(
                        "{} (missing fixture file: {})",
                        envelope.name,
                        fixture_rel.display(),
                    ),
                    replacement_trait: format!(
                        "create {} with `const FIXTURE_V<N>: &str = \"...\"` for each variant",
                        fixture_rel.display(),
                    ),
                    kind: BannedKind::Api,
                });
                continue;
            }

            // File exists — parse it and collect the `FIXTURE_V<N>`
            // constants present, then diff against the envelope's
            // variant list.
            let Ok(fixture_source) = std::fs::read_to_string(&fixture_abs) else {
                continue;
            };
            let present_fixtures = collect_fixture_constants(&fixture_source);
            for variant_n in &envelope.variant_ns {
                let needle = format!("FIXTURE_V{variant_n}");
                if !present_fixtures.contains(&needle) {
                    violations.push(Violation {
                        file: fixture_rel.clone(),
                        line: envelope.line,
                        column: envelope.column,
                        banned_path: format!(
                            "{}::V{} (missing {})",
                            envelope.name, variant_n, needle
                        ),
                        replacement_trait: format!(
                            "add `const {needle}: &str = \"...\"` pinning the archived bytes \
                             of the V{variant_n} payload",
                        ),
                        kind: BannedKind::Api,
                    });
                }
            }
        }
    }

    violations
}

/// Information extracted from one `enum *Envelope { V<N>(...) }` item.
struct EnvelopeDefinition {
    /// Envelope type name, e.g. `AllocStatusRowEnvelope`.
    name: String,
    /// Variant numbers in declaration order, e.g. `[1, 2, 3]` for
    /// `enum Foo { V1(_), V2(_), V3(_) }`.
    variant_ns: Vec<u32>,
    /// 1-based source line of the enum declaration head.
    line: usize,
    /// 1-based column of the enum declaration head.
    column: usize,
}

/// Walk every item of `parsed` and return one [`EnvelopeDefinition`]
/// per `enum *Envelope` whose variants are at least partially of the
/// `V<N>(<Payload>)` shape. An envelope with zero `V<N>` variants is
/// not an envelope per the convention; skip it (no coverage to
/// enforce).
fn collect_envelope_definitions(parsed: &syn::File) -> Vec<EnvelopeDefinition> {
    let mut out = Vec::new();
    for item in &parsed.items {
        let syn::Item::Enum(item_enum) = item else { continue };
        let name = item_enum.ident.to_string();
        if !name.ends_with("Envelope") {
            continue;
        }
        let mut variant_ns = Vec::new();
        for variant in &item_enum.variants {
            let v_ident = variant.ident.to_string();
            let Some(rest) = v_ident.strip_prefix('V') else { continue };
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            // Only count tuple-style `V<N>(<Payload>)` variants; reject
            // unit (`V1`) and struct (`V1 { … }`) variants because the
            // payload-carrying shape is the canonical envelope form per
            // ADR-0048.
            if !matches!(variant.fields, syn::Fields::Unnamed(_)) {
                continue;
            }
            let Ok(n) = rest.parse::<u32>() else { continue };
            variant_ns.push(n);
        }
        if variant_ns.is_empty() {
            continue;
        }
        let start = item_enum.ident.span().start();
        out.push(EnvelopeDefinition {
            name,
            variant_ns,
            line: start.line,
            column: start.column + 1,
        });
    }
    out
}

/// Walk `parsed` and return the names of every top-level `const`
/// item whose ident starts with `FIXTURE_V`. Comparison is on the
/// raw ident string; we do not parse the `<N>` numeric suffix here
/// because the caller looks up by full name (`FIXTURE_V<N>`).
fn collect_fixture_constants(source: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let Ok(parsed) = syn::parse_file(source) else { return out };
    for item in &parsed.items {
        if let syn::Item::Const(item_const) = item {
            let name = item_const.ident.to_string();
            if name.starts_with("FIXTURE_V") {
                out.insert(name);
            }
        }
    }
    out
}

/// Convert a `CamelCase` envelope ident to the expected
/// `snake_case` fixture-file stem, after stripping the trailing
/// `Envelope` suffix.
///
/// Examples (the load-bearing four today):
/// - `AllocStatusRowEnvelope`            → `alloc_status_row`
/// - `NodeHealthRowEnvelope`             → `node_health_row`
/// - `ServiceBackendRowEnvelope`         → `service_backend_row`
/// - `JobEnvelope`                       → `job`
///
/// Algorithm: strip the `Envelope` suffix if present, then lowercase
/// each char while inserting a `_` before every uppercase letter that
/// is preceded by a lowercase letter or digit (the canonical
/// `CamelCase` → `snake_case` boundary). Pure ASCII; no external crate.
fn envelope_name_to_snake_case(name: &str) -> String {
    let stem = name.strip_suffix("Envelope").unwrap_or(name);
    let mut out = String::with_capacity(stem.len() + 4);
    let mut prev_was_lower_or_digit = false;
    for ch in stem.chars() {
        if ch.is_ascii_uppercase() {
            if prev_was_lower_or_digit {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            prev_was_lower_or_digit = false;
        } else {
            out.push(ch);
            prev_was_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
    }
    out
}

// -----------------------------------------------------------------------------
// `LogicalTimestamp { .. }` struct-literal lint clause — ADR-0077 § D7 Layer 2
// -----------------------------------------------------------------------------
//
// ADR-0077 § D1 makes `LogicalTimestamp::dominating(tick_floor, writer, prior)`
// the only sanctioned way to mint an observation-row stamp: the LWW counter
// derives from the row it replaces, with the tick as a floor only. Layer 1 of
// § D7 deleted the two unsafe helpers (`timestamp_for`, `superseding_timestamp`)
// so the convenient wrong path no longer exists — but `LogicalTimestamp`'s
// fields are `pub` (they are read by `dominates`, by `format_logical_timestamp`,
// and by the rkyv archived surface), so a struct literal remains *syntactically*
// constructible. This clause is Layer 2: it makes that residual path fail CI.
//
// Direct precedent: ADR-0048's "Layer 2 — variant-construction lint"
// ([`scan_for_envelope_variant_construction`] above), same mechanism. Purely
// syntactic; imports no `overdrive-*` crate, so `.claude/rules/development.md`
// § "xtask is build / test / dev orchestration, NOT a runtime entry point"
// stays intact.
//
// Two exemptions, both structural rather than per-site allowlists:
//
//   - `#[cfg(test)]` items. A test fixture pinning a specific counter is
//     stating the *precondition* of a scenario, not minting a production
//     stamp; the ordering contract `dominating` enforces is exactly what
//     those fixtures exist to exercise.
//   - The defining `impl LogicalTimestamp` block. `dominating` itself must
//     construct the value it returns.

/// The type whose struct-literal construction this clause bans.
const LOGICAL_TIMESTAMP_TYPE: &str = "LogicalTimestamp";

/// The sanctioned constructor, named in the violation's help text.
const LOGICAL_TIMESTAMP_REPLACEMENT: &str =
    "LogicalTimestamp::dominating(tick_floor, writer, prior)";

/// Is this `impl` block the defining `impl LogicalTimestamp`?
///
/// Matches on the self-type's last path segment, so both
/// `impl LogicalTimestamp` and a fully-qualified
/// `impl crate::traits::observation_store::LogicalTimestamp` are
/// recognised. Trait impls (`impl Display for LogicalTimestamp`) match
/// too — they are equally part of the type's own definition site and
/// equally entitled to construct it.
fn is_logical_timestamp_impl(item_impl: &syn::ItemImpl) -> bool {
    let syn::Type::Path(type_path) = &*item_impl.self_ty else { return false };
    type_path.path.segments.last().is_some_and(|seg| seg.ident == LOGICAL_TIMESTAMP_TYPE)
}

/// Visitor that flags `LogicalTimestamp { .. }` struct-literal
/// expressions outside `#[cfg(test)]` context and outside the defining
/// `impl LogicalTimestamp` block.
struct LogicalTimestampLiteralCollector<'a> {
    file: &'a Path,
    violations: Vec<Violation>,
    /// Number of `#[cfg(test)]`-attributed items currently open.
    cfg_test_depth: usize,
    /// Depth of currently-open `impl …LogicalTimestamp` blocks.
    in_defining_impl_depth: usize,
}

impl<'a> LogicalTimestampLiteralCollector<'a> {
    const fn new(file: &'a Path) -> Self {
        Self { file, violations: Vec::new(), cfg_test_depth: 0, in_defining_impl_depth: 0 }
    }

    const fn is_exempt_context(&self) -> bool {
        self.cfg_test_depth > 0 || self.in_defining_impl_depth > 0
    }
}

impl<'ast> Visit<'ast> for LogicalTimestampLiteralCollector<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_item_mod(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_item_fn(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_impl_item_fn(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let cfg_pushed = has_cfg_test_attr(&node.attrs);
        if cfg_pushed {
            self.cfg_test_depth += 1;
        }
        let impl_pushed = is_logical_timestamp_impl(node);
        if impl_pushed {
            self.in_defining_impl_depth += 1;
        }
        visit::visit_item_impl(self, node);
        if impl_pushed {
            self.in_defining_impl_depth -= 1;
        }
        if cfg_pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        let is_target =
            node.path.segments.last().is_some_and(|seg| seg.ident == LOGICAL_TIMESTAMP_TYPE);
        if is_target && !self.is_exempt_context() {
            let start = node.path.segments.first().map_or_else(
                || node.brace_token.span.join().start(),
                |seg| seg.ident.span().start(),
            );
            self.violations.push(Violation {
                file: self.file.to_path_buf(),
                line: start.line,
                column: start.column + 1,
                banned_path: format!("{LOGICAL_TIMESTAMP_TYPE} {{ .. }}"),
                replacement_trait: LOGICAL_TIMESTAMP_REPLACEMENT.to_owned(),
                kind: BannedKind::LogicalTimestampStructLiteral,
            });
        }
        visit::visit_expr_struct(self, node);
    }
}

/// Scan `source` for `LogicalTimestamp { .. }` struct-literal
/// expressions outside `#[cfg(test)]` items and outside the defining
/// `impl LogicalTimestamp` block.
///
/// Purely syntactic — no `overdrive-*` import per the xtask boundary in
/// `.claude/rules/development.md` § "xtask is build / test / dev
/// orchestration, NOT a runtime entry point".
///
/// # Errors
///
/// Returns `Err` when `source` fails to parse as a Rust file. Callers
/// in [`scan_workspace`] ignore the error — the file will fail
/// `cargo check` regardless — matching the convention used by the other
/// `scan_source_*` entry points in this module.
pub fn scan_source_logical_timestamp_literal(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = LogicalTimestampLiteralCollector::new(&file);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Is `rel_path` (relative to the workspace root) inside the scanned
/// scope for the ADR-0077 § D7 Layer-2 clause?
///
/// **The staging is complete.** § D7 names both
/// `crates/overdrive-core/src/**` and
/// `crates/overdrive-control-plane/src/**` as the scope. Unit A
/// migrated sites 1–8 (all in the control-plane crate) and scoped this
/// predicate to that crate while sites 9
/// (`backend_discovery_bridge.rs`) and 10 (`service_lifecycle.rs`)
/// still carried literals — deliberately narrow rather than green over
/// a known-defective site, and never a per-site allowlist. ADR-0079
/// § D4 landed both Unit-B sites on `LogicalTimestamp::dominating`, and
/// § D6 widens the scope here in that same change.
///
/// Both crates' `src/` trees are now in scope; `tests/**` never is (the
/// clause guards production source only), and `src/testing/**` is
/// excluded for the scanner-capability reason below.
fn logical_timestamp_literal_path_in_scope(rel_path: &Path) -> bool {
    let s = rel_path.to_string_lossy().replace('\\', "/");
    if !rel_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("rs")) {
        return false;
    }
    // `src/testing/**` is excluded because it is test-support code that
    // never enters a production build, but is gated at its *declaration*
    // rather than in-file: `overdrive-core/src/lib.rs` declares it
    // `#[cfg(any(test, feature = "test-utils"))] pub mod testing;`, so the
    // files under `src/testing/` carry no `#[cfg(test)]` attribute of
    // their own. A purely in-file scanner (which this is — it never reads
    // the declaring `lib.rs`) therefore cannot see the gate and would
    // flag e.g. `src/testing/observation_store.rs`'s `fn ts(..)` fixture
    // helper as production code. The path exclusion encodes what the
    // declaration already guarantees. It was unreachable while the scope
    // below was control-plane-only; with `overdrive-core` now in scope
    // (ADR-0079 § D6) it is LOAD-BEARING — it is the only thing keeping
    // `src/testing/observation_store.rs` out of the census.
    if s.contains("/src/testing/") {
        return false;
    }
    s.contains("crates/overdrive-control-plane/src/")
        || s.contains("overdrive-control-plane/src/")
        || s.contains("crates/overdrive-core/src/")
        || s.contains("overdrive-core/src/")
}

/// Dispatch the ADR-0077 § D7 Layer-2 `LogicalTimestamp { .. }` clause
/// across the workspace, path-scoped by
/// [`logical_timestamp_literal_path_in_scope`].
fn scan_logical_timestamp_literal_workspace(
    classes: &[(String, PathBuf, Option<String>)],
    metadata: &cargo_metadata::Metadata,
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    let workspace_root = Path::new(metadata.workspace_root.as_str())
        .canonicalize()
        .unwrap_or_else(|_| metadata.workspace_root.clone().into_std_path_buf());
    for (_name, root, _class) in classes {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(&workspace_root).unwrap_or(&rs).to_path_buf();
            if !logical_timestamp_literal_path_in_scope(&rel) {
                continue;
            }
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_logical_timestamp_literal(&source, &rel) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

// -----------------------------------------------------------------------------
// Crash-observability struct-literal lint clause — ADR-0078 § Enforcement
// Layer 2
// -----------------------------------------------------------------------------
//
// ADR-0078 § D1/§ D2 make `CrashFacts::advance(prior, next_state)` the ONLY
// producer of `AllocStatusRow.last_terminated` and `.restart_count`, and
// `build_alloc_status_row` the ONLY caller of `advance`. Layer 1 gets most of
// the way there: `prior` is a required builder parameter (no default, no
// builder-pattern setter), and because the builder computes the facts itself
// from the same `state` it writes, no call site can supply a value at all.
//
// The residual path Layer 1 cannot close is a RAW struct literal. `AllocStatusRow`'s
// fields are all `pub` (the wire projection, the reconcilers, and the rkyv
// archived surface all read them), so
// `AllocStatusRow { …, last_terminated: None, restart_count: 0 }` remains
// syntactically constructible outside the builder. It compiles, it satisfies
// every other lint, and it silently resets the restart counter on every write —
// exactly the shape the exit observer carried before ADR-0078 § D2 site 7
// routed it through the builder. This clause is Layer 2: it makes that residual
// path fail CI.
//
// Direct precedent: ADR-0048's variant-construction clause
// ([`scan_for_envelope_variant_construction`]) and ADR-0077 § D7 Layer 2
// ([`scan_source_logical_timestamp_literal`]), same mechanism. Purely
// syntactic; imports no `overdrive-*` crate, so `.claude/rules/development.md`
// § "xtask is build / test / dev orchestration, NOT a runtime entry point"
// stays intact.
//
// Exemptions, all structural rather than per-site allowlists:
//
//   - `#[cfg(test)]` items and `src/testing/**`. A fixture pinning a specific
//     `restart_count` is stating the PRECONDITION of a scenario, not minting a
//     production row; those fixtures are exactly what exercises the contract.
//   - The defining `impl` blocks. `CrashFacts::advance` and
//     `LastTerminated::from_superseded` construct via `Self { .. }` (which this
//     scanner does not match), but a future author writing the type's name
//     explicitly inside its own `impl` is equally entitled to.
//   - The single sanctioned constructor `build_alloc_status_row`. This is the
//     direct analogue of the `impl LogicalTimestamp` exemption on the ADR-0077
//     clause: the one function whose whole job is to produce the value, and the
//     one the ADR routes every production writer through. Without it the clause
//     would flag the very site § D2 designates as correct. It is a NAMED
//     function, not a path allowlist — moving a raw literal into a differently
//     named helper does not inherit the exemption.

/// The types whose struct-literal construction this clause bans.
///
/// `AllocStatusRow` is the public alias (currently `= AllocStatusRowV3`);
/// both names are listed so an author who reaches past the alias is caught
/// too. `LastTerminated` and `CrashFacts` have zero pre-existing literals
/// anywhere, so ADR-0077's staged-scope problem does not recur for them.
const CRASH_OBSERVABILITY_TYPES: &[&str] =
    &["LastTerminated", "CrashFacts", "AllocStatusRow", "AllocStatusRowV3"];

/// The one function entitled to construct an `AllocStatusRow` literal —
/// the action shim's builder, which derives the crash-observability pair
/// via `CrashFacts::advance` from its required `prior` parameter.
const ALLOC_ROW_SANCTIONED_CONSTRUCTOR: &str = "build_alloc_status_row";

/// The sanctioned path, named in the violation's help text.
const CRASH_OBSERVABILITY_REPLACEMENT: &str = "build_alloc_status_row(.., prior) — which derives both fields via \
     CrashFacts::advance(prior, state)";

/// Is this `impl` block the defining `impl` for one of the banned types?
fn is_crash_observability_impl(item_impl: &syn::ItemImpl) -> bool {
    let syn::Type::Path(type_path) = &*item_impl.self_ty else { return false };
    type_path
        .path
        .segments
        .last()
        .is_some_and(|seg| CRASH_OBSERVABILITY_TYPES.iter().any(|t| seg.ident == t))
}

/// Visitor that flags banned crash-observability struct literals outside
/// `#[cfg(test)]` context, outside the defining `impl` blocks, and outside
/// the sanctioned constructor.
struct CrashObservabilityLiteralCollector<'a> {
    file: &'a Path,
    violations: Vec<Violation>,
    /// Number of `#[cfg(test)]`-attributed items currently open.
    cfg_test_depth: usize,
    /// Depth of currently-open defining `impl` blocks.
    in_defining_impl_depth: usize,
    /// Depth of currently-open sanctioned-constructor bodies.
    in_sanctioned_ctor_depth: usize,
}

impl<'a> CrashObservabilityLiteralCollector<'a> {
    const fn new(file: &'a Path) -> Self {
        Self {
            file,
            violations: Vec::new(),
            cfg_test_depth: 0,
            in_defining_impl_depth: 0,
            in_sanctioned_ctor_depth: 0,
        }
    }

    const fn is_exempt_context(&self) -> bool {
        self.cfg_test_depth > 0
            || self.in_defining_impl_depth > 0
            || self.in_sanctioned_ctor_depth > 0
    }
}

impl<'ast> Visit<'ast> for CrashObservabilityLiteralCollector<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_item_mod(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        let cfg_pushed = has_cfg_test_attr(&node.attrs);
        if cfg_pushed {
            self.cfg_test_depth += 1;
        }
        let ctor_pushed = node.sig.ident == ALLOC_ROW_SANCTIONED_CONSTRUCTOR;
        if ctor_pushed {
            self.in_sanctioned_ctor_depth += 1;
        }
        visit::visit_item_fn(self, node);
        if ctor_pushed {
            self.in_sanctioned_ctor_depth -= 1;
        }
        if cfg_pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_impl_item_fn(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let cfg_pushed = has_cfg_test_attr(&node.attrs);
        if cfg_pushed {
            self.cfg_test_depth += 1;
        }
        let impl_pushed = is_crash_observability_impl(node);
        if impl_pushed {
            self.in_defining_impl_depth += 1;
        }
        visit::visit_item_impl(self, node);
        if impl_pushed {
            self.in_defining_impl_depth -= 1;
        }
        if cfg_pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        let banned = node
            .path
            .segments
            .last()
            .and_then(|seg| CRASH_OBSERVABILITY_TYPES.iter().find(|t| seg.ident == **t));
        if let Some(type_name) = banned
            && !self.is_exempt_context()
        {
            let start = node.path.segments.first().map_or_else(
                || node.brace_token.span.join().start(),
                |seg| seg.ident.span().start(),
            );
            self.violations.push(Violation {
                file: self.file.to_path_buf(),
                line: start.line,
                column: start.column + 1,
                banned_path: format!("{type_name} {{ .. }}"),
                replacement_trait: CRASH_OBSERVABILITY_REPLACEMENT.to_owned(),
                kind: BannedKind::CrashObservabilityStructLiteral,
            });
        }
        visit::visit_expr_struct(self, node);
    }
}

/// Scan `source` for banned crash-observability struct-literal expressions.
///
/// Purely syntactic — no `overdrive-*` import per the xtask boundary in
/// `.claude/rules/development.md` § "xtask is build / test / dev
/// orchestration, NOT a runtime entry point".
///
/// # Errors
///
/// Returns `Err` when `source` fails to parse as a Rust file. Callers
/// in [`scan_workspace`] ignore the error — the file will fail
/// `cargo check` regardless — matching the convention used by the other
/// `scan_source_*` entry points in this module.
pub fn scan_source_crash_observability_literal(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = CrashObservabilityLiteralCollector::new(&file);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Is `rel_path` (relative to the workspace root) inside the scanned
/// scope for the ADR-0078 § Enforcement Layer-2 clause?
///
/// Scope is `crates/overdrive-core/src/**` and
/// `crates/overdrive-control-plane/src/**` — the two crates ADR-0078
/// names. Unlike ADR-0077 § D7's clause, this one is NOT staged: the
/// census (see `crash_observability_literal_real_src_is_clean`) confirms
/// every hit in both trees is already exempt today, so the full scope
/// lands with the ADR.
///
/// `src/testing/**` is excluded because it is test-support code that
/// never enters a production build, but is gated at its *declaration*
/// rather than in-file: `overdrive-core/src/lib.rs` declares it
/// `#[cfg(any(test, feature = "test-utils"))] pub mod testing;`, so the
/// files under `src/testing/` carry no `#[cfg(test)]` attribute of their
/// own. A purely in-file scanner (which this is) cannot see the gate; the
/// path exclusion encodes what the declaration already guarantees.
///
/// `crates/overdrive-sim/src/invariants/**` constructs rows but is
/// outside the scanned crates by design — those are DST scenario drivers,
/// not control-plane writers.
fn crash_facts_literal_path_in_scope(rel_path: &Path) -> bool {
    let s = rel_path.to_string_lossy().replace('\\', "/");
    if !rel_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("rs")) {
        return false;
    }
    if s.contains("/src/testing/") {
        return false;
    }
    s.contains("crates/overdrive-control-plane/src/")
        || s.contains("overdrive-control-plane/src/")
        || s.contains("crates/overdrive-core/src/")
        || s.contains("overdrive-core/src/")
}

/// Dispatch the ADR-0078 § Enforcement Layer-2 clause across the
/// workspace, path-scoped by [`crash_facts_literal_path_in_scope`].
fn scan_crash_observability_literal_workspace(
    classes: &[(String, PathBuf, Option<String>)],
    metadata: &cargo_metadata::Metadata,
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    let workspace_root = Path::new(metadata.workspace_root.as_str())
        .canonicalize()
        .unwrap_or_else(|_| metadata.workspace_root.clone().into_std_path_buf());
    for (_name, root, _class) in classes {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(&workspace_root).unwrap_or(&rs).to_path_buf();
            if !crash_facts_literal_path_in_scope(&rel) {
                continue;
            }
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_crash_observability_literal(&source, &rel) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

// -----------------------------------------------------------------------------
// Cloud-hypervisor argv literal-ban clauses — DWD-09 clauses 1-3 (brief.md §113)
// -----------------------------------------------------------------------------
//
// brief.md §102/§113: `--disk`, Landlock rules, and `--seccomp` each have
// exactly one producing site in the workspace; the `xtask dst-lint` clause is
// "the half of the unrepresentable claim that is not carried by the type
// system" (§102). `CloudHypervisorVmm::create`
// (`crates/overdrive-host/src/vmm.rs`) is the ONE function that renders the
// `cloud-hypervisor` argv (identified from step 01-06's landed `create`,
// which is where `--disk` and `--seccomp` already live; `--landlock-rules` is
// Slice 03 scope and does not exist in tree yet — this clause is
// forward-looking for it, exactly like the ADR-0077 staged-scope precedent).
//
// Direct precedent: [`scan_source_crash_observability_literal`], same
// mechanism (exempt `#[cfg(test)]` + the one sanctioned production site). The
// sanctioned-site gate here combines TWO conditions (unlike the single-name
// `ALLOC_ROW_SANCTIONED_CONSTRUCTOR` match): the enclosing FILE must be the
// renderer file, AND the enclosing FN must be named `create` — `create`
// alone is too common a method name across the workspace to trust as a
// global function-name allowlist the way `build_alloc_status_row` is.

/// The `"--disk"` argv literal — DWD-09 clause 1.
const CH_DISK_ARG: &str = "--disk";
/// The `"--landlock-rules"` argv literal — DWD-09 clause 2 (forward-looking;
/// Slice 03 scope, not yet rendered anywhere in tree).
const CH_LANDLOCK_RULES_ARG: &str = "--landlock-rules";
/// The `"--seccomp"` argv literal — DWD-09 clause 3.
const CH_SECCOMP_ARG: &str = "--seccomp";

/// The one file allowed to render cloud-hypervisor argv literals — matched
/// as a path suffix so both the `crates/`-prefixed and bare relative forms
/// (the two shapes [`scan_workspace`]'s dispatch loops produce) match.
const CH_ARGV_RENDERER_FILE_SUFFIX: &str = "overdrive-host/src/vmm.rs";
/// The one function inside [`CH_ARGV_RENDERER_FILE_SUFFIX`] allowed to
/// construct these literals — `CloudHypervisorVmm::create`, identified from
/// step 01-06's landed implementation (brief.md §113's `to_disk_arg` /
/// `landlock_grant` / `seccomp_arg` naming is the VALUE-rendering half; the
/// FLAG-NAME literals `--disk`/`--landlock-rules`/`--seccomp` are rendered
/// at the `create` call site that consumes those values).
const CH_ARGV_RENDERER_FNS: &[&str] = &["create", "build_confined_command"];
/// The sanctioned path, named in every CH-argv-literal violation's help
/// text.
const CH_ARGV_RENDERER_REPLACEMENT: &str = "CloudHypervisorVmm::create (crates/overdrive-host/src/vmm.rs) -- the \
     one sanctioned cloud-hypervisor argv renderer";

/// Is `rel_path` the one file allowed to render cloud-hypervisor argv
/// literals?
fn is_ch_argv_renderer_file(rel_path: &Path) -> bool {
    let s = rel_path.to_string_lossy().replace('\\', "/");
    s.ends_with(CH_ARGV_RENDERER_FILE_SUFFIX)
}

/// Visitor shared by the three cloud-hypervisor argv literal-ban clauses.
/// Flags occurrences of `needle` as a `syn::Lit::Str` string literal,
/// outside `#[cfg(test)]` context and outside the ONE sanctioned `(file,
/// fn)` pair — [`is_ch_argv_renderer_file`] gates the file (fixed at
/// construction, from the path passed to
/// [`scan_source_ch_disk_arg_literal`] and its two siblings),
/// [`CH_ARGV_RENDERER_FNS`] gates the enclosing function name.
struct CloudHypervisorArgLiteralCollector<'a> {
    file: &'a Path,
    needle: &'static str,
    kind: BannedKind,
    violations: Vec<Violation>,
    /// Number of `#[cfg(test)]`-attributed items currently open.
    cfg_test_depth: usize,
    /// `true` iff `file` is [`CH_ARGV_RENDERER_FILE_SUFFIX`] — fixed for
    /// the lifetime of one scan.
    in_sanctioned_file: bool,
    /// Depth of currently-open [`CH_ARGV_RENDERER_FNS`] bodies. Only
    /// meaningful when `in_sanctioned_file` is `true`.
    in_sanctioned_fn_depth: usize,
}

impl<'a> CloudHypervisorArgLiteralCollector<'a> {
    fn new(file: &'a Path, needle: &'static str, kind: BannedKind) -> Self {
        Self {
            file,
            needle,
            kind,
            violations: Vec::new(),
            cfg_test_depth: 0,
            in_sanctioned_file: is_ch_argv_renderer_file(file),
            in_sanctioned_fn_depth: 0,
        }
    }

    const fn is_exempt_context(&self) -> bool {
        self.cfg_test_depth > 0 || (self.in_sanctioned_file && self.in_sanctioned_fn_depth > 0)
    }

    /// Is `ident` the sanctioned renderer function name? Only meaningful
    /// when combined with `in_sanctioned_file` — tracked by the two
    /// `visit_item*fn` overrides below.
    fn pushes_sanctioned_fn(&self, ident: &syn::Ident) -> bool {
        self.in_sanctioned_file && CH_ARGV_RENDERER_FNS.iter().any(|fn_name| ident == fn_name)
    }
}

impl<'ast> Visit<'ast> for CloudHypervisorArgLiteralCollector<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_item_mod(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        let cfg_pushed = has_cfg_test_attr(&node.attrs);
        if cfg_pushed {
            self.cfg_test_depth += 1;
        }
        let fn_pushed = self.pushes_sanctioned_fn(&node.sig.ident);
        if fn_pushed {
            self.in_sanctioned_fn_depth += 1;
        }
        visit::visit_item_fn(self, node);
        if fn_pushed {
            self.in_sanctioned_fn_depth -= 1;
        }
        if cfg_pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        let cfg_pushed = has_cfg_test_attr(&node.attrs);
        if cfg_pushed {
            self.cfg_test_depth += 1;
        }
        let fn_pushed = self.pushes_sanctioned_fn(&node.sig.ident);
        if fn_pushed {
            self.in_sanctioned_fn_depth += 1;
        }
        visit::visit_impl_item_fn(self, node);
        if fn_pushed {
            self.in_sanctioned_fn_depth -= 1;
        }
        if cfg_pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_expr_lit(&mut self, node: &'ast syn::ExprLit) {
        if let syn::Lit::Str(s) = &node.lit
            && s.value() == self.needle
            && !self.is_exempt_context()
        {
            let start = s.span().start();
            self.violations.push(Violation {
                file: self.file.to_path_buf(),
                line: start.line,
                column: start.column + 1,
                banned_path: format!("\"{}\"", self.needle),
                replacement_trait: CH_ARGV_RENDERER_REPLACEMENT.to_owned(),
                kind: self.kind,
            });
        }
        visit::visit_expr_lit(self, node);
    }
}

/// Scan `source` for `"--disk"` string literals outside the sanctioned
/// cloud-hypervisor argv renderer — DWD-09 clause 1.
///
/// # Errors
///
/// Returns `Err` when `source` fails to parse as a Rust file, matching the
/// convention used by the other `scan_source_*` entry points in this
/// module.
pub fn scan_source_ch_disk_arg_literal(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = CloudHypervisorArgLiteralCollector::new(
        &file,
        CH_DISK_ARG,
        BannedKind::CloudHypervisorDiskArgLiteral,
    );
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Scan `source` for `"--landlock-rules"` string literals outside the
/// sanctioned cloud-hypervisor argv renderer — DWD-09 clause 2.
///
/// # Errors
///
/// See [`scan_source_ch_disk_arg_literal`].
pub fn scan_source_ch_landlock_rules_arg_literal(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = CloudHypervisorArgLiteralCollector::new(
        &file,
        CH_LANDLOCK_RULES_ARG,
        BannedKind::CloudHypervisorLandlockRulesArgLiteral,
    );
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Scan `source` for `"--seccomp"` string literals outside the sanctioned
/// cloud-hypervisor argv renderer — DWD-09 clause 3.
///
/// # Errors
///
/// See [`scan_source_ch_disk_arg_literal`].
pub fn scan_source_ch_seccomp_arg_literal(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = CloudHypervisorArgLiteralCollector::new(
        &file,
        CH_SECCOMP_ARG,
        BannedKind::CloudHypervisorSeccompArgLiteral,
    );
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Dispatch all three cloud-hypervisor argv literal-ban clauses across every
/// workspace crate's `src/` tree (not just `core` — these are
/// CLI-argument-shaped string literals a duplicate copy could introduce in
/// any adapter crate, e.g. `overdrive-worker` or `overdrive-cli`) — EXCEPT
/// `xtask` itself. `xtask` is excluded, not merely `#[cfg(test)]`-exempted:
/// this very clause's own needle constants
/// ([`CH_DISK_ARG`]/[`CH_LANDLOCK_RULES_ARG`]/[`CH_SECCOMP_ARG`]) are
/// production-scope `"--disk"`/`"--landlock-rules"`/`"--seccomp"` string
/// literals in `xtask/src/dst_lint.rs` by construction — the scanner has to
/// know the banned string to look for it — so scanning `xtask` would make
/// the clause self-flag its own declaration on every run. Mirrors how
/// [`scan_live_literal_workspace`]'s path-scope never reaches
/// `xtask/src/dst_lint.rs` even though that clause's own needle comparison
/// (`if inner == "live"`) contains the literal too.
fn scan_ch_argv_literal_workspace(
    classes: &[(String, PathBuf, Option<String>)],
    metadata: &cargo_metadata::Metadata,
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    let workspace_root = Path::new(metadata.workspace_root.as_str())
        .canonicalize()
        .unwrap_or_else(|_| metadata.workspace_root.clone().into_std_path_buf());
    for (name, root, _class) in classes {
        if name == "xtask" {
            continue;
        }
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(&workspace_root).unwrap_or(&rs).to_path_buf();
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_ch_disk_arg_literal(&source, &rel) {
                violations.extend(found);
            }
            if let Ok(found) = scan_source_ch_landlock_rules_arg_literal(&source, &rel) {
                violations.extend(found);
            }
            if let Ok(found) = scan_source_ch_seccomp_arg_literal(&source, &rel) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

// -----------------------------------------------------------------------------
// `MemoryPlan { .. }` struct-literal lint clause — DWD-09 clause 4
// -----------------------------------------------------------------------------
//
// brief.md §102/§113: `MemoryPlan`'s two fields are private, so
// `MemoryPlan { .. }` is already unconstructible outside
// `overdrive-core::vm::config` by rustc's own privacy rules — this clause is
// the structural, forward-looking guard against a future visibility
// relaxation silently reopening D2.3's "guest_bytes == cgroup_max_bytes is
// not representable" invariant, mirroring the ADR-0078 `LastTerminated {
// .. }` literal ban already in tree (same table row, brief.md §113).

/// The type whose struct-literal construction this clause bans outside
/// `overdrive-core`.
const MEMORY_PLAN_TYPE: &str = "MemoryPlan";
/// The sanctioned path, named in the violation's help text.
const MEMORY_PLAN_REPLACEMENT: &str = "MemoryPlan::derive(declared) -- the only constructor (ADR-0082 \
     §D2.3); construct only within overdrive-core";

/// Visitor that flags `MemoryPlan { .. }` struct-literal expressions,
/// outside `#[cfg(test)]` context. Dispatched only over files already
/// path-scoped OUTSIDE `overdrive-core` by
/// [`memory_plan_literal_path_in_scope`] — production code inside
/// `overdrive-core` is out of scope entirely (that is where the type is
/// legitimately constructed, per its own single sanctioned constructor
/// `MemoryPlan::derive`).
struct MemoryPlanLiteralCollector<'a> {
    file: &'a Path,
    violations: Vec<Violation>,
    cfg_test_depth: usize,
}

impl<'a> MemoryPlanLiteralCollector<'a> {
    const fn new(file: &'a Path) -> Self {
        Self { file, violations: Vec::new(), cfg_test_depth: 0 }
    }
}

impl<'ast> Visit<'ast> for MemoryPlanLiteralCollector<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_item_mod(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_item_fn(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        let pushed = has_cfg_test_attr(&node.attrs);
        if pushed {
            self.cfg_test_depth += 1;
        }
        visit::visit_impl_item_fn(self, node);
        if pushed {
            self.cfg_test_depth -= 1;
        }
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        let is_target = node.path.segments.last().is_some_and(|seg| seg.ident == MEMORY_PLAN_TYPE);
        if is_target && self.cfg_test_depth == 0 {
            let start = node.path.segments.first().map_or_else(
                || node.brace_token.span.join().start(),
                |seg| seg.ident.span().start(),
            );
            self.violations.push(Violation {
                file: self.file.to_path_buf(),
                line: start.line,
                column: start.column + 1,
                banned_path: format!("{MEMORY_PLAN_TYPE} {{ .. }}"),
                replacement_trait: MEMORY_PLAN_REPLACEMENT.to_owned(),
                kind: BannedKind::MemoryPlanStructLiteral,
            });
        }
        visit::visit_expr_struct(self, node);
    }
}

/// Scan `source` for `MemoryPlan { .. }` struct-literal expressions.
///
/// # Errors
///
/// Returns `Err` when `source` fails to parse as a Rust file, matching the
/// convention used by the other `scan_source_*` entry points in this
/// module.
pub fn scan_source_memory_plan_literal(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = MemoryPlanLiteralCollector::new(&file);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Is `rel_path` inside the scanned scope for the `MemoryPlan`
/// struct-literal clause — i.e. every crate EXCEPT `overdrive-core`?
fn memory_plan_literal_path_in_scope(rel_path: &Path) -> bool {
    let s = rel_path.to_string_lossy().replace('\\', "/");
    if !rel_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("rs")) {
        return false;
    }
    !(s.contains("crates/overdrive-core/src/") || s.contains("overdrive-core/src/"))
}

/// Dispatch the `MemoryPlan` struct-literal clause across every workspace
/// crate's `src/` tree EXCEPT `overdrive-core`.
fn scan_memory_plan_literal_workspace(
    classes: &[(String, PathBuf, Option<String>)],
    metadata: &cargo_metadata::Metadata,
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    let workspace_root = Path::new(metadata.workspace_root.as_str())
        .canonicalize()
        .unwrap_or_else(|_| metadata.workspace_root.clone().into_std_path_buf());
    for (_name, root, _class) in classes {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(&workspace_root).unwrap_or(&rs).to_path_buf();
            if !memory_plan_literal_path_in_scope(&rel) {
                continue;
            }
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_memory_plan_literal(&source, &rel) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

/// DWD-09 clause 5 — the exact file this clause is scoped to. Purely a
/// path-equality check (not a directory prefix like the other clauses'
/// `path_in_scope` predicates) because the clause is about ONE specific
/// function's loop body, not a crate-wide banned-symbol rule.
const RELEASE_SUPERVISION_SCOPED_FILE: &str = "worker/exit_observer.rs";

/// Collects `release_supervision` method-call sites in a source file,
/// tracking whether each is lexically nested inside a `match` expression
/// (`match_depth > 0`). Purely syntactic — no `overdrive-*` import, per
/// the xtask boundary in `.claude/rules/development.md` § "xtask is
/// build / test / dev orchestration, NOT a runtime entry point".
struct ReleaseSupervisionCollector {
    /// Every `release_supervision(...)` call site found, in visitation
    /// order, paired with whether it was nested inside a `match` at the
    /// time it was visited.
    calls: Vec<(proc_macro2::LineColumn, bool)>,
    match_depth: usize,
}

impl ReleaseSupervisionCollector {
    const fn new() -> Self {
        Self { calls: Vec::new(), match_depth: 0 }
    }
}

impl<'ast> Visit<'ast> for ReleaseSupervisionCollector {
    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        self.match_depth += 1;
        visit::visit_expr_match(self, node);
        self.match_depth -= 1;
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if node.method == "release_supervision" {
            self.calls.push((node.method.span().start(), self.match_depth > 0));
        }
        visit::visit_expr_method_call(self, node);
    }
}

/// Scan `source` for the `release_supervision` placement clause.
///
/// The loop body must contain EXACTLY ONE `release_supervision` call,
/// and it must NOT be nested inside a `match` expression. Returns one
/// [`Violation`] per offending call site — either every call beyond the
/// first (a `count > 1` violation), or any call found inside a `match`
/// (a `match_depth > 0` violation), or both simultaneously.
///
/// # Errors
///
/// Returns `Err` when `source` fails to parse as a Rust file, matching
/// the convention used by the other `scan_source_*` entry points in this
/// module.
pub fn scan_source_release_supervision_placement(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = ReleaseSupervisionCollector::new();
    collector.visit_file(&parsed);

    let mut violations = Vec::new();
    for (index, (loc, in_match)) in collector.calls.iter().enumerate() {
        // Every call beyond the first is a "more than one call" violation
        // regardless of match-nesting; a call inside a `match` is ALSO a
        // violation regardless of its ordinal position. The two reject
        // conditions are independent (AC-5: "more than one ... call, OR
        // one placed inside `match outcome`").
        let too_many = index > 0;
        if too_many || *in_match {
            violations.push(Violation {
                file: file.clone(),
                line: loc.line,
                column: loc.column + 1,
                banned_path: "release_supervision(..)".to_owned(),
                replacement_trait: "exactly one release_supervision(..) call, at the bottom of \
                                     the loop body, outside match outcome"
                    .to_owned(),
                kind: BannedKind::ReleaseSupervisionMisplacement,
            });
        }
    }
    Ok(violations)
}

// -----------------------------------------------------------------------------
// DWD-24 — the retired driver-start text grammar must not come back
// -----------------------------------------------------------------------------

/// Scan `source` for the RETIRED driver-start shapes (ADR-0032 amendment
/// 2026-08-16 / DWD-24):
///
/// (a) a `StartRejected` variant carrying a `reason: String` field, and
/// (b) any function named `classify_driver_failure`.
///
/// Rust's own exhaustiveness already forces the typed conversion to cover
/// every class, and the behavioral suites pin the operator outcomes. This
/// clause closes the third, different question: that nobody reintroduces
/// the stringly-typed boundary or a second text classifier beside the
/// total conversion. The three layers are orthogonal on purpose — no text
/// convention is trusted as a contract.
///
/// # Errors
///
/// Returns `Err` when `source` does not parse as Rust.
pub fn scan_source_retired_driver_start_grammar(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = RetiredDriverStartGrammarCollector::new(&file);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// AST collector for [`scan_source_retired_driver_start_grammar`].
struct RetiredDriverStartGrammarCollector {
    file: PathBuf,
    violations: Vec<Violation>,
}

impl RetiredDriverStartGrammarCollector {
    fn new(file: &Path) -> Self {
        Self { file: file.to_path_buf(), violations: Vec::new() }
    }

    fn push(&mut self, span: proc_macro2::Span, banned: &str, replacement: &str) {
        let loc = span.start();
        self.violations.push(Violation {
            file: self.file.clone(),
            line: loc.line,
            column: loc.column + 1,
            banned_path: banned.to_owned(),
            replacement_trait: replacement.to_owned(),
            kind: BannedKind::RetiredDriverStartGrammar,
        });
    }
}

impl<'ast> Visit<'ast> for RetiredDriverStartGrammarCollector {
    fn visit_item_enum(&mut self, node: &'ast syn::ItemEnum) {
        // Scoped to the PORT error type only. A sim adapter's own
        // fault-injection script may legitimately carry a `reason`
        // string (`SimDriver`'s `FailureMode::StartRejected`) — that is
        // an injected input, not the driver-to-shim boundary this
        // amendment retired, and flagging it would be a false positive.
        if node.ident == "DriverError" {
            for variant in &node.variants {
                if variant.ident != "StartRejected" {
                    continue;
                }
                for field in &variant.fields {
                    let Some(ident) = field.ident.as_ref() else { continue };
                    if ident == "reason" {
                        self.push(
                            ident.span(),
                            "DriverError::StartRejected { reason: String }",
                            "StartRejected { failure: DriverStartFailure } — the typed cause \
                             plus a separately preserved verbatim detail (ADR-0083 §D5)",
                        );
                    }
                }
            }
        }
        syn::visit::visit_item_enum(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if node.sig.ident == "classify_driver_failure" {
            self.push(
                node.sig.ident.span(),
                "fn classify_driver_failure(..)",
                "impl From<&DriverStartFailure> for TransitionReason — the total, core-owned \
                 conversion; the action shim never classifies text",
            );
        }
        syn::visit::visit_item_fn(self, node);
    }
}

/// Dispatch the DWD-24 retired-grammar clause across every workspace
/// crate's `src/` tree. Deliberately NOT scoped to one file: the point is
/// that neither shape may reappear ANYWHERE, including in a new crate.
fn scan_retired_driver_start_grammar_workspace(
    classes: &[(String, PathBuf, Option<String>)],
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    for (_name, root, _class) in classes {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(root).unwrap_or(&rs).to_path_buf();
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_retired_driver_start_grammar(&source, &rel) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

/// Dispatch the `release_supervision` placement clause against
/// [`RELEASE_SUPERVISION_SCOPED_FILE`] only, across every workspace
/// crate's `src/` tree. In practice this finds the file in exactly one
/// crate (`overdrive-control-plane`); walking every crate rather than
/// hardcoding the crate name keeps the clause resilient to a future
/// module relocation.
fn scan_release_supervision_placement_workspace(
    classes: &[(String, PathBuf, Option<String>)],
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    for (_name, root, _class) in classes {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(root).unwrap_or(&rs).to_path_buf();
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if !rel_str.ends_with(RELEASE_SUPERVISION_SCOPED_FILE) {
                continue;
            }
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_release_supervision_placement(&source, &rel) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

// -----------------------------------------------------------------------------
// ban-infra-subprocess lint clause — ADR-0085 D8 / DDD-10
// -----------------------------------------------------------------------------
//
// The FINAL DELIVER slice of `subprocess-free-veth-provisioner` (GH #233):
// the structural door-lock that permanently bans re-introducing a named
// infra-CLI subprocess into the two impure shims the netlink swap cleaned
// (`veth_provisioner.rs`, `mtls_intercept.rs`).
//
// Mirrors the CH-argv literal-ban clause above (`syn::Lit::Str` match +
// `#[cfg(test)]` exemption) and the `// dst-lint: hashmap-ok` marker
// suppression, per ADR-0085 D8. Purely syntactic — no `overdrive-*` import
// — so the xtask boundary (`.claude/rules/development.md` § "xtask is build
// / test / dev orchestration") stays intact.

/// The seven named infra CLIs whose `Command::new("<tool>")` literal spawn is
/// banned in production `src/**` of runtime crates — ADR-0085 D8.
///
/// The list is the ENFORCED half of the D8 invariant: a `Command::new` call
/// whose first argument is a string literal equal to one of these is a
/// violation; a *variable*-binary spawn (`Command::new(var)`) is not (that
/// is the sanctioned Cloud Hypervisor / workload-driver shape).
pub const BANNED_INFRA_CLIS: &[&str] =
    &["ip", "nft", "ethtool", "sysctl", "tc", "bpftool", "iptables"];

/// Marker comment that suppresses an [`BannedKind::InfraSubprocessLiteral`]
/// violation on the same line or the following line. Format:
/// `// subprocess-ok: <reason>` (mirrors [`HASHMAP_OK_MARKER`]). Reserved
/// for a future sanctioned infra-CLI use; after this feature there are none.
const SUBPROCESS_OK_MARKER: &str = "subprocess-ok";

/// The remediation label rendered in the violation's help text and stored
/// in each violation's `replacement_trait` slot.
const INFRA_SUBPROCESS_REPLACEMENT: &str = "the in-process netlink / procfs port (overdrive-netlink) -- no named \
     infra-CLI subprocess (ADR-0085 D8)";

/// Pre-pass over raw source text — return the 1-based line numbers that
/// carry a `// subprocess-ok: …` marker comment. Mirrors
/// [`collect_hashmap_ok_lines`]: `syn` strips comments during parsing, so
/// the marker is recovered by a per-line text scan. A use site on line N is
/// permitted if line `N - 1` or line `N` carries the marker (preceding-line
/// and trailing same-line forms).
fn collect_subprocess_ok_lines(source: &str) -> std::collections::BTreeSet<usize> {
    let mut out = std::collections::BTreeSet::new();
    for (idx, line) in source.lines().enumerate() {
        if let Some(comment_start) = line.find("//") {
            let comment_body = &line[comment_start + 2..];
            if comment_body.trim_start().starts_with(SUBPROCESS_OK_MARKER) {
                out.insert(idx + 1); // lines are 1-based externally.
            }
        }
    }
    out
}

/// Is `rel_path` OUT of scope for the ban-infra-subprocess clause purely by
/// PATH (independent of crate class)?
///
/// Two path exclusions, both mirroring ADR-0085 D8:
///
/// - `overdrive-testing/src/**` — the dev-dep-only Tier-3 fixture crate that
///   legitimately shells `ip netns add`; excluded by scope even though it is
///   an `adapter-host` crate, because it never links into a production
///   binary (the same "own only what ships" discipline dst-lint uses to scan
///   only `core`).
/// - any `bin/` tooling path — `#[cfg(test)]` items and `bin/` tools are
///   exempt (mirrors dst-lint's src-only workspace walk).
///
/// The *class* exclusions (`binary`, `adapter-sim`) are enforced at the
/// workspace-dispatch level ([`scan_infra_subprocess_workspace`]), not here.
fn infra_subprocess_path_excluded(rel_path: &Path) -> bool {
    let s = rel_path.to_string_lossy().replace('\\', "/");
    if s.contains("overdrive-testing/src/") {
        return true;
    }
    // `bin/` tooling — match a `/bin/` path segment or a leading `bin/`.
    s.contains("/bin/") || s.starts_with("bin/")
}

/// Visitor that flags `Command::new("<tool>")` calls whose first argument is
/// a string literal equal to one of [`BANNED_INFRA_CLIS`], outside
/// `#[cfg(test)]` context and outside a `// subprocess-ok:`-marked line.
///
/// Detection is on the CALL expression, not on the string literal alone: the
/// literal must be the first argument of a `Command::new(...)` call (last two
/// path segments `Command`, `new`). This is what keeps the ban bounded to
/// `Command::new("ip")`-shaped literals and leaves `Command::new(var)` and a
/// bare `"ip"` literal used elsewhere untouched.
struct InfraSubprocessCollector<'a> {
    file: &'a Path,
    violations: Vec<Violation>,
    /// 1-based line numbers carrying a `// subprocess-ok:` marker. A
    /// violation on line N is suppressed if `N - 1` or `N` is in this set.
    subprocess_ok_lines: std::collections::BTreeSet<usize>,
    /// Number of `#[cfg(test)]`-attributed items currently open. When
    /// non-zero, suppress flagging — test fixtures may shell infra CLIs to
    /// construct kernel fixtures.
    cfg_test_depth: usize,
}

impl<'a> InfraSubprocessCollector<'a> {
    const fn new(file: &'a Path, subprocess_ok_lines: std::collections::BTreeSet<usize>) -> Self {
        Self { file, violations: Vec::new(), subprocess_ok_lines, cfg_test_depth: 0 }
    }

    /// Is the given 1-based line covered by a preceding-line or same-line
    /// `// subprocess-ok:` marker? Mirrors [`Collector::is_hashmap_ok_suppressed`].
    fn is_subprocess_ok_suppressed(&self, line: usize) -> bool {
        self.subprocess_ok_lines.contains(&line)
            || (line > 0 && self.subprocess_ok_lines.contains(&(line - 1)))
    }
}

/// If `call` is `Command::new("<tool>")` where `<tool>` is one of
/// [`BANNED_INFRA_CLIS`], return `(tool, line, column)` of the string
/// literal (1-based column). Returns `None` for any other shape — a
/// non-`Command::new` call, a `Command::new` with a non-literal first
/// argument (`Command::new(var)` / `Command::new(&wrapper[0])`), or a
/// literal that is not one of the seven tools (`Command::new("stat")`).
fn command_new_infra_literal(call: &syn::ExprCall) -> Option<(&'static str, usize, usize)> {
    // The callee must be a path ending in `Command::new`.
    let syn::Expr::Path(func_path) = call.func.as_ref() else {
        return None;
    };
    let segs: Vec<String> = func_path.path.segments.iter().map(|s| s.ident.to_string()).collect();
    let ends_with_command_new =
        segs.len() >= 2 && segs[segs.len() - 2] == "Command" && segs[segs.len() - 1] == "new";
    if !ends_with_command_new {
        return None;
    }
    // First argument must be a string literal equal to one of the seven.
    let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) = call.args.first()? else {
        return None;
    };
    let value = s.value();
    let tool = BANNED_INFRA_CLIS.iter().copied().find(|t| *t == value)?;
    let start = s.span().start();
    Some((tool, start.line, start.column + 1))
}

impl<'ast> Visit<'ast> for InfraSubprocessCollector<'_> {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_impl_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_mod(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if self.cfg_test_depth == 0
            && let Some((tool, line, column)) = command_new_infra_literal(node)
            && !self.is_subprocess_ok_suppressed(line)
        {
            self.violations.push(Violation {
                file: self.file.to_path_buf(),
                line,
                column,
                banned_path: format!("\"{tool}\""),
                replacement_trait: INFRA_SUBPROCESS_REPLACEMENT.to_owned(),
                kind: BannedKind::InfraSubprocessLiteral,
            });
        }
        visit::visit_expr_call(self, node);
    }
}

/// Scan `source` for `Command::new("<tool>")` calls with a banned infra-CLI
/// string-literal argument — ADR-0085 D8 / DDD-10.
///
/// Path-aware: returns an empty result for a path excluded by
/// [`infra_subprocess_path_excluded`] (the `overdrive-testing` fixture crate
/// or any `bin/` tooling path), mirroring how the CH-argv clause sanctions by
/// file path inside its own `scan_source_*` entry point. The *class*
/// exclusions (`binary` / `adapter-sim`) are applied by the caller
/// ([`scan_infra_subprocess_workspace`]).
///
/// Used in two places:
///
/// 1. [`scan_infra_subprocess_workspace`] applies this to every `.rs` file
///    under each in-scope crate's `src/` directory.
/// 2. The xtask self-test (`xtask/tests/dst_lint_infra_subprocess_self_test.rs`)
///    drives synthetic source through this entry point directly.
///
/// # Errors
///
/// Propagates `syn::parse_file` failures so callers can distinguish parse
/// errors from "file was clean".
pub fn scan_source_infra_subprocess(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    if infra_subprocess_path_excluded(&file) {
        return Ok(Vec::new());
    }
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let subprocess_ok_lines = collect_subprocess_ok_lines(source);
    let mut collector = InfraSubprocessCollector::new(&file, subprocess_ok_lines);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Dispatch the ban-infra-subprocess clause across the in-scope workspace
/// tree: every `.rs` file under the `src/` of a crate whose `crate_class ∈
/// {core, adapter-host}`, MINUS the explicit `overdrive-testing` exclusion.
///
/// `binary` (`overdrive-cli`, `xtask`) and `adapter-sim` (`overdrive-sim`)
/// crates are skipped by class. `overdrive-testing` is skipped by name (its
/// `netns.rs` legitimately shells `ip netns add`). `bin/` tooling never
/// enters because the walk collects `src/` only.
fn scan_infra_subprocess_workspace(
    classes: &[(String, PathBuf, Option<String>)],
    metadata: &cargo_metadata::Metadata,
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    let workspace_root = Path::new(metadata.workspace_root.as_str())
        .canonicalize()
        .unwrap_or_else(|_| metadata.workspace_root.clone().into_std_path_buf());
    for (name, root, class) in classes {
        let in_class = matches!(class.as_deref(), Some("core" | "adapter-host"));
        if !in_class || name == "overdrive-testing" {
            continue;
        }
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(&workspace_root).unwrap_or(&rs).to_path_buf();
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_infra_subprocess(&source, &rel) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

/// Run ONLY the ban-infra-subprocess clause over the workspace rooted at
/// `manifest_path`, returning its violations.
///
/// Reads `cargo metadata` to resolve each crate's `crate_class`, then
/// dispatches [`scan_infra_subprocess_workspace`].
///
/// This is the door-lock entry point the self-test's
/// `s_lint_05_scanner_passes_on_the_migrated_tree` drives — it isolates this
/// clause so unrelated `scan_workspace` violations cannot mask (or forge)
/// the zero-violation guarantee. The full gate ([`scan_workspace`]) invokes
/// the same [`scan_infra_subprocess_workspace`] dispatch alongside every
/// other clause.
///
/// # Errors
///
/// Propagates `cargo metadata` / filesystem read failures.
pub fn scan_infra_subprocess_from_manifest(manifest_path: &Path) -> Result<Vec<Violation>> {
    let metadata = cargo_metadata::MetadataCommand::new()
        .manifest_path(manifest_path)
        .no_deps()
        .exec()
        .with_context(|| format!("cargo metadata for {}", manifest_path.display()))?;
    let classes = collect_crate_classes(&metadata);
    scan_infra_subprocess_workspace(&classes, &metadata)
}

/// Build the `(name, crate_root, crate_class)` triples for every workspace
/// member. Shared by [`scan_workspace`] and
/// [`scan_infra_subprocess_from_manifest`] so the two agree on how
/// `crate_class` is read from `package.metadata.overdrive`.
fn collect_crate_classes(
    metadata: &cargo_metadata::Metadata,
) -> Vec<(String, PathBuf, Option<String>)> {
    let mut classes: Vec<(String, PathBuf, Option<String>)> = Vec::new();
    for pkg in &metadata.workspace_packages() {
        let pkg_root = Path::new(&pkg.manifest_path)
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let class = pkg
            .metadata
            .get("overdrive")
            .and_then(|m| m.get("crate_class"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        classes.push((pkg.name.clone(), pkg_root, class));
    }
    classes
}

// -----------------------------------------------------------------------------
// Reconciler purity firewall (ADR-0086 D7) — whole-crate scan of
// overdrive-reconcilers/src with a `hydrate_*` allowlist
// -----------------------------------------------------------------------------
//
// Moving the reconciler impls off the `crate_class = "core"` whole-crate
// [`scan_source`] scan removed the pure `reconcile` bodies AND their transitive
// pure helpers from the banned-symbol net. This clause restores it: it scans the
// ENTIRE `overdrive-reconcilers/src/**` for the banned impurity symbols
// (`Instant::now`, `SystemTime::now`, any `tokio::*` / `rand::*` path, raw
// `HashMap` / `HashSet`), suppressing ONLY inside `#[cfg(test)]` items and inside
// any `async fn hydrate_*` body (the one legitimately-impure surface). Pure-syn
// AST walk; imports no `overdrive-*` crate, so the xtask boundary
// (`.claude/rules/development.md` § "xtask is build / test / dev orchestration")
// holds.

/// Impurity symbols banned on the PURE surfaces of `overdrive-reconcilers`
/// (ADR-0086 D7). Matched like [`BANNED_APIS`] (segment-aligned suffix) —
/// catches `Instant::now` after `use std::time::Instant;` and the fully
/// qualified form. `tokio::*` and `rand::*` are matched separately by
/// first-segment (a prefix ban), and `HashMap` / `HashSet` by last-segment.
const RECONCILER_BANNED_NOW_APIS: &[&str] =
    &["std::time::Instant::now", "std::time::SystemTime::now", "std::thread::sleep"];

/// First path segments whose ANY use on a pure reconciler surface is banned —
/// the `tokio::*` / `rand::*` prefix ban (ADR-0086 D7). `tokio::spawn`,
/// `tokio::time::sleep`, `tokio::sync::Mutex`, `rand::random`,
/// `rand::thread_rng`, `rand::Rng` all carry one of these as their first
/// segment.
const RECONCILER_BANNED_FIRST_SEGMENTS: &[&str] = &["tokio", "rand"];

/// The replacement-trait label rendered for a [`BannedKind::ReconcilerImpurity`]
/// violation (the `Violation` struct expects a single string).
const RECONCILER_IMPURITY_REPLACEMENT: &str =
    "tick.now / injected ports (route impurity through an async hydrate_* method)";

/// Visitor for the reconciler purity firewall. Flags a banned impurity symbol
/// on any PURE surface — everything EXCEPT `#[cfg(test)]` items and `async fn`
/// bodies whose name starts with `hydrate_`.
struct ReconcilerPurityCollector<'a> {
    file: &'a Path,
    violations: Vec<Violation>,
    /// Depth of open `#[cfg(test)]` items — suppress when non-zero.
    cfg_test_depth: usize,
    /// Depth of open `async fn hydrate_*` bodies — the allow-listed impure
    /// surface. Suppress when non-zero.
    hydrate_allow_depth: usize,
}

impl<'a> ReconcilerPurityCollector<'a> {
    const fn new(file: &'a Path) -> Self {
        Self { file, violations: Vec::new(), cfg_test_depth: 0, hydrate_allow_depth: 0 }
    }

    /// Is `sig` an `async fn` whose name starts with `hydrate_`? Those are the
    /// allow-listed impure surface (trait methods `hydrate_desired` /
    /// `hydrate_actual` PLUS the transitive async hydration helpers they call,
    /// e.g. `hydrate_workflow_actual_instances`).
    fn is_hydrate_async(sig: &syn::Signature) -> bool {
        sig.asyncness.is_some() && sig.ident.to_string().starts_with("hydrate_")
    }

    /// Flag `segments` if it names a banned impurity symbol AND we are on a pure
    /// surface (not in a test, not inside an `async fn hydrate_*`).
    fn check_purity(&mut self, segments: &[String], line: usize, column: usize) {
        if self.cfg_test_depth > 0 || self.hydrate_allow_depth > 0 {
            return;
        }
        let joined = segments.join("::");
        // `Instant::now` / `SystemTime::now` / `thread::sleep` — segment-aligned.
        for banned in RECONCILER_BANNED_NOW_APIS {
            if path_matches(&joined, banned) {
                self.push(banned, line, column);
                return;
            }
        }
        // `tokio::*` / `rand::*` — first-segment prefix ban.
        if let Some(first) = segments.first()
            && RECONCILER_BANNED_FIRST_SEGMENTS.contains(&first.as_str())
        {
            self.push(&joined, line, column);
            return;
        }
        // `HashMap` / `HashSet` — last-segment ban (iteration nondeterminism).
        if let Some(last) = segments.last()
            && (last == "HashMap" || last == "HashSet")
        {
            self.push(last, line, column);
        }
    }

    fn push(&mut self, banned_path: &str, line: usize, column: usize) {
        self.violations.push(Violation {
            file: self.file.to_path_buf(),
            line,
            column,
            banned_path: banned_path.to_string(),
            replacement_trait: RECONCILER_IMPURITY_REPLACEMENT.to_string(),
            kind: BannedKind::ReconcilerImpurity,
        });
    }
}

impl<'ast> Visit<'ast> for ReconcilerPurityCollector<'_> {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        let allow = Self::is_hydrate_async(&node.sig);
        if allow {
            self.hydrate_allow_depth += 1;
        }
        visit::visit_item_fn(self, node);
        if allow {
            self.hydrate_allow_depth -= 1;
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_impl_item_fn(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        let allow = Self::is_hydrate_async(&node.sig);
        if allow {
            self.hydrate_allow_depth += 1;
        }
        visit::visit_impl_item_fn(self, node);
        if allow {
            self.hydrate_allow_depth -= 1;
        }
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test_attr(&node.attrs) {
            self.cfg_test_depth += 1;
            visit::visit_item_mod(self, node);
            self.cfg_test_depth -= 1;
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        let segments = node.path.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>();
        if let Some(first) = node.path.segments.first() {
            let start = first.ident.span().start();
            self.check_purity(&segments, start.line, start.column + 1);
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        let segments = node.path.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>();
        if let Some(first) = node.path.segments.first() {
            let start = first.ident.span().start();
            self.check_purity(&segments, start.line, start.column + 1);
        }
        visit::visit_type_path(self, node);
    }
}

/// Scan a single source file for the reconciler purity firewall (ADR-0086 D7).
///
/// Used in two places: [`scan_reconciler_purity_workspace`] (over every `.rs`
/// under `overdrive-reconcilers/src/`) and the inline self-test (synthetic
/// source). The negative-test discipline: a planted banned symbol in a pure
/// `reconcile` body or a pure helper MUST return a non-empty violation list; a
/// planted banned symbol inside an allow-listed `async fn hydrate_*` body MUST
/// return empty.
///
/// # Errors
///
/// Propagates `syn::parse_file` failures so callers can distinguish parse errors
/// from "file was clean".
pub fn scan_source_reconciler_purity(
    source: &str,
    file: impl AsRef<Path>,
) -> Result<Vec<Violation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source).with_context(|| format!("parse {}", file.display()))?;
    let mut collector = ReconcilerPurityCollector::new(&file);
    collector.visit_file(&parsed);
    Ok(collector.violations)
}

/// Dispatch the reconciler purity firewall across `overdrive-reconcilers/src/**`.
///
/// Scoped by crate NAME (`overdrive-reconcilers`), not class — the clause is the
/// D7 mitigation for exactly the crate the reconciler impls moved to. Every
/// other crate is out of scope (core is already covered by the whole-crate
/// [`scan_source`] scan; other adapter-host crates legitimately use `tokio` /
/// `Instant::now`).
fn scan_reconciler_purity_workspace(
    classes: &[(String, PathBuf, Option<String>)],
    metadata: &cargo_metadata::Metadata,
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    let workspace_root = Path::new(metadata.workspace_root.as_str())
        .canonicalize()
        .unwrap_or_else(|_| metadata.workspace_root.clone().into_std_path_buf());
    for (name, root, _class) in classes {
        if name != "overdrive-reconcilers" {
            continue;
        }
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(&workspace_root).unwrap_or(&rs).to_path_buf();
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_reconciler_purity(&source, &rel) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

/// Run ONLY the reconciler purity firewall over the workspace rooted at
/// `manifest_path`, returning its violations.
///
/// Isolated entry point (mirrors [`scan_infra_subprocess_from_manifest`]) so the
/// self-test can assert the REAL `overdrive-reconcilers/src` tree is clean under
/// this clause without unrelated `scan_workspace` violations masking or forging
/// the zero-violation guarantee. The full gate ([`scan_workspace`]) invokes the
/// same [`scan_reconciler_purity_workspace`] dispatch alongside every other
/// clause.
///
/// # Errors
///
/// Propagates `cargo metadata` / filesystem read failures.
pub fn scan_reconciler_purity_from_manifest(manifest_path: &Path) -> Result<Vec<Violation>> {
    let metadata = cargo_metadata::MetadataCommand::new()
        .manifest_path(manifest_path)
        .no_deps()
        .exec()
        .with_context(|| format!("cargo metadata for {}", manifest_path.display()))?;
    let classes = collect_crate_classes(&metadata);
    scan_reconciler_purity_workspace(&classes, &metadata)
}

// -----------------------------------------------------------------------------
// Workspace scan
// -----------------------------------------------------------------------------

/// Scan the workspace rooted at `manifest_path` and return every
/// violation found. Performs the ADR-0003 guard-rails:
///
/// 1. Every workspace member must declare
///    `package.metadata.overdrive.crate_class`.
/// 2. At least one member must be `crate_class = "core"`.
pub fn scan_workspace(manifest_path: &Path) -> Result<Vec<Violation>> {
    let metadata = cargo_metadata::MetadataCommand::new()
        .manifest_path(manifest_path)
        .no_deps()
        .exec()
        .with_context(|| format!("cargo metadata for {}", manifest_path.display()))?;

    let classes = collect_crate_classes(&metadata);

    // Guard-rail 1: every crate must declare crate_class.
    let undeclared: Vec<_> = classes.iter().filter(|(_, _, c)| c.is_none()).collect();
    if !undeclared.is_empty() {
        let names: Vec<_> = undeclared.iter().map(|(n, _, _)| n.as_str()).collect();
        bail!(
            "the following workspace crate(s) are missing \
             `[package.metadata.overdrive] crate_class = \"...\"` in Cargo.toml: {}. \
             Add one of: core | adapter-host | adapter-sim | binary. \
             See docs/product/architecture/adr-0003-core-crate-labelling.md.",
            names.join(", ")
        );
    }

    // Guard-rail 2: at least one core crate must exist.
    let core_crates: Vec<_> =
        classes.iter().filter(|(_, _, c)| c.as_deref() == Some("core")).collect();
    if core_crates.is_empty() {
        bail!(
            "no core-class crates found in workspace at {}. \
             At least one crate must declare \
             `[package.metadata.overdrive] crate_class = \"core\"` — \
             otherwise dst-lint has nothing to scan and the gate \
             silently passes. See ADR-0003.",
            manifest_path.display()
        );
    }

    // Scan every .rs file under each core crate's `src/` directory.
    let mut violations = Vec::new();
    for (_name, root, _class) in &core_crates {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(root).unwrap_or(&rs).to_path_buf();
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            // Skip files that don't parse rather than failing the whole
            // scan — they'll blow up in `cargo check` regardless.
            if let Ok(found) = scan_source(&source, &rel) {
                violations.extend(found);
            }
            // Layer 2 of ADR-0048 § 2 — flag `<Envelope>::V<N>(...)`
            // literal constructions outside `impl From<...>` blocks
            // and `fn latest` / `fn into_latest` bodies. Purely
            // syntactic; runs over the same source tree as the
            // banned-API scanner above.
            violations.extend(scan_for_envelope_variant_construction(&source, &rel));
        }

        // Layer-2 fixture-coverage gate per ADR-0048 § 6 — for every
        // `enum *Envelope` defined under `src/`, ensure the matching
        // `tests/schema_evolution/<envelope_snake>.rs` exists and
        // pins `FIXTURE_V<N>` for every variant. The closing-the-loop
        // gate that prevents a future PR from adding a new envelope
        // and forgetting the fixture (S-EV-06).
        violations.extend(scan_for_envelope_fixture_coverage(root));
    }

    // Scan adapter-host crates with the std::fs-in-async-fn rule. The
    // banned-API table is for `core` only; this clause applies to
    // `adapter-host` exclusively because that is where async fn impls
    // of the port traits live and where the tokio executor would be
    // blocked by sync std::fs calls. See
    // `.claude/rules/rust.md` § Concurrency & async.
    let adapter_host_crates: Vec<_> =
        classes.iter().filter(|(_, _, c)| c.as_deref() == Some("adapter-host")).collect();
    for (_name, root, _class) in adapter_host_crates {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel = rs.strip_prefix(root).unwrap_or(&rs).to_path_buf();
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_async_fs(&source, &rel) {
                violations.extend(found);
            }
            if let Ok(found) = scan_source_async_redb(&source, &rel) {
                violations.extend(found);
            }
        }
    }

    // Scan the CLI crate's render / command source for the `"live"`
    // literal regression-guard rule (Slice 01 of
    // `workload-kind-discriminator`, US-06).
    violations.extend(scan_live_literal_workspace(&classes, &metadata)?);

    // GAP-3 + GAP-5 closures from `.context/01-03-structural-gap-audit.md`.
    violations.extend(scan_underscore_binding_probe_runner(&classes, &metadata)?);
    violations.extend(scan_probe_gate_absence_checks(&classes)?);

    // ADR-0077 § D7 Layer 2 — `LogicalTimestamp { .. }` struct literals
    // outside `#[cfg(test)]` and outside the defining `impl` block.
    violations.extend(scan_logical_timestamp_literal_workspace(&classes, &metadata)?);

    // ADR-0078 § Enforcement Layer 2 — `LastTerminated { .. }` /
    // `CrashFacts { .. }` / `AllocStatusRow { .. }` struct literals outside
    // `#[cfg(test)]`, `src/testing/**`, the defining `impl` blocks, and the
    // sanctioned `build_alloc_status_row` constructor.
    violations.extend(scan_crash_observability_literal_workspace(&classes, &metadata)?);

    // DWD-09 clauses 1-3 (brief.md §113) — cloud-hypervisor argv literal
    // bans: `--disk` / `--landlock-rules` / `--seccomp` outside
    // `CloudHypervisorVmm::create`.
    violations.extend(scan_ch_argv_literal_workspace(&classes, &metadata)?);

    // DWD-09 clause 4 (brief.md §113) — `MemoryPlan { .. }` struct literal
    // outside overdrive-core.
    violations.extend(scan_memory_plan_literal_workspace(&classes, &metadata)?);

    // DWD-09 clause 5 (brief.md §105a.3 / §113) — the exit observer's loop
    // body must contain exactly one `release_supervision` call, never
    // inside `match outcome`.
    violations.extend(scan_release_supervision_placement_workspace(&classes)?);
    violations.extend(scan_retired_driver_start_grammar_workspace(&classes)?);

    // ADR-0085 D8 / DDD-10 — ban `Command::new("<tool>")` for the seven named
    // infra CLIs in production `src/**` of `{core, adapter-host}` crates
    // (minus `overdrive-testing`). The structural door-lock of
    // `subprocess-free-veth-provisioner`.
    violations.extend(scan_infra_subprocess_workspace(&classes, &metadata)?);

    // ADR-0086 D7 — the reconciler purity firewall. Moving the reconciler impls
    // off the core whole-crate scan removed the pure `reconcile` bodies (and
    // their transitive pure helpers) from the banned-symbol net; this clause
    // rescans the ENTIRE `overdrive-reconcilers/src/**` with a narrow allowlist
    // for the async `hydrate_*` methods (the one legitimately-impure surface).
    violations.extend(scan_reconciler_purity_workspace(&classes, &metadata)?);
    Ok(violations)
}

/// Dispatch the `"live"` literal regression-guard rule across the
/// workspace. Path-based scoping picks out only
/// `crates/overdrive-cli/src/render.rs` and any file under
/// `crates/overdrive-cli/src/commands/**/*.rs`.
///
/// Extracted from [`scan_workspace`] to keep that function under the
/// `clippy::too_many_lines` threshold; the mechanics are unchanged.
fn scan_live_literal_workspace(
    classes: &[(String, PathBuf, Option<String>)],
    metadata: &cargo_metadata::Metadata,
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    for (_name, root, _class) in classes {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel_to_workspace = rs
                .strip_prefix(
                    Path::new(&metadata.workspace_root.as_str())
                        .canonicalize()
                        .unwrap_or_else(|_| metadata.workspace_root.clone().into_std_path_buf()),
                )
                .unwrap_or(&rs)
                .to_path_buf();
            if !live_literal_path_in_scope(&rel_to_workspace) {
                continue;
            }
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) = scan_source_live_literal(&source, &rel_to_workspace) {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

/// Dispatch the underscore-binding-probe-runner gate across the
/// workspace. Path-scoped so the gate only fires on the binary
/// composition-root crate (`crates/overdrive-control-plane/src/`),
/// where the pre-patch shape lived; any non-control-plane source file
/// with a similarly-named `probe_runner` binding is out of scope.
fn scan_underscore_binding_probe_runner(
    classes: &[(String, PathBuf, Option<String>)],
    metadata: &cargo_metadata::Metadata,
) -> Result<Vec<Violation>> {
    let mut violations = Vec::new();
    for (_name, root, _class) in classes {
        let src = root.join("src");
        if !src.exists() {
            continue;
        }
        for rs in collect_rs_files(&src)? {
            let rel_to_workspace = rs
                .strip_prefix(
                    Path::new(&metadata.workspace_root.as_str())
                        .canonicalize()
                        .unwrap_or_else(|_| metadata.workspace_root.clone().into_std_path_buf()),
                )
                .unwrap_or(&rs)
                .to_path_buf();
            if !underscore_binding_probe_runner_path_in_scope(&rel_to_workspace) {
                continue;
            }
            let source =
                std::fs::read_to_string(&rs).with_context(|| format!("read {}", rs.display()))?;
            if let Ok(found) =
                scan_source_underscore_binding_probe_runner(&source, &rel_to_workspace)
            {
                violations.extend(found);
            }
        }
    }
    Ok(violations)
}

fn collect_rs_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("read_dir {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            out.extend(collect_rs_files(&path)?);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(out)
}

// -----------------------------------------------------------------------------
// Violation reporting
// -----------------------------------------------------------------------------

/// Render a single violation as a rustc-style stderr block.
pub fn render_violation(v: &Violation) -> String {
    let (header, help, note) = violation_message(v);
    format!(
        "{header}\n  \
         --> {file}:{line}:{col}\n  \
         |\n  \
         |    {banned}\n  \
         |\n  \
         = help: {help}\n  \
         = note: {note}\n",
        file = v.file.display(),
        line = v.line,
        col = v.column,
        banned = v.banned_path,
    )
}

/// The `(header, help, note)` triple for one violation kind.
///
/// Extracted from [`render_violation`] to keep that function under the
/// `clippy::too_many_lines` threshold — the same extraction
/// [`scan_live_literal_workspace`] performed on [`scan_workspace`]. The
/// mechanics are unchanged: one arm per [`BannedKind`], exhaustive, so a
/// new lint kind cannot be added without deciding its operator-facing
/// text.
#[allow(
    clippy::too_many_lines,
    reason = "an exhaustive one-arm-per-BannedKind message table; splitting it across \
              two functions would break the exhaustiveness check that forces every new \
              lint kind to declare its operator-facing text"
)]
fn violation_message(v: &Violation) -> (&'static str, String, &'static str) {
    match v.kind {
        BannedKind::Api => (
            "error: banned API used in core crate",
            format!("use {}::... via dependency injection instead", v.replacement_trait),
            "see .claude/rules/development.md (\"Reconciler I/O\" / banned APIs)",
        ),
        BannedKind::OrderedCollection => (
            "error: banned ordered-collection type used in core crate",
            format!(
                "use {} instead, or document the choice with `// dst-lint: hashmap-ok <reason>`",
                v.replacement_trait,
            ),
            "see .claude/rules/development.md (\"Ordered-collection choice\")",
        ),
        BannedKind::BlockingIoInAsync => (
            "error: blocking std::fs::* inside async fn (adapter-host crate)",
            format!(
                "use {} — sync std::fs::* blocks the tokio executor and is forbidden \
                 inside async fn in adapter-host crates",
                v.replacement_trait,
            ),
            "see .claude/rules/rust.md (\"Concurrency & async\")",
        ),
        BannedKind::BlockingRedbInAsync => (
            "error: blocking redb transaction inside async fn (adapter-host crate)",
            format!(
                "wrap the redb work in {} and await the join handle — begin_write / \
                 begin_read / commit block the tokio executor (commit fsyncs)",
                v.replacement_trait,
            ),
            "see .claude/rules/rust.md (\"Concurrency & async\")",
        ),
        BannedKind::LiveLiteralBanned => (
            "error: `\"live\"` literal in CLI render or command source",
            format!(
                "{} — replace the literal with a measured duration (e.g. \
                 the actual elapsed time of the workload)",
                v.replacement_trait,
            ),
            "see docs/feature/workload-kind-discriminator/slices/slice-01-parser-kind-discriminator.md",
        ),
        BannedKind::UnderscoreBindingProbeRunner => (
            "error: underscore-bound or discarded `probe_runner` in control-plane source",
            format!(
                "{} — thread the runner via \
                 `ExecDriver::new(...).with_probe_runner(Arc::clone(&runner))` \
                 (use the `compose_production_driver(...)` helper at the \
                 binary boundary). The discard shape silently disables every \
                 production probe-supervisor lifecycle hook.",
                v.replacement_trait,
            ),
            "see GAP-5 from .context/01-03-structural-gap-audit.md",
        ),
        BannedKind::ProbeGateInvocationMissing => (
            "error: ProbeRunner Earned-Trust gate is structurally absent",
            format!(
                "{} — `compose_and_probe_runner_gate` must call \
                 `runner.probe().await` outside `#[cfg(test)]` context. \
                 Without that call the gate returns `Ok(Arc::new(...))` \
                 unconditionally and the production boot path never \
                 exercises the sacrificial-loopback probe per ADR-0054 § 7.",
                v.replacement_trait,
            ),
            "see GAP-3 from .context/01-03-structural-gap-audit.md and ADR-0054 § 7",
        ),
        BannedKind::ProbeGateHelperUnused => (
            "error: ProbeRunner Earned-Trust gate helper is unreachable from production",
            format!(
                "{} — `compose_production_driver` (or another non-test \
                 composition site) must call either approved \
                 `probe_runner_boot::compose_and_probe_runner_gate(...)` or \
                 `probe_runner_boot::compose_and_probe_runner_gate_with_reports(...)`. \
                 Without that call the binary boots without running the \
                 Earned-Trust probe even if the helper itself is correct.",
                v.replacement_trait,
            ),
            "see GAP-3 from .context/01-03-structural-gap-audit.md and ADR-0054 § 7",
        ),
        BannedKind::LogicalTimestampStructLiteral => (
            "error: `LogicalTimestamp { .. }` struct literal in production source",
            format!(
                "use {} — the LWW counter must derive from the row this write \
                 replaces, with the tick as a floor only. A literal counter is \
                 lost across a restart: `tick` resets to 0 while durable rows \
                 keep their high-water mark, so the write fails `dominates` and \
                 is silently discarded.",
                v.replacement_trait,
            ),
            "see ADR-0077 § D1 / § D7 Layer 2",
        ),
        BannedKind::CrashObservabilityStructLiteral => (
            "error: crash-observability struct literal in production source",
            format!(
                "use {} — `last_terminated` and `restart_count` have exactly one \
                 producer, and a raw literal bypasses it: it compiles, satisfies \
                 every other lint, and silently resets the restart counter on \
                 every write.",
                v.replacement_trait,
            ),
            "see ADR-0078 § D1 / § D2 / § Enforcement Layer 2",
        ),
        BannedKind::CloudHypervisorDiskArgLiteral => (
            "error: \"--disk\" argv literal rendered outside the sanctioned renderer",
            format!(
                "use {} — every other occurrence is a duplicated, driftable copy of the \
                 cloud-hypervisor argv renderer.",
                v.replacement_trait,
            ),
            "see brief.md §102 / §113 (DWD-09 clause 1)",
        ),
        BannedKind::CloudHypervisorLandlockRulesArgLiteral => (
            "error: \"--landlock-rules\" argv literal rendered outside the sanctioned renderer",
            format!("use {}.", v.replacement_trait),
            "see brief.md §102 / §113 (DWD-09 clause 2)",
        ),
        BannedKind::CloudHypervisorSeccompArgLiteral => (
            "error: \"--seccomp\" argv literal rendered outside the sanctioned renderer",
            format!(
                "use {} — the negative property (\"never false, never log\") is only real if \
                 the renderer has exactly one call site.",
                v.replacement_trait,
            ),
            "see brief.md §102 / §113 (DWD-09 clause 3)",
        ),
        BannedKind::MemoryPlanStructLiteral => (
            "error: `MemoryPlan { .. }` struct literal outside overdrive-core",
            format!(
                "use {} — `guest_bytes == cgroup_max_bytes` is deliberately not \
                 representable; a raw literal outside overdrive-core would only compile if a \
                 future visibility relaxation reopened that invariant.",
                v.replacement_trait,
            ),
            "see ADR-0082 §D2.3, brief.md §102 / §113 (DWD-09 clause 4)",
        ),
        BannedKind::ReleaseSupervisionMisplacement => (
            "error: `release_supervision` call misplaced in the exit-observer loop body",
            format!(
                "use {} — release-only-on-one-arm (or a call reachable only via `match \
                 outcome`) leaves a Failed/NoPriorRow allocation claimed forever, the \
                 unstoppable-orphan failure SD-1 exists to close.",
                v.replacement_trait,
            ),
            "see brief.md §105a.3 / §113 (DWD-09 clause 5), S-VM-77",
        ),
        BannedKind::RetiredDriverStartGrammar => (
            "error: retired driver-start text grammar reintroduced",
            format!(
                "use {} — a `reason: String` boundary discards the structured facts the \
                 operator needs, and a text classifier binds correctness to upstream prose; \
                 both were deleted, not kept as a compatibility path.",
                v.replacement_trait,
            ),
            "see ADR-0032 §4 (amendment 2026-08-16) / ADR-0083 §D5 / DWD-24",
        ),
        BannedKind::InfraSubprocessLiteral => (
            "error: banned infra-CLI subprocess literal in production source",
            format!(
                "use {} — a `Command::new(\"ip\"|\"nft\"|\"ethtool\"|\"sysctl\"|\"tc\"|\
                 \"bpftool\"|\"iptables\")` shell-out was removed by the netlink swap and \
                 must not return; mark a sanctioned use with `// subprocess-ok: <reason>`.",
                v.replacement_trait,
            ),
            "see ADR-0085 §D8 / DDD-10 (subprocess-free-veth-provisioner)",
        ),
        BannedKind::ReconcilerImpurity => (
            "error: banned impurity symbol on a pure surface of overdrive-reconcilers",
            format!(
                "use {} — `reconcile` and every pure helper must stay deterministic. Route \
                 any store read / clock / RNG through the async `hydrate_*` methods (the one \
                 allow-listed impure surface, reading injected HydrationContext ports); a \
                 wall-clock / tokio / rand / HashMap reference in a pure body reopens the \
                 purity firewall the core whole-crate scan lost when the impls moved.",
                v.replacement_trait,
            ),
            "see ADR-0086 § D7 (purity firewall) / .claude/rules/development.md (\"Reconciler I/O\")",
        ),
    }
}

/// CLI-shaped entry point: run the scan against `manifest_path`, write
/// violations to stderr, and return `Err` iff any were found (or a
/// guard-rail tripped). `Ok(())` means the workspace is clean.
pub fn run(manifest_path: &Path) -> Result<()> {
    let violations = scan_workspace(manifest_path)?;
    if violations.is_empty() {
        return Ok(());
    }
    for v in &violations {
        eprint!("{}", render_violation(v));
    }
    eprintln!("dst-lint: {} banned-API violation(s) found in core crates", violations.len());
    bail!("banned-API violations in core crates");
}

// -----------------------------------------------------------------------------
// Structural inspector — WorkloadLifecycle::reconcile body
// -----------------------------------------------------------------------------
//
// Scenario 3.3 of phase-1-first-workload Slice 3A.2: the `WorkloadLifecycle`
// reconciler's `reconcile` body must contain no banned API call,
// including `.await` (which dst-lint's project-wide scanner does NOT
// catch — the rule is "no `.await` inside `reconcile`" per ADR-0013 §2,
// not a banned-symbol rule). This inspector walks the impl block, finds
// the `fn reconcile` body, and asserts the absence of:
//
//   - `Instant::now` / `SystemTime::now`
//   - `tokio::time::sleep` / `std::thread::sleep`
//   - `rand::*`
//   - `.await` expressions
//
// Run as a `#[cfg(test)]` unit test in this crate; fails with a
// non-zero exit code if any banned construct appears in the body.

/// Banned constructs inside a `reconcile` body. Mirrors the
/// `BANNED_APIS` shape but adds `.await` (an expression form, not a
/// path) and `rand::*` (any segment-suffix match against `rand`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileBodyViolation {
    /// The kind of forbidden construct.
    pub kind: ReconcileBodyViolationKind,
    /// 1-based line within the source file.
    pub line: usize,
    /// 1-based column within the source line.
    pub column: usize,
}

/// Categorical kinds of forbidden constructs in `reconcile` bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileBodyViolationKind {
    /// `.await` expression.
    Await,
    /// Banned API path (e.g. `Instant::now`).
    BannedApi {
        /// The banned path.
        path: String,
    },
    /// `rand::*` reference.
    Rand,
}

/// Inspector visitor — walks an impl-block body looking for forbidden
/// constructs.
struct ReconcileBodyInspector {
    violations: Vec<ReconcileBodyViolation>,
}

impl<'ast> Visit<'ast> for ReconcileBodyInspector {
    fn visit_expr_await(&mut self, node: &'ast syn::ExprAwait) {
        let span = node.await_token.span;
        let start = span.start();
        self.violations.push(ReconcileBodyViolation {
            kind: ReconcileBodyViolationKind::Await,
            line: start.line,
            column: start.column + 1,
        });
        // Continue walking inner expressions.
        visit::visit_expr_await(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        let segments: Vec<String> =
            node.path.segments.iter().map(|s| s.ident.to_string()).collect();
        self.check_segments(&segments, &node.path.segments[0].ident.span());
        visit::visit_expr_path(self, node);
    }

    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        let segments: Vec<String> =
            node.path.segments.iter().map(|s| s.ident.to_string()).collect();
        self.check_segments(&segments, &node.path.segments[0].ident.span());
        visit::visit_type_path(self, node);
    }
}

impl ReconcileBodyInspector {
    fn check_segments(&mut self, segments: &[String], span: &proc_macro2::Span) {
        let joined = segments.join("::");
        let start = span.start();
        let line = start.line;
        let column = start.column + 1;

        // `rand::*` — any path with `rand` as the leading or sole
        // segment (`rand::random`, `rand::thread_rng`, `rand::Rng`, ...)
        if segments.first().map(String::as_str) == Some("rand") {
            self.violations.push(ReconcileBodyViolation {
                kind: ReconcileBodyViolationKind::Rand,
                line,
                column,
            });
            return;
        }

        for (banned, _replacement) in BANNED_APIS {
            if path_matches(&joined, banned) {
                self.violations.push(ReconcileBodyViolation {
                    kind: ReconcileBodyViolationKind::BannedApi { path: (*banned).to_string() },
                    line,
                    column,
                });
                return;
            }
        }
    }
}

/// Inspect a Rust source file for any `WorkloadLifecycle::reconcile` body
/// that contains a banned construct.
///
/// Returns a list of every forbidden construct found inside the
/// `fn reconcile` body of the `impl Reconciler for WorkloadLifecycle`
/// block. An empty Vec means the body is clean.
///
/// # Errors
///
/// Propagates any `syn::parse_file` failure as `Err`.
pub fn inspect_workload_lifecycle_reconcile_body(
    source: &str,
) -> Result<Vec<ReconcileBodyViolation>> {
    inspect_reconciler_body(source, "WorkloadLifecycle")
}

/// Inspect a Rust source file for any `ServiceMapHydrator::reconcile`
/// body that contains a banned construct.
///
/// Returns a list of every forbidden construct found inside the
/// `fn reconcile` body of the `impl Reconciler for ServiceMapHydrator`
/// block. An empty Vec means the body is clean.
///
/// The `ServiceMapHydrator` reconciler (Slice 08 / S-2.2-30) carries
/// the same ADR-0035 §2 purity contract as `WorkloadLifecycle` — sync, no
/// `.await`, no wall-clock reads, no DB handle. This function is the
/// mechanical enforcement gate for that invariant.
///
/// # Errors
///
/// Propagates any `syn::parse_file` failure as `Err`.
pub fn inspect_service_map_hydrator_reconcile_body(
    source: &str,
) -> Result<Vec<ReconcileBodyViolation>> {
    inspect_reconciler_body(source, "ServiceMapHydrator")
}

/// Shared inspector: locates `impl Reconciler for {self_name}` in
/// `source`, finds the `fn reconcile` body, and walks it for forbidden
/// constructs.
///
/// Factored out of the per-reconciler public entry points to avoid
/// duplication. Both `WorkloadLifecycle` and `ServiceMapHydrator` share the
/// same purity rules; the only variable is the concrete type name.
fn inspect_reconciler_body(source: &str, self_name: &str) -> Result<Vec<ReconcileBodyViolation>> {
    let parsed = syn::parse_file(source).context("parse source")?;
    let mut found_impl = false;
    let mut violations = Vec::new();

    for item in &parsed.items {
        let syn::Item::Impl(item_impl) = item else { continue };

        // Match `impl Reconciler for {self_name}`.
        let Some((_, trait_path, _)) = &item_impl.trait_ else { continue };
        let trait_name =
            trait_path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if trait_name != "Reconciler" {
            continue;
        }

        let syn::Type::Path(type_path) = &*item_impl.self_ty else { continue };
        let impl_self_name =
            type_path.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if impl_self_name != self_name {
            continue;
        }

        found_impl = true;

        // Walk every fn item for `reconcile`.
        for impl_item in &item_impl.items {
            let syn::ImplItem::Fn(fn_item) = impl_item else { continue };
            if fn_item.sig.ident != "reconcile" {
                continue;
            }
            let mut inspector = ReconcileBodyInspector { violations: Vec::new() };
            inspector.visit_block(&fn_item.block);
            violations.extend(inspector.violations);
        }
    }

    if !found_impl {
        bail!("could not locate `impl Reconciler for {self_name}` in source");
    }

    Ok(violations)
}

/// Inspect a Rust source file for the Earned-Trust gate on
/// `ProbeRunner`.
///
/// Confirms that `impl ProbeRunner { ... }` declares an
/// `async fn probe(&self) -> ...` method (the sacrificial-loopback
/// probe per ADR-0054 §7).
///
/// Returns `Ok(())` when the method is present; returns
/// `Err(eyre::eyre!(...))` when the impl block exists but the
/// method is missing, OR when no `impl ProbeRunner` block is found
/// at all. The composition-root invocation lands in step 01-03d;
/// THIS scanner clause is the structural defense against the
/// method being removed.
///
/// Purely syntactic — no `overdrive-*` import. Per
/// `.claude/rules/development.md` § "xtask is build / test / dev
/// orchestration" the scanner walks `syn::parse_file` output and
/// never compiles against the worker crate.
///
/// # Errors
///
/// Propagates any `syn::parse_file` failure as `Err`. Returns
/// `Err` when the `impl ProbeRunner` block is missing OR present
/// but missing the `probe` method.
pub fn inspect_probe_runner_earned_trust_method(source: &str) -> Result<()> {
    let parsed = syn::parse_file(source).context("parse source")?;
    let mut found_impl = false;
    let mut found_method = false;

    for item in &parsed.items {
        let syn::Item::Impl(item_impl) = item else { continue };
        // Inherent impl only (no trait). `impl ProbeRunner { ... }`.
        if item_impl.trait_.is_some() {
            continue;
        }
        let syn::Type::Path(type_path) = &*item_impl.self_ty else { continue };
        let impl_self_name =
            type_path.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if impl_self_name != "ProbeRunner" {
            continue;
        }
        found_impl = true;
        for impl_item in &item_impl.items {
            let syn::ImplItem::Fn(fn_item) = impl_item else { continue };
            if fn_item.sig.ident == "probe" && fn_item.sig.asyncness.is_some() {
                // Confirm the signature shape — `&self` receiver,
                // zero non-receiver params, returns `Result<...>`.
                let has_self_receiver = fn_item
                    .sig
                    .inputs
                    .first()
                    .is_some_and(|arg| matches!(arg, syn::FnArg::Receiver(_)));
                let non_receiver_args = fn_item.sig.inputs.len().saturating_sub(1);
                if has_self_receiver && non_receiver_args == 0 {
                    found_method = true;
                    break;
                }
            }
        }
        if found_method {
            break;
        }
    }

    if !found_impl {
        bail!("could not locate `impl ProbeRunner {{ ... }}` in source");
    }
    if !found_method {
        bail!(
            "Earned-Trust gate per ADR-0054 §7 is missing: `impl ProbeRunner` \
             must declare `async fn probe(&self) -> Result<(), ProbeRunnerError>` \
             (no non-receiver parameters)"
        );
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Unit tests — path-matching logic
// -----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------------
    // S-ROH-B-04 — reconciler purity firewall (ADR-0086 D7).
    //
    // The negative test MUST actually FIRE, not vacuously pass: each `_fires`
    // case plants a banned symbol in a PURE surface and asserts a NON-empty
    // violation list; the allowlist case plants the SAME symbol inside an
    // `async fn hydrate_*` body and asserts an EMPTY list. A scanner that fired
    // on everything would fail the allowlist assertion; one that fired on
    // nothing (vacuous) would fail the `_fires` assertions.
    // -----------------------------------------------------------------------

    const RECON_PURITY_FILE: &str = "crates/overdrive-reconcilers/src/probe.rs";

    #[test]
    fn purity_firewall_fires_on_wall_clock_in_reconcile_body() {
        // A banned `Instant::now()` planted in a pure `reconcile` body fires.
        let source = r"
            impl Thing {
                fn reconcile(&self) -> u64 {
                    let now = std::time::Instant::now();
                    now.elapsed().as_secs()
                }
            }
        ";
        let violations =
            scan_source_reconciler_purity(source, Path::new(RECON_PURITY_FILE)).expect("parses");
        assert!(
            !violations.is_empty(),
            "purity scan MUST fire on Instant::now in a pure reconcile body (non-vacuous); \
             got {violations:?}"
        );
        assert!(violations.iter().all(|v| v.kind == BannedKind::ReconcilerImpurity));
    }

    #[test]
    fn purity_firewall_fires_on_banned_symbol_in_pure_helper() {
        // A pure HELPER (NOT a `reconcile` body, NOT `hydrate_*`) — the exact
        // transitive-call-graph gap a body-only scan would leave. `tokio::` and
        // a raw `HashMap` both fire here.
        let source = r"
            fn backoff_for_attempt(n: u32) -> std::time::Duration {
                let _rng = rand::thread_rng();
                tokio::spawn(async {});
                let _m: HashMap<u32, u32> = HashMap::new();
                std::time::Duration::from_secs(n as u64)
            }
        ";
        let violations =
            scan_source_reconciler_purity(source, Path::new(RECON_PURITY_FILE)).expect("parses");
        // rand::thread_rng, tokio::spawn, HashMap<> type, HashMap::new expr.
        assert!(
            violations.len() >= 3,
            "purity scan MUST fire on tokio::/rand::/HashMap in a pure helper \
             (covers reconcile's transitive pure call graph, not just reconcile bodies); \
             got {violations:?}"
        );
        assert!(violations.iter().all(|v| v.kind == BannedKind::ReconcilerImpurity));
    }

    #[test]
    fn purity_firewall_allowlists_async_hydrate_methods() {
        // The SAME banned symbols inside an `async fn hydrate_*` body do NOT
        // fire — that is the one legitimately-impure surface (ADR-0086 D7).
        let source = r"
            impl Thing {
                async fn hydrate_actual(&self) -> u64 {
                    let now = std::time::Instant::now();
                    let _rng = rand::thread_rng();
                    tokio::spawn(async {});
                    let _m: HashMap<u32, u32> = HashMap::new();
                    now.elapsed().as_secs()
                }
            }
        ";
        let violations =
            scan_source_reconciler_purity(source, Path::new(RECON_PURITY_FILE)).expect("parses");
        assert!(
            violations.is_empty(),
            "async hydrate_* is the allow-listed impure surface; banned symbols there must \
             NOT fire; got {violations:?}"
        );
    }

    #[test]
    fn purity_firewall_allowlists_transitive_async_hydrate_helpers() {
        // A free `async fn hydrate_*` helper (the shape `hydrate_actual` calls,
        // e.g. `hydrate_workflow_actual_instances`) is also allow-listed.
        let source = r"
            async fn hydrate_workflow_actual_instances() -> u64 {
                tokio::spawn(async {});
                std::time::Instant::now().elapsed().as_secs()
            }
        ";
        let violations =
            scan_source_reconciler_purity(source, Path::new(RECON_PURITY_FILE)).expect("parses");
        assert!(
            violations.is_empty(),
            "transitive async hydrate_* helper is allow-listed; got {violations:?}"
        );
    }

    #[test]
    fn purity_firewall_exempts_cfg_test_modules() {
        // Inline reconciler test modules synthesise TickContext inputs with
        // Instant::now — exempt, exactly like the core banned-API scanner.
        let source = r"
            #[cfg(test)]
            mod tests {
                fn tick() -> u64 {
                    std::time::Instant::now().elapsed().as_secs()
                }
            }
        ";
        let violations =
            scan_source_reconciler_purity(source, Path::new(RECON_PURITY_FILE)).expect("parses");
        assert!(violations.is_empty(), "#[cfg(test)] items are exempt; got {violations:?}");
    }

    #[test]
    fn purity_firewall_is_clean_over_the_real_reconcilers_tree() {
        // The REAL `overdrive-reconcilers/src` tree carries NO banned impurity
        // symbol on any pure surface — the door-lock is shut, not merely
        // shippable. Isolated entry so unrelated clauses cannot mask/forge the
        // zero-violation guarantee.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root is xtask's parent")
            .join("Cargo.toml");
        let violations = scan_reconciler_purity_from_manifest(&manifest)
            .expect("scan the real overdrive-reconcilers tree");
        assert!(
            violations.is_empty(),
            "overdrive-reconcilers/src must be clean under the purity firewall; got {violations:?}"
        );
    }

    #[test]
    fn exact_match_is_detected() {
        assert!(path_matches("std::time::Instant::now", "std::time::Instant::now"));
    }

    #[test]
    fn tail_match_via_use_is_detected() {
        assert!(path_matches("Instant::now", "std::time::Instant::now"));
        assert!(path_matches("time::Instant::now", "std::time::Instant::now"));
    }

    #[test]
    fn unrelated_symbol_does_not_match() {
        assert!(!path_matches("crate::other::now", "std::time::Instant::now"));
        assert!(!path_matches("Instant::never", "std::time::Instant::now"));
    }

    #[test]
    fn single_segment_leaf_does_not_match() {
        // `now` alone must not match — the leading segment is not
        // enough to identify the banned symbol, and a core crate that
        // defines its own `fn now()` is clearly distinct from
        // `Instant::now`. Suffix matching requires at least two
        // segments.
        assert!(!path_matches("now", "std::time::Instant::now"));
        assert!(!path_matches("random", "rand::random"));
    }

    #[test]
    fn source_strictly_longer_than_banned_does_not_match() {
        // 5-segment source vs 4-segment banned path — a `>=`
        // off-by-one in the length guard would silently flip this
        // into a match.
        assert!(!path_matches("a::b::c::d::e", "std::time::Instant::now"));
    }

    // -------------------------------------------------------------
    // #[cfg(test)] exemption — banned-API scanner (UI-03 remediation)
    // -------------------------------------------------------------

    #[test]
    fn cfg_test_module_exempts_instant_now_violations() {
        // The exact shape UI-03 documents: a `tick(counter)` test helper
        // inside `#[cfg(test)] mod tests {}` calls `Instant::now()`.
        // Must produce ZERO violations.
        let source = r"
            pub fn production() {}

            #[cfg(test)]
            mod tests {
                use std::time::{Duration, Instant};

                fn tick(counter: u64) -> u64 {
                    let _now = Instant::now();
                    let _deadline = Instant::now() + Duration::from_secs(1);
                    counter
                }
            }
        ";
        let violations =
            scan_source(source, std::path::Path::new("synthetic.rs")).expect("source must parse");
        assert!(
            violations.is_empty(),
            "Instant::now inside #[cfg(test)] mod must be exempt; got {violations:?}"
        );
    }

    #[test]
    fn instant_now_outside_cfg_test_is_still_flagged() {
        // Inverse: same `Instant::now()` call WITHOUT the `#[cfg(test)]`
        // attribute — the scanner must still flag it.
        let source = r"
            use std::time::Instant;
            pub fn tick() -> Instant {
                Instant::now()
            }
        ";
        let violations =
            scan_source(source, std::path::Path::new("synthetic.rs")).expect("source must parse");
        assert!(
            violations.iter().any(|v| v.banned_path == "std::time::Instant::now"),
            "Instant::now outside #[cfg(test)] must be flagged; got {violations:?}"
        );
    }

    #[test]
    fn cfg_test_fn_attr_exempts_instant_now() {
        // `#[cfg(test)]` directly on a free fn (not on the enclosing
        // module) also exempts the body.
        let source = r"
            use std::time::Instant;

            #[cfg(test)]
            fn test_tick() -> Instant {
                Instant::now()
            }
        ";
        let violations =
            scan_source(source, std::path::Path::new("synthetic.rs")).expect("source must parse");
        assert!(
            violations.is_empty(),
            "Instant::now inside #[cfg(test)] fn must be exempt; got {violations:?}"
        );
    }

    #[test]
    fn cfg_test_does_not_exempt_hashmap_violations() {
        // HashMap is BannedKind::OrderedCollection, NOT exempted from
        // the cfg(test) carve-out — iteration-order invariants apply
        // to test code that asserts on DST trajectories.
        let source = r"
            #[cfg(test)]
            mod tests {
                use std::collections::HashMap;
                fn build() -> HashMap<u64, u64> {
                    HashMap::new()
                }
            }
        ";
        let violations =
            scan_source(source, std::path::Path::new("synthetic.rs")).expect("source must parse");
        assert!(
            violations.iter().any(|v| matches!(v.kind, BannedKind::OrderedCollection)),
            "HashMap inside #[cfg(test)] must STILL be flagged; got {violations:?}"
        );
    }

    // -------------------------------------------------------------
    // Reconcile-body inspector tests (scenario 3.3)
    // -------------------------------------------------------------

    /// Path to a reconciler source file inside `overdrive-reconcilers` —
    /// relative to the workspace root. The reconciler impls were extracted
    /// out of `overdrive-core` into `overdrive-reconcilers` in step 02-02
    /// (ADR-0086 D3); these static-scan gates follow the source.
    fn reconciler_source_path(filename: &str) -> std::path::PathBuf {
        let crate_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        crate_dir
            .parent()
            .expect("xtask crate lives directly under workspace root")
            .join(format!("crates/overdrive-reconcilers/src/{filename}"))
    }

    #[test]
    fn inspector_flags_await_inside_reconcile_body() {
        let source = r"
            pub trait Reconciler {}
            pub struct WorkloadLifecycle;
            impl Reconciler for WorkloadLifecycle {
                fn reconcile(&self) {
                    let _x = some_future().await;
                }
            }
        ";
        let violations =
            inspect_workload_lifecycle_reconcile_body(source).expect("source must parse");
        assert!(
            violations.iter().any(|v| matches!(v.kind, ReconcileBodyViolationKind::Await)),
            ".await must be flagged; got {violations:?}"
        );
    }

    #[test]
    fn inspector_flags_instant_now_inside_reconcile_body() {
        let source = r"
            pub trait Reconciler {}
            pub struct WorkloadLifecycle;
            impl Reconciler for WorkloadLifecycle {
                fn reconcile(&self) {
                    let _ = std::time::Instant::now();
                }
            }
        ";
        let violations =
            inspect_workload_lifecycle_reconcile_body(source).expect("source must parse");
        assert!(
            violations.iter().any(|v| matches!(
                &v.kind,
                ReconcileBodyViolationKind::BannedApi { path } if path.contains("Instant::now")
            )),
            "Instant::now must be flagged; got {violations:?}"
        );
    }

    #[test]
    fn inspector_flags_rand_inside_reconcile_body() {
        let source = r"
            pub trait Reconciler {}
            pub struct WorkloadLifecycle;
            impl Reconciler for WorkloadLifecycle {
                fn reconcile(&self) {
                    let _x = rand::random::<u64>();
                }
            }
        ";
        let violations =
            inspect_workload_lifecycle_reconcile_body(source).expect("source must parse");
        assert!(
            violations.iter().any(|v| matches!(v.kind, ReconcileBodyViolationKind::Rand)),
            "rand::* must be flagged; got {violations:?}"
        );
    }

    #[test]
    fn inspector_passes_clean_body() {
        let source = r"
            pub trait Reconciler {}
            pub struct WorkloadLifecycle;
            impl Reconciler for WorkloadLifecycle {
                fn reconcile(&self, tick: &TickContext) -> Vec<u8> {
                    let _now = tick.now;
                    vec![]
                }
            }
        ";
        let violations =
            inspect_workload_lifecycle_reconcile_body(source).expect("source must parse");
        assert!(
            violations.is_empty(),
            "clean body must produce zero violations; got {violations:?}"
        );
    }

    /// Scenario 3.3 — the real `WorkloadLifecycle::reconcile` body inside
    /// `crates/overdrive-reconcilers/src/workload_lifecycle.rs`
    /// must contain no banned construct.
    #[test]
    fn workload_lifecycle_reconcile_body_passes_dst_lint() {
        let path = reconciler_source_path("workload_lifecycle.rs");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let violations = inspect_workload_lifecycle_reconcile_body(&source)
            .expect("workload_lifecycle.rs must parse");
        assert!(
            violations.is_empty(),
            "WorkloadLifecycle::reconcile body must contain no banned construct \
             (.await, Instant::now, SystemTime::now, rand::*, tokio::time::sleep, \
             std::thread::sleep); found {} violation(s): {:#?}",
            violations.len(),
            violations
        );
    }

    /// S-2.2-30 — the real `ServiceMapHydrator::reconcile` body inside
    /// `crates/overdrive-reconcilers/src/service_map_hydrator.rs`
    /// must contain no banned construct per ADR-0035 §2 / ADR-0013 §2.
    ///
    /// This is the static-analysis counterpart to the runtime
    /// `ReconcilerIsPure` DST invariant: it gates at PR time that the
    /// `ServiceMapHydrator` reconciler carries no `.await`, no
    /// `Instant::now`, no `SystemTime::now`, no direct DB handle.
    #[test]
    fn service_map_hydrator_reconcile_body_passes_dst_lint() {
        let path = reconciler_source_path("service_map_hydrator.rs");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let violations = inspect_service_map_hydrator_reconcile_body(&source)
            .expect("service_map_hydrator.rs must parse");
        assert!(
            violations.is_empty(),
            "ServiceMapHydrator::reconcile body must contain no banned construct \
             (.await, Instant::now, SystemTime::now, rand::*, tokio::time::sleep, \
             std::thread::sleep); found {} violation(s): {:#?}",
            violations.len(),
            violations
        );
    }

    // -------------------------------------------------------------
    // Envelope variant-construction scanner — Layer 2 of ADR-0048 § 2
    // -------------------------------------------------------------

    /// S-EV-02b.1 — a plain expression-site construction of
    /// `<Envelope>::V<N>(...)` outside any `impl From<...>` block and
    /// outside any `fn latest` / `fn into_latest` body MUST be flagged.
    #[test]
    fn s_ev_02b_1_envelope_v1_call_outside_allowed_sites_is_flagged() {
        let source = r"
            pub fn build_a_row() {
                let payload = make_payload();
                let _ = AllocStatusRowEnvelope::V1(payload);
            }
        ";
        let violations =
            scan_for_envelope_variant_construction(source, std::path::Path::new("synthetic.rs"));
        assert!(
            violations.iter().any(|v| v.banned_path == "AllocStatusRowEnvelope::V1"),
            "<Envelope>::V<N> construction outside allowed sites must be flagged; got {violations:?}"
        );
    }

    /// S-EV-02b.2 — a construction inside a `fn into_latest` body is
    /// the canonical Layer 2 allowed site. Even though the in-repo
    /// convention writes `Self::V1(v1)` (which the scanner ignores
    /// because the head segment is not an `*Envelope`), this test
    /// uses the explicit `<Envelope>::V1(...)` form to exercise the
    /// fn-name allow-list.
    #[test]
    fn s_ev_02b_2_envelope_v1_inside_into_latest_is_allowed() {
        let source = r"
            pub enum FooEnvelope { V1(FooV1) }
            pub struct FooV1;
            impl FooEnvelope {
                pub fn into_latest(self) -> Result<FooV1, ()> {
                    match self {
                        FooEnvelope::V1(payload) => Ok(payload),
                    }
                }
            }
            pub fn rewrap(p: FooV1) -> FooEnvelope {
                // This is OUTSIDE into_latest; deliberately flagged.
                FooEnvelope::V1(p)
            }
        ";
        let violations =
            scan_for_envelope_variant_construction(source, std::path::Path::new("synthetic.rs"));
        // The into_latest body's `FooEnvelope::V1(payload)` is in a
        // pattern position (match arm), not a call expression, so it
        // wouldn't fire anyway — but the body would also be exempt
        // by enclosing-fn name. The standalone `rewrap` call IS
        // flagged. We assert the lint hit exactly that line.
        assert_eq!(
            violations.len(),
            1,
            "exactly one violation expected (the rewrap fn); got {violations:?}"
        );
        assert_eq!(violations[0].banned_path, "FooEnvelope::V1");
    }

    /// S-EV-02b.2b — symmetrical case: a construction *inside* an
    /// `impl From<...>` block (the legitimate inter-version
    /// conversion shape) MUST be allowed.
    #[test]
    fn s_ev_02b_3_envelope_v_n_inside_from_impl_is_allowed() {
        let source = r"
            pub struct FooV1;
            pub struct FooV2;
            pub enum FooEnvelope { V1(FooV1), V2(FooV2) }
            impl From<FooV1> for FooV2 {
                fn from(_v1: FooV1) -> Self {
                    // Rare in practice — From normally returns the
                    // payload, not an envelope — but the lint MUST
                    // allow it because operator intent is clear.
                    let _envelope = FooEnvelope::V2(FooV2);
                    FooV2
                }
            }
        ";
        let violations =
            scan_for_envelope_variant_construction(source, std::path::Path::new("synthetic.rs"));
        assert!(
            violations.is_empty(),
            "construction inside `impl From<...>` block must be allowed; got {violations:?}"
        );
    }

    /// S-EV-02b.4 — source that goes through `<Envelope>::latest(...)`
    /// at the persistence boundary and `envelope.into_latest()?` on
    /// the read side produces zero violations. This is the in-repo
    /// canonical pattern.
    #[test]
    fn s_ev_02b_4_clean_source_produces_no_violations() {
        let source = r"
            pub struct AllocStatusRowV1;
            pub enum AllocStatusRowEnvelope { V1(AllocStatusRowV1) }
            impl AllocStatusRowEnvelope {
                pub fn latest(payload: AllocStatusRowV1) -> Self {
                    Self::V1(payload)
                }
                pub fn into_latest(self) -> Result<AllocStatusRowV1, ()> {
                    match self {
                        Self::V1(v1) => Ok(v1),
                    }
                }
            }
            pub fn persist(row: AllocStatusRowV1) {
                let _envelope = AllocStatusRowEnvelope::latest(row);
            }
        ";
        let violations =
            scan_for_envelope_variant_construction(source, std::path::Path::new("synthetic.rs"));
        assert!(
            violations.is_empty(),
            "clean source must produce zero violations; got {violations:?}"
        );
    }

    /// `is_variant_v_n` reference table — accept `V1`, `V2`, `V42`;
    /// reject `V`, `VX`, `View`, `Variant`.
    #[test]
    fn variant_v_n_matcher_accepts_v_followed_by_digits_only() {
        assert!(is_variant_v_n("V1"));
        assert!(is_variant_v_n("V2"));
        assert!(is_variant_v_n("V42"));
        assert!(!is_variant_v_n("V"));
        assert!(!is_variant_v_n("VX"));
        assert!(!is_variant_v_n("View"));
        assert!(!is_variant_v_n("Variant"));
        assert!(!is_variant_v_n("v1")); // lowercase v rejected
    }

    // -------------------------------------------------------------
    // Envelope fixture-coverage scanner — S-EV-06 (closing-the-loop
    // gate per ADR-0048 § 6).
    // -------------------------------------------------------------

    /// Reference table for `envelope_name_to_snake_case` — the four
    /// real envelopes today. Pins behavior so a future contributor
    /// adding `FooBarBazEnvelope` knows the expected fixture-file
    /// stem without re-reading the algorithm.
    #[test]
    fn envelope_name_to_snake_case_handles_real_envelopes() {
        assert_eq!(envelope_name_to_snake_case("AllocStatusRowEnvelope"), "alloc_status_row");
        assert_eq!(envelope_name_to_snake_case("NodeHealthRowEnvelope"), "node_health_row");
        assert_eq!(envelope_name_to_snake_case("ServiceBackendRowEnvelope"), "service_backend_row");
        assert_eq!(envelope_name_to_snake_case("JobEnvelope"), "job");
    }

    /// Build a synthetic crate-root inside `tmp` with `src/lib.rs`
    /// containing `lib_rs_body`. `tests/schema_evolution/<file>` is
    /// created when `fixture_file_body` is `Some((file, body))`.
    /// Returns the crate root path.
    fn build_synthetic_crate_root(
        tmp: &std::path::Path,
        lib_rs_body: &str,
        fixture_file: Option<(&str, &str)>,
    ) -> std::path::PathBuf {
        let crate_root = tmp.join("fake_crate");
        std::fs::create_dir_all(crate_root.join("src")).expect("create_dir_all src must succeed");
        std::fs::write(crate_root.join("src/lib.rs"), lib_rs_body)
            .expect("write src/lib.rs must succeed");
        std::fs::create_dir_all(crate_root.join("tests/schema_evolution"))
            .expect("create_dir_all tests/schema_evolution must succeed");
        if let Some((file_name, body)) = fixture_file {
            std::fs::write(crate_root.join("tests/schema_evolution").join(file_name), body)
                .expect("write fixture file must succeed");
        }
        crate_root
    }

    /// S-EV-06.1 — an envelope defined in `src/` with NO matching
    /// fixture file under `tests/schema_evolution/` MUST be flagged.
    /// The violation message names the envelope and the missing
    /// fixture-file path.
    #[test]
    fn s_ev_06_1_envelope_without_fixture_file_is_flagged() {
        let tmp = tempfile::tempdir().expect("tempdir must succeed");
        // Note: no fixture file passed -> `tests/schema_evolution/`
        // is created empty.
        let crate_root = build_synthetic_crate_root(
            tmp.path(),
            "
                pub enum FooEnvelope { V1(FooV1), V2(FooV2) }
                pub struct FooV1;
                pub struct FooV2;
            ",
            None,
        );

        let violations = scan_for_envelope_fixture_coverage(&crate_root);
        assert!(
            !violations.is_empty(),
            "envelope without fixture file must be flagged; got 0 violations"
        );
        assert!(
            violations.iter().any(|v| v.banned_path.contains("FooEnvelope")),
            "violation must name FooEnvelope; got {violations:?}"
        );
        assert!(
            violations.iter().any(|v| v.banned_path.contains("tests/schema_evolution/foo.rs")
                || v.replacement_trait.contains("tests/schema_evolution/foo.rs")),
            "violation must name expected fixture path 'tests/schema_evolution/foo.rs'; \
             got {violations:?}"
        );
    }

    /// S-EV-06.2 — an envelope's fixture file exists but is missing
    /// a `FIXTURE_V<N>` constant for one of the envelope's variants.
    /// The violation message names the missing variant and the
    /// expected `FIXTURE_V<N>` constant name.
    #[test]
    fn s_ev_06_2_envelope_with_file_but_missing_variant_fixture_is_flagged() {
        let tmp = tempfile::tempdir().expect("tempdir must succeed");
        let crate_root = build_synthetic_crate_root(
            tmp.path(),
            "
                pub enum FooEnvelope { V1(FooV1), V2(FooV2) }
                pub struct FooV1;
                pub struct FooV2;
            ",
            Some((
                "foo.rs",
                r#"
                    const FIXTURE_V1: &str = "deadbeef";
                    #[test] fn v1_decodes() {}
                "#,
            )),
        );

        let violations = scan_for_envelope_fixture_coverage(&crate_root);
        assert!(
            !violations.is_empty(),
            "envelope with file but missing FIXTURE_V2 must be flagged; got 0 violations"
        );
        assert!(
            violations.iter().any(|v| v.banned_path.contains("FooEnvelope::V2")
                || v.banned_path.contains("FIXTURE_V2")
                || v.replacement_trait.contains("FIXTURE_V2")),
            "violation must name FooEnvelope::V2 / FIXTURE_V2; got {violations:?}"
        );
    }

    /// S-EV-06.3 — both variants pinned: scanner returns zero
    /// violations.
    #[test]
    fn s_ev_06_3_complete_coverage_produces_no_violations() {
        let tmp = tempfile::tempdir().expect("tempdir must succeed");
        let crate_root = build_synthetic_crate_root(
            tmp.path(),
            "
                pub enum FooEnvelope { V1(FooV1), V2(FooV2) }
                pub struct FooV1;
                pub struct FooV2;
            ",
            Some((
                "foo.rs",
                r#"
                    const FIXTURE_V1: &str = "deadbeef";
                    const FIXTURE_V2: &str = "cafef00d";
                    #[test] fn v1_decodes() {}
                    #[test] fn v2_decodes() {}
                "#,
            )),
        );

        let violations = scan_for_envelope_fixture_coverage(&crate_root);
        assert!(
            violations.is_empty(),
            "complete coverage must produce zero violations; got {violations:?}"
        );
    }

    /// S-EV-06.4 — the real `overdrive-core` crate-root passes the
    /// coverage gate. All four expected envelope types
    /// (`AllocStatusRowEnvelope`, `NodeHealthRowEnvelope`,
    /// `ServiceBackendRowEnvelope`, `JobEnvelope`) are pinned by `FIXTURE_V1` constants in the
    /// matching `tests/schema_evolution/<envelope>.rs` files.
    #[test]
    fn s_ev_06_4_real_overdrive_core_passes() {
        let crate_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let overdrive_core = crate_dir
            .parent()
            .expect("xtask crate lives directly under workspace root")
            .join("crates/overdrive-core");
        let violations = scan_for_envelope_fixture_coverage(&overdrive_core);
        assert!(
            violations.is_empty(),
            "real overdrive-core crate-root must produce zero violations; \
             found {} violation(s): {:#?}",
            violations.len(),
            violations
        );
    }

    // -------------------------------------------------------------
    // ProbeRunner Earned-Trust gate — ADR-0054 §7 / AC #4
    // -------------------------------------------------------------

    /// Path to the real production `ProbeRunner` impl block.
    fn probe_runner_source_path() -> std::path::PathBuf {
        let crate_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        crate_dir
            .parent()
            .expect("xtask crate lives directly under workspace root")
            .join("crates/overdrive-worker/src/probe_runner/mod.rs")
    }

    /// AC #4 (a) — the scanner clause MUST pass against the real
    /// `crates/overdrive-worker/src/probe_runner/mod.rs` source.
    /// Failure means the Earned-Trust gate has been removed from the
    /// runtime path; refuse to merge.
    #[test]
    fn earned_trust_gate_present_on_real_probe_runner_impl() {
        let path = probe_runner_source_path();
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        inspect_probe_runner_earned_trust_method(&source)
            .expect("real ProbeRunner impl block must declare `async fn probe(&self) -> ...`");
    }

    /// AC #4 (b) — synthetic source with `impl ProbeRunner { ... }`
    /// but no `probe` method MUST fire the lint.
    #[test]
    fn earned_trust_gate_fires_when_probe_method_missing() {
        let source = r"
            pub struct ProbeRunner;
            impl ProbeRunner {
                pub fn new() -> Self { Self }
                pub fn other_method(&self) {}
            }
        ";
        let err = inspect_probe_runner_earned_trust_method(source)
            .expect_err("missing `probe` method must fire the lint");
        let msg = format!("{err}");
        assert!(msg.contains("Earned-Trust"), "error names the missing gate; got {msg:?}");
    }

    /// Synthetic source with a fully-formed `impl ProbeRunner { async
    /// fn probe(&self) -> ... }` block MUST pass.
    #[test]
    fn earned_trust_gate_passes_on_synthetic_clean_impl() {
        let source = r"
            pub struct ProbeRunner;
            pub struct ProbeRunnerError;
            impl ProbeRunner {
                pub async fn probe(&self) -> Result<(), ProbeRunnerError> { Ok(()) }
            }
        ";
        inspect_probe_runner_earned_trust_method(source).expect("clean synthetic impl must pass");
    }

    /// A sync (non-`async`) `probe` method on `impl ProbeRunner`
    /// MUST NOT count as the Earned-Trust gate. The runtime invokes
    /// `.await` on the result; a sync stub would silently bypass the
    /// real adapter call.
    #[test]
    fn earned_trust_gate_rejects_sync_probe_method() {
        let source = r"
            pub struct ProbeRunner;
            impl ProbeRunner {
                pub fn probe(&self) {}  // not async — rejected
            }
        ";
        let _err = inspect_probe_runner_earned_trust_method(source)
            .expect_err("sync `probe` method must NOT satisfy the gate");
    }

    /// A `probe` method that takes extra arguments MUST NOT count as
    /// the Earned-Trust gate. The composition-root invocation per
    /// ADR-0054 §7 calls `runner.probe().await` with no arguments;
    /// a parameterised signature is a different method (the
    /// per-tick `probe_once_and_record`).
    #[test]
    fn earned_trust_gate_rejects_parameterised_probe_method() {
        let source = r"
            pub struct ProbeRunner;
            impl ProbeRunner {
                pub async fn probe(&self, host: &str) {}
            }
        ";
        let _err = inspect_probe_runner_earned_trust_method(source)
            .expect_err("parameterised `probe` method must NOT satisfy the gate");
    }

    /// Source with no `impl ProbeRunner` block at all surfaces an
    /// `Err` rather than silently passing — defends against the
    /// "renamed the type" failure mode.
    #[test]
    fn earned_trust_gate_errors_when_impl_block_absent() {
        let source = r"
            pub struct SomeOtherType;
            impl SomeOtherType {
                pub async fn probe(&self) {}
            }
        ";
        let err = inspect_probe_runner_earned_trust_method(source)
            .expect_err("missing impl ProbeRunner block must fire the lint");
        let msg = format!("{err}");
        assert!(
            msg.contains("impl ProbeRunner"),
            "error names the missing impl block; got {msg:?}"
        );
    }

    // -------------------------------------------------------------
    // Underscore-binding-probe-runner scanner — GAP-5 closure
    // -------------------------------------------------------------

    /// Pattern 1: `let _probe_runner = foo;` MUST be flagged.
    #[test]
    fn underscore_binding_probe_runner_let_bare_form_flagged() {
        let source = r"
            pub fn boot() {
                let probe_runner = make_runner();
                let _probe_runner = probe_runner;
            }
        ";
        let violations = scan_source_underscore_binding_probe_runner(
            source,
            std::path::Path::new("synthetic.rs"),
        )
        .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "let _probe_runner = ... must trigger exactly one violation; got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::UnderscoreBindingProbeRunner);
        assert_eq!(violations[0].banned_path, "let _probe_runner");
    }

    /// Pattern 1 with a type annotation: `let _probe_runner: Arc<...> = ...;`
    #[test]
    fn underscore_binding_probe_runner_let_with_type_annotation_flagged() {
        let source = r"
            pub fn boot() {
                let _probe_runner: Arc<ProbeRunner> = make_runner();
            }
        ";
        let violations = scan_source_underscore_binding_probe_runner(
            source,
            std::path::Path::new("synthetic.rs"),
        )
        .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "let _probe_runner: T = ... must trigger; got {violations:?}"
        );
    }

    /// Pattern 2: `let _ = probe_runner;` (destructure-discard escape
    /// hatch) MUST be flagged.
    #[test]
    fn underscore_binding_probe_runner_let_underscore_equals_flagged() {
        let source = r"
            pub fn boot() {
                let probe_runner = make_runner();
                let _ = probe_runner;
            }
        ";
        let violations = scan_source_underscore_binding_probe_runner(
            source,
            std::path::Path::new("synthetic.rs"),
        )
        .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "let _ = probe_runner must trigger exactly one violation; got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::UnderscoreBindingProbeRunner);
        assert_eq!(violations[0].banned_path, "let _ = probe_runner");
    }

    /// Pattern 2 with flexible whitespace: `let  _   =  probe_runner ;`
    #[test]
    fn underscore_binding_probe_runner_let_underscore_equals_whitespace_flexible() {
        let source = "pub fn boot() { let   _    =    probe_runner; }";
        let violations = scan_source_underscore_binding_probe_runner(
            source,
            std::path::Path::new("synthetic.rs"),
        )
        .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "whitespace-flexible `let _ = probe_runner` must trigger; got {violations:?}"
        );
    }

    /// Production destructure shape: `let (driver, _) = compose_production_driver(...).await?;`
    /// MUST NOT be flagged. The discard is a positional tuple slot, not
    /// a bound `_probe_runner` variable, and the helper retains the
    /// runner Arc via `.with_probe_runner(...)` on the driver.
    #[test]
    fn underscore_binding_probe_runner_destructure_tuple_slot_not_flagged() {
        let source = r"
            pub async fn run_server() -> Result<()> {
                let (driver, _) = compose_production_driver(
                    tcp_prober,
                    http_prober,
                    exec_prober,
                    cgroup_root,
                    clock,
                )
                .await?;
                run_server_with_obs_and_driver(config, obs, driver).await
            }
        ";
        let violations = scan_source_underscore_binding_probe_runner(
            source,
            std::path::Path::new("synthetic.rs"),
        )
        .expect("source must scan");
        assert!(
            violations.is_empty(),
            "tuple-slot discard `let (driver, _) = ...` must NOT trigger; got {violations:?}"
        );
    }

    /// Comments naming the literal pattern MUST NOT trigger the gate.
    /// The structural defense is against actual code, not documentation
    /// that describes the failure mode.
    #[test]
    fn underscore_binding_probe_runner_comments_not_flagged() {
        let source = r"
            pub fn boot() {
                // Pre-patch we wrote: let _probe_runner = probe_runner;
                /* Now we write: let _ = probe_runner; */
                /// Docstring: let _probe_runner = foo;
                let probe_runner = make_runner();
                run_with(probe_runner);
            }
        ";
        let violations = scan_source_underscore_binding_probe_runner(
            source,
            std::path::Path::new("synthetic.rs"),
        )
        .expect("source must scan");
        assert!(
            violations.is_empty(),
            "comments naming the literal pattern must NOT trigger; got {violations:?}"
        );
    }

    /// Whole-token matching: `_probe_runner_x` and similar distinct
    /// identifiers MUST NOT match the `_probe_runner` token. Same for
    /// `probe_runner_clone` on the RHS of `let _ = ...`.
    #[test]
    fn underscore_binding_probe_runner_distinct_identifiers_not_flagged() {
        let source = r"
            pub fn boot() {
                let _probe_runner_x = make_runner();
                let _ = probe_runner_clone;
                let _ = probe_runner_handle.spawn();
            }
        ";
        let violations = scan_source_underscore_binding_probe_runner(
            source,
            std::path::Path::new("synthetic.rs"),
        )
        .expect("source must scan");
        assert!(violations.is_empty(), "distinct identifiers must NOT trigger; got {violations:?}");
    }

    /// The actual current `crates/overdrive-control-plane/src/lib.rs`
    /// MUST scan clean — the production composition root uses
    /// `compose_production_driver(...)` + the tuple-slot discard
    /// pattern that does not match either banned shape.
    #[test]
    fn underscore_binding_probe_runner_real_control_plane_lib_clean() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask/.. is workspace root")
            .join("crates/overdrive-control-plane/src/lib.rs");
        let source = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("read {}: {e}", path.display());
        });
        let violations = scan_source_underscore_binding_probe_runner(
            &source,
            std::path::Path::new("crates/overdrive-control-plane/src/lib.rs"),
        )
        .expect("source must scan");
        assert!(
            violations.is_empty(),
            "real control-plane lib.rs must be clean post-GAP-4+5 patch; got {violations:?}"
        );
    }

    /// Path-scoping: source outside `crates/overdrive-control-plane/src/`
    /// is not gated by `scan_workspace`'s dispatch loop. Verify the
    /// scope predicate directly.
    #[test]
    fn underscore_binding_probe_runner_path_scope_in_crate() {
        assert!(underscore_binding_probe_runner_path_in_scope(std::path::Path::new(
            "crates/overdrive-control-plane/src/lib.rs"
        )));
        assert!(underscore_binding_probe_runner_path_in_scope(std::path::Path::new(
            "crates/overdrive-control-plane/src/worker/mod.rs"
        )));
    }

    /// Path-scoping: source outside the control-plane crate's `src/`
    /// is OUT of scope.
    #[test]
    fn underscore_binding_probe_runner_path_scope_out_of_crate() {
        assert!(!underscore_binding_probe_runner_path_in_scope(std::path::Path::new(
            "crates/overdrive-worker/src/probe_runner/mod.rs"
        )));
        assert!(!underscore_binding_probe_runner_path_in_scope(std::path::Path::new(
            "crates/overdrive-control-plane/tests/acceptance/probe_runner_composition.rs"
        )));
        assert!(!underscore_binding_probe_runner_path_in_scope(std::path::Path::new(
            "crates/overdrive-cli/src/main.rs"
        )));
    }

    // -------------------------------------------------------------
    // GAP-3 closure — ProbeRunner Earned-Trust gate absence scanners
    // -------------------------------------------------------------

    /// Path to the real `crates/overdrive-control-plane/src/probe_runner_boot.rs`.
    fn probe_runner_boot_source_path() -> std::path::PathBuf {
        let crate_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        crate_dir
            .parent()
            .expect("xtask crate lives directly under workspace root")
            .join("crates/overdrive-control-plane/src/probe_runner_boot.rs")
    }

    /// Path to the real `crates/overdrive-control-plane/src/lib.rs`.
    fn control_plane_lib_rs_source_path() -> std::path::PathBuf {
        let crate_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        crate_dir
            .parent()
            .expect("xtask crate lives directly under workspace root")
            .join("crates/overdrive-control-plane/src/lib.rs")
    }

    // ---------------- ProbeGateInvocationMissing tests ----------------

    /// (a) The real `probe_runner_boot.rs` contains `runner.probe().await`
    /// outside `#[cfg(test)]` — the scanner MUST produce zero violations.
    #[test]
    fn probe_gate_invocation_real_source_is_clean() {
        let path = probe_runner_boot_source_path();
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let violations =
            scan_source_probe_gate_invocation_present(&source, &path).expect("source must scan");
        assert!(
            violations.is_empty(),
            "real probe_runner_boot.rs must contain `.probe()` outside #[cfg(test)]; \
             got {violations:?}"
        );
    }

    /// (b) Synthetic source with the `.probe()` call REMOVED (replaced
    /// with `Ok(Arc::new(...))`) — scanner MUST emit a violation.
    #[test]
    fn probe_gate_invocation_missing_is_flagged() {
        let source = r"
            use std::sync::Arc;
            pub async fn compose_and_probe_runner_gate(
                tcp_prober: Arc<dyn TcpProber>,
                http_prober: Arc<dyn HttpProber>,
                exec_prober: Arc<dyn ExecProber>,
            ) -> Result<Arc<ProbeRunner>, ControlPlaneError> {
                let runner = Arc::new(ProbeRunner::new(tcp_prober, http_prober, exec_prober));
                Ok(runner)
            }
        ";
        let violations =
            scan_source_probe_gate_invocation_present(source, std::path::Path::new("synthetic.rs"))
                .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "removed `.probe()` call must trigger exactly one violation; got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::ProbeGateInvocationMissing);
    }

    /// (c) Synthetic source with `.probe()` only inside `#[cfg(test)]` —
    /// the production path is still unguarded; scanner MUST flag.
    #[test]
    fn probe_gate_invocation_only_in_cfg_test_is_flagged() {
        let source = r"
            use std::sync::Arc;
            pub async fn compose_and_probe_runner_gate(
                tcp_prober: Arc<dyn TcpProber>,
            ) -> Result<Arc<ProbeRunner>, ControlPlaneError> {
                let runner = Arc::new(ProbeRunner::new(tcp_prober));
                Ok(runner)
            }

            #[cfg(test)]
            mod tests {
                #[tokio::test]
                async fn probe_is_invoked_under_test() {
                    let runner = make_runner();
                    let _ = runner.probe().await;
                }
            }
        ";
        let violations =
            scan_source_probe_gate_invocation_present(source, std::path::Path::new("synthetic.rs"))
                .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            ".probe() inside #[cfg(test)] only must STILL trigger; got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::ProbeGateInvocationMissing);
    }

    /// (d) Synthetic source with a similarly-named method (`probe_async`
    /// or `probe_v2`) — the contract is `.probe()` specifically; the
    /// scanner MUST flag.
    #[test]
    fn probe_gate_invocation_distinct_method_name_is_flagged() {
        let source = r"
            use std::sync::Arc;
            pub async fn compose_and_probe_runner_gate(
                tcp_prober: Arc<dyn TcpProber>,
            ) -> Result<Arc<ProbeRunner>, ControlPlaneError> {
                let runner = Arc::new(ProbeRunner::new(tcp_prober));
                let _ = runner.probe_async().await;
                let _ = runner.probe_v2().await;
                Ok(runner)
            }
        ";
        let violations =
            scan_source_probe_gate_invocation_present(source, std::path::Path::new("synthetic.rs"))
                .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "similar-but-distinct method names must NOT satisfy the contract; got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::ProbeGateInvocationMissing);
    }

    // ---------------- ProbeGateHelperUnused tests ----------------

    /// (e) The real `lib.rs` production composition calls
    /// `compose_and_probe_runner_gate_with_reports(...)` — scanner MUST
    /// produce zero violations.
    #[test]
    fn probe_gate_helper_real_lib_rs_is_clean() {
        let path = control_plane_lib_rs_source_path();
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let violations =
            scan_source_probe_gate_helper_invoked(&source, &path).expect("source must scan");
        assert!(
            violations.is_empty(),
            "real lib.rs must invoke an approved Earned-Trust gate helper outside #[cfg(test)]; \
             got {violations:?}"
        );
    }

    /// (f) Synthetic `lib.rs` with the `compose_and_probe_runner_gate(...)`
    /// call removed — scanner MUST emit a violation.
    #[test]
    fn probe_gate_helper_missing_call_is_flagged() {
        let source = r"
            pub async fn compose_production_driver() -> Result<Driver, Error> {
                let driver = ExecDriver::new();
                Ok(driver)
            }
        ";
        let violations =
            scan_source_probe_gate_helper_invoked(source, std::path::Path::new("synthetic.rs"))
                .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "missing `compose_and_probe_runner_gate` call must trigger; got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::ProbeGateHelperUnused);
    }

    /// (g) Synthetic `lib.rs` where the call exists only inside
    /// `#[cfg(test)]` — production path still doesn't reach it;
    /// scanner MUST flag.
    #[test]
    fn probe_gate_helper_only_in_cfg_test_is_flagged() {
        let source = r"
            pub async fn compose_production_driver() -> Result<Driver, Error> {
                let driver = ExecDriver::new();
                Ok(driver)
            }

            #[cfg(test)]
            mod tests {
                #[tokio::test]
                async fn helper_called_under_test() {
                    let _ = compose_and_probe_runner_gate(tcp, http, exec).await;
                }
            }
        ";
        let violations =
            scan_source_probe_gate_helper_invoked(source, std::path::Path::new("synthetic.rs"))
                .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "helper call inside #[cfg(test)] only must STILL trigger; got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::ProbeGateHelperUnused);
    }

    /// Qualified-path call (`probe_runner_boot::compose_and_probe_runner_gate`)
    /// MUST satisfy the contract — the trailing segment is what matters.
    #[test]
    fn probe_gate_helper_qualified_path_satisfies_contract() {
        let source = r"
            pub async fn compose_production_driver() -> Result<Driver, Error> {
                let _runner = probe_runner_boot::compose_and_probe_runner_gate(
                    tcp_prober, http_prober, exec_prober,
                ).await?;
                Ok(driver)
            }
        ";
        let violations =
            scan_source_probe_gate_helper_invoked(source, std::path::Path::new("synthetic.rs"))
                .expect("source must scan");
        assert!(
            violations.is_empty(),
            "qualified path call must satisfy the contract; got {violations:?}"
        );
    }

    /// The shared-board composition's exact helper name satisfies the gate.
    /// CONTRACT_SHAPE: pure-function.
    #[allow(clippy::doc_markdown, reason = "exact per-test contract declaration")]
    #[test]
    fn probe_gate_helper_with_reports_qualified_path_satisfies_contract() {
        let source = r"
            pub async fn compose_production_driver() -> Result<Driver, Error> {
                let _runner = probe_runner_boot::compose_and_probe_runner_gate_with_reports(
                    tcp_prober, http_prober, clock, observations, guest_dial, reports,
                ).await?;
                Ok(driver)
            }
        ";
        let violations =
            scan_source_probe_gate_helper_invoked(source, std::path::Path::new("synthetic.rs"))
                .expect("source must scan");
        assert!(
            violations.is_empty(),
            "exact shared-report gate helper must satisfy the contract; got {violations:?}"
        );
    }

    /// A prefix/lookalike helper is not an approved gate call.
    /// CONTRACT_SHAPE: pure-function.
    #[allow(clippy::doc_markdown, reason = "exact per-test contract declaration")]
    #[test]
    fn probe_gate_helper_lookalike_name_does_not_satisfy_contract() {
        let source = r"
            pub async fn compose_production_driver() -> Result<Driver, Error> {
                let _runner = probe_runner_boot::compose_and_probe_runner_gate_with_reports_disabled(
                    tcp_prober, http_prober, clock, observations, guest_dial, reports,
                ).await?;
                Ok(driver)
            }
        ";
        let violations =
            scan_source_probe_gate_helper_invoked(source, std::path::Path::new("synthetic.rs"))
                .expect("source must scan");
        assert_eq!(
            violations.len(),
            1,
            "lookalike helper names must not satisfy the exact contract; got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::ProbeGateHelperUnused);
    }

    // ------- ADR-0077 § D7 Layer 2: LogicalTimestamp struct literal -------

    /// Workspace root, derived from the xtask crate's manifest dir.
    fn workspace_root() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask crate lives directly under workspace root")
            .to_path_buf()
    }

    /// (a) The census § D7 demands: the **real**
    /// `crates/overdrive-control-plane/src/` tree must scan clean.
    ///
    /// This is the load-bearing test — it is the mechanical form of the
    /// ADR's per-site disposition table for Unit A. Sites 1–8 migrate to
    /// `LogicalTimestamp::dominating`; every literal that remains in that
    /// tree must be inside `#[cfg(test)]`. If a future edit re-introduces
    /// a production literal, or moves a fixture out of a `#[cfg(test)]`
    /// module, this fails.
    #[test]
    fn logical_timestamp_literal_real_control_plane_src_is_clean() {
        let src = workspace_root().join("crates/overdrive-control-plane/src");
        let files = collect_rs_files(&src).expect("control-plane src must be walkable");
        assert!(!files.is_empty(), "control-plane src must contain .rs files");
        let mut violations = Vec::new();
        for rs in files {
            let rel = rs.strip_prefix(workspace_root()).unwrap_or(&rs).to_path_buf();
            if !logical_timestamp_literal_path_in_scope(&rel) {
                continue;
            }
            let source = std::fs::read_to_string(&rs)
                .unwrap_or_else(|e| panic!("read {}: {e}", rs.display()));
            violations.extend(
                scan_source_logical_timestamp_literal(&source, &rel)
                    .unwrap_or_else(|e| panic!("parse {}: {e}", rs.display())),
            );
        }
        assert!(
            violations.is_empty(),
            "crates/overdrive-control-plane/src must construct every LogicalTimestamp \
             via `LogicalTimestamp::dominating` (ADR-0077 § D1); got {violations:?}"
        );
    }

    /// (b) A production struct literal is flagged.
    #[test]
    fn logical_timestamp_literal_in_production_is_flagged() {
        let source = r"
            fn write_row(tick: u64, node: NodeId) -> AllocStatusRow {
                AllocStatusRow {
                    updated_at: LogicalTimestamp { counter: tick + 1, writer: node },
                }
            }
        ";
        let violations =
            scan_source_logical_timestamp_literal(source, Path::new("x.rs")).expect("parses");
        assert_eq!(violations.len(), 1, "expected exactly one violation; got {violations:?}");
        assert_eq!(violations[0].kind, BannedKind::LogicalTimestampStructLiteral);
        assert_eq!(violations[0].line, 4, "violation must point at the literal");
    }

    /// (c) The sanctioned constructor call is NOT flagged.
    #[test]
    fn logical_timestamp_dominating_call_is_clean() {
        let source = r"
            fn write_row(tick: u64, node: NodeId, prior: Option<&LogicalTimestamp>) -> Row {
                Row { updated_at: LogicalTimestamp::dominating(tick, node, prior) }
            }
        ";
        let violations =
            scan_source_logical_timestamp_literal(source, Path::new("x.rs")).expect("parses");
        assert!(violations.is_empty(), "`dominating` call must not be flagged; got {violations:?}");
    }

    /// (d) Literals inside `#[cfg(test)]` items are exempt — module,
    /// free fn, and impl-method forms all suppress.
    #[test]
    fn logical_timestamp_literal_in_cfg_test_is_exempt() {
        let source = r"
            #[cfg(test)]
            mod tests {
                fn ts(c: u64) -> LogicalTimestamp {
                    LogicalTimestamp { counter: c, writer: node() }
                }
            }

            #[cfg(test)]
            fn fixture() -> LogicalTimestamp {
                LogicalTimestamp { counter: 1, writer: node() }
            }

            impl Fixtures {
                #[cfg(test)]
                fn stamp(&self) -> LogicalTimestamp {
                    LogicalTimestamp { counter: 2, writer: node() }
                }
            }
        ";
        let violations =
            scan_source_logical_timestamp_literal(source, Path::new("x.rs")).expect("parses");
        assert!(violations.is_empty(), "#[cfg(test)] literals must be exempt; got {violations:?}");
    }

    /// (e) The defining `impl LogicalTimestamp` block may construct the
    /// value — that is `dominating`'s own body.
    #[test]
    fn logical_timestamp_literal_in_defining_impl_is_exempt() {
        let source = r"
            impl LogicalTimestamp {
                pub fn dominating(t: u64, w: NodeId, p: Option<&Self>) -> LogicalTimestamp {
                    LogicalTimestamp { counter: t, writer: w }
                }
            }
        ";
        let violations =
            scan_source_logical_timestamp_literal(source, Path::new("x.rs")).expect("parses");
        assert!(
            violations.is_empty(),
            "the defining impl block must be exempt; got {violations:?}"
        );
    }

    /// (f) A non-`#[cfg(test)]` fn nested inside a production `impl` for
    /// some *other* type is still flagged — the defining-impl exemption
    /// must not leak to unrelated impls.
    #[test]
    fn logical_timestamp_literal_in_unrelated_impl_is_flagged() {
        let source = r"
            impl ActionShim {
                fn stamp(&self, tick: u64) -> LogicalTimestamp {
                    LogicalTimestamp { counter: tick, writer: self.node.clone() }
                }
            }
        ";
        let violations =
            scan_source_logical_timestamp_literal(source, Path::new("x.rs")).expect("parses");
        assert_eq!(violations.len(), 1, "unrelated impl must not be exempt; got {violations:?}");
    }

    /// (g) Path scoping — the post-staging scope ruling, made
    /// falsifiable.
    ///
    /// Both `overdrive-control-plane/src/` and `overdrive-core/src/`
    /// are in scope since ADR-0079 § D6 landed Unit B (sites 9 and 10);
    /// `tests/` trees are NOT (the clause guards production source
    /// only); and `src/testing/**` is excluded because it is gated at
    /// its declaration in `lib.rs` rather than in-file.
    #[test]
    fn logical_timestamp_literal_path_scope_covers_both_crates() {
        let in_scope = [
            "crates/overdrive-control-plane/src/action_shim/mod.rs",
            // Unit B — widened here when sites 9 and 10 landed.
            "crates/overdrive-core/src/reconcilers/backend_discovery_bridge.rs",
            "crates/overdrive-core/src/service_lifecycle.rs",
        ];
        let out_of_scope = [
            // Declaration-gated test-support code (see the exclusion comment).
            "crates/overdrive-core/src/testing/observation_store.rs",
            // Test trees are never production source.
            "crates/overdrive-control-plane/tests/integration/adopt_on_restart.rs",
            // Non-Rust files.
            "crates/overdrive-control-plane/src/notes.md",
        ];
        for p in in_scope {
            assert!(logical_timestamp_literal_path_in_scope(Path::new(p)), "{p} must be in scope");
        }
        for p in out_of_scope {
            assert!(
                !logical_timestamp_literal_path_in_scope(Path::new(p)),
                "{p} must be out of scope"
            );
        }
    }

    /// (h) The positive census for the WIDENED scope: the **real**
    /// `crates/overdrive-core/src/` tree must scan clean.
    ///
    /// This replaces the Unit-A-era tripwire
    /// (`logical_timestamp_unit_b_sites_still_carry_literals`), which
    /// asserted sites 9 and 10 *still carried literals* so that
    /// migrating them would go red and prompt the widening. ADR-0079
    /// § D4 migrated both and § D6 widened the scope in the same change,
    /// so the tripwire has discharged its purpose and is DELETED rather
    /// than rewritten to assert something else — the condition it
    /// defended (a silently-narrow gate) no longer exists
    /// (`.claude/rules/development.md` § "Deletion discipline").
    ///
    /// This test is written from scratch against the new requirement —
    /// "the widened scope stays clean" — mirroring
    /// `logical_timestamp_literal_real_control_plane_src_is_clean` above
    /// and `crash_observability_literal_real_src_is_clean` below, which
    /// are the established shape for exactly this obligation.
    #[test]
    fn logical_timestamp_literal_real_core_src_is_clean() {
        let src = workspace_root().join("crates/overdrive-core/src");
        let files = collect_rs_files(&src).expect("overdrive-core src must be walkable");
        assert!(!files.is_empty(), "overdrive-core src must contain .rs files");
        let mut scanned = 0usize;
        let mut violations = Vec::new();
        for rs in files {
            let rel = rs.strip_prefix(workspace_root()).unwrap_or(&rs).to_path_buf();
            if !logical_timestamp_literal_path_in_scope(&rel) {
                continue;
            }
            scanned += 1;
            let source = std::fs::read_to_string(&rs)
                .unwrap_or_else(|e| panic!("read {}: {e}", rs.display()));
            violations.extend(
                scan_source_logical_timestamp_literal(&source, &rel)
                    .unwrap_or_else(|e| panic!("parse {}: {e}", rs.display())),
            );
        }
        assert!(scanned > 0, "the widened census must actually scan files");
        assert!(
            violations.is_empty(),
            "crates/overdrive-core/src must construct every LogicalTimestamp via \
             `LogicalTimestamp::dominating` (ADR-0077 § D1 / ADR-0079 § D6); \
             got {violations:?}"
        );
    }

    // ------- ADR-0078 § Enforcement Layer 2: crash-observability literals -------

    /// (a) The census ADR-0078 § Enforcement demands: the **real**
    /// `crates/overdrive-core/src/` and
    /// `crates/overdrive-control-plane/src/` trees must scan clean.
    ///
    /// This is the load-bearing test — it is the mechanical form of the
    /// ADR's clause-2 census obligation. § D2 site 7 routes the exit
    /// observer's raw `AllocStatusRow { .. }` literal through
    /// `build_alloc_status_row`, leaving the builder itself as the only
    /// production construction site (exempt as the sanctioned
    /// constructor). If a future edit writes a new raw literal — the
    /// shape that silently resets `restart_count` on every write — this
    /// fails.
    #[test]
    fn crash_observability_literal_real_src_is_clean() {
        let roots = [
            workspace_root().join("crates/overdrive-core/src"),
            workspace_root().join("crates/overdrive-control-plane/src"),
        ];
        let mut scanned = 0usize;
        let mut violations = Vec::new();
        for src in roots {
            let files =
                collect_rs_files(&src).unwrap_or_else(|e| panic!("walk {}: {e}", src.display()));
            assert!(!files.is_empty(), "{} must contain .rs files", src.display());
            for rs in files {
                let rel = rs.strip_prefix(workspace_root()).unwrap_or(&rs).to_path_buf();
                if !crash_facts_literal_path_in_scope(&rel) {
                    continue;
                }
                scanned += 1;
                let source = std::fs::read_to_string(&rs)
                    .unwrap_or_else(|e| panic!("read {}: {e}", rs.display()));
                violations.extend(
                    scan_source_crash_observability_literal(&source, &rel)
                        .unwrap_or_else(|e| panic!("parse {}: {e}", rs.display())),
                );
            }
        }
        assert!(scanned > 0, "the scoped census must actually scan files");
        assert!(
            violations.is_empty(),
            "crates/{{overdrive-core,overdrive-control-plane}}/src must construct every \
             AllocStatusRow through `build_alloc_status_row` (ADR-0078 § D2); got {violations:?}"
        );
    }

    /// (b) A production raw `AllocStatusRow { .. }` literal is flagged —
    /// including the exact shape that silently resets the counter.
    #[test]
    fn crash_observability_raw_alloc_row_literal_is_flagged() {
        let source = r"
            fn write_crash_row(prior: &AllocStatusRow) -> AllocStatusRow {
                AllocStatusRow {
                    state: AllocState::Failed,
                    last_terminated: None,
                    restart_count: 0,
                }
            }
        ";
        let violations =
            scan_source_crash_observability_literal(source, Path::new("x.rs")).expect("parses");
        assert_eq!(violations.len(), 1, "expected exactly one violation; got {violations:?}");
        assert_eq!(violations[0].kind, BannedKind::CrashObservabilityStructLiteral);
        assert_eq!(violations[0].line, 3, "violation must point at the literal");
    }

    /// (c) `LastTerminated { .. }` and `CrashFacts { .. }` literals are
    /// flagged too — clause 1 of the ADR's Layer-2 list.
    #[test]
    fn crash_observability_helper_type_literals_are_flagged() {
        let source = r"
            fn forge() -> CrashFacts {
                CrashFacts {
                    last_terminated: Some(LastTerminated { state: AllocState::Failed }),
                    restart_count: 99,
                }
            }
        ";
        let violations =
            scan_source_crash_observability_literal(source, Path::new("x.rs")).expect("parses");
        assert_eq!(violations.len(), 2, "expected both literals flagged; got {violations:?}");
    }

    /// (d) The sanctioned constructor is exempt — it is the one function
    /// whose whole job is to produce the row, and § D2 routes every
    /// production writer through it.
    #[test]
    fn crash_observability_sanctioned_constructor_is_exempt() {
        let source = r"
            fn build_alloc_status_row(prior: Option<&AllocStatusRow>) -> AllocStatusRow {
                let facts = CrashFacts::advance(prior, state);
                AllocStatusRow {
                    last_terminated: facts.last_terminated,
                    restart_count: facts.restart_count,
                }
            }
        ";
        let violations =
            scan_source_crash_observability_literal(source, Path::new("x.rs")).expect("parses");
        assert!(
            violations.is_empty(),
            "the sanctioned constructor must not be flagged; got {violations:?}"
        );
    }

    /// (e) A differently-named helper does NOT inherit the exemption —
    /// the exemption is a named function, not a path allowlist.
    #[test]
    fn crash_observability_lookalike_helper_is_not_exempt() {
        let source = r"
            fn build_alloc_status_row_v2(prior: Option<&AllocStatusRow>) -> AllocStatusRow {
                AllocStatusRow { last_terminated: None, restart_count: 0 }
            }
        ";
        let violations =
            scan_source_crash_observability_literal(source, Path::new("x.rs")).expect("parses");
        assert_eq!(
            violations.len(),
            1,
            "a lookalike helper must not inherit the exemption; got {violations:?}"
        );
    }

    /// (f) Literals inside `#[cfg(test)]` items are exempt — module,
    /// free fn, and impl-method forms all suppress.
    #[test]
    fn crash_observability_literal_in_cfg_test_is_exempt() {
        let source = r"
            #[cfg(test)]
            mod tests {
                fn row() -> AllocStatusRow {
                    AllocStatusRow { last_terminated: None, restart_count: 0 }
                }
            }

            #[cfg(test)]
            fn fixture() -> AllocStatusRow {
                AllocStatusRow { last_terminated: None, restart_count: 3 }
            }
        ";
        let violations =
            scan_source_crash_observability_literal(source, Path::new("x.rs")).expect("parses");
        assert!(violations.is_empty(), "cfg(test) literals are exempt; got {violations:?}");
    }

    /// (g) `src/testing/**` is out of scope — gated at its declaration,
    /// invisible to a per-file scanner.
    #[test]
    fn crash_observability_src_testing_is_out_of_scope() {
        assert!(!crash_facts_literal_path_in_scope(Path::new(
            "crates/overdrive-core/src/testing/observation_store.rs"
        )));
        assert!(crash_facts_literal_path_in_scope(Path::new(
            "crates/overdrive-core/src/traits/observation_store.rs"
        )));
        assert!(crash_facts_literal_path_in_scope(Path::new(
            "crates/overdrive-control-plane/src/worker/exit_observer.rs"
        )));
        assert!(!crash_facts_literal_path_in_scope(Path::new(
            "crates/overdrive-sim/src/invariants/evaluators.rs"
        )));
    }

    // ------- DWD-09 clauses 1-3: cloud-hypervisor argv literal bans -------

    /// (a) The real `crates/overdrive-host/src` tree — the one crate
    /// carrying `--disk` / `--seccomp` today — must scan clean for all
    /// three argv literals: every occurrence sits inside the sanctioned
    /// `create` fn. `--landlock-rules` is Slice 03 scope and does not
    /// exist in tree yet, so it trivially scans clean too.
    #[test]
    fn ch_argv_literal_real_src_is_clean() {
        let src = workspace_root().join("crates/overdrive-host/src");
        let files =
            collect_rs_files(&src).unwrap_or_else(|e| panic!("walk {}: {e}", src.display()));
        assert!(!files.is_empty(), "{} must contain .rs files", src.display());
        let mut violations = Vec::new();
        for rs in files {
            let rel = rs.strip_prefix(workspace_root()).unwrap_or(&rs).to_path_buf();
            let source = std::fs::read_to_string(&rs)
                .unwrap_or_else(|e| panic!("read {}: {e}", rs.display()));
            violations.extend(
                scan_source_ch_disk_arg_literal(&source, &rel)
                    .unwrap_or_else(|e| panic!("parse {}: {e}", rs.display())),
            );
            violations.extend(
                scan_source_ch_landlock_rules_arg_literal(&source, &rel)
                    .unwrap_or_else(|e| panic!("parse {}: {e}", rs.display())),
            );
            violations.extend(
                scan_source_ch_seccomp_arg_literal(&source, &rel)
                    .unwrap_or_else(|e| panic!("parse {}: {e}", rs.display())),
            );
        }
        assert!(
            violations.is_empty(),
            "overdrive-host/src must construct every CH argv literal only inside \
             CloudHypervisorVmm::create; got {violations:?}"
        );
    }

    /// (b) A `--disk` literal outside the sanctioned `(file, fn)` pair is
    /// flagged.
    #[test]
    fn ch_disk_arg_literal_outside_sanctioned_fn_is_flagged() {
        let source = r#"
            fn render_disk_arg_elsewhere() -> String {
                let mut cmd = String::new();
                cmd.push_str("--disk");
                cmd
            }
        "#;
        let violations = scan_source_ch_disk_arg_literal(
            source,
            Path::new("crates/overdrive-worker/src/rogue.rs"),
        )
        .expect("parses");
        assert_eq!(violations.len(), 1, "expected exactly one violation; got {violations:?}");
        assert_eq!(violations[0].kind, BannedKind::CloudHypervisorDiskArgLiteral);
    }

    /// (c) A `--disk` literal inside the sanctioned `(vmm.rs, create)` pair
    /// is exempt.
    #[test]
    fn ch_disk_arg_literal_inside_sanctioned_site_is_exempt() {
        let source = r#"
            impl CloudHypervisorVmm {
                async fn create(&self) {
                    cmd.arg("--disk").arg(disk_arg);
                }
            }
        "#;
        let violations =
            scan_source_ch_disk_arg_literal(source, Path::new("crates/overdrive-host/src/vmm.rs"))
                .expect("parses");
        assert!(
            violations.is_empty(),
            "the sanctioned (file, fn) pair must not be flagged; got {violations:?}"
        );
    }

    /// (d) A differently-named fn in the sanctioned FILE does NOT inherit
    /// the exemption — the gate is `(file, fn)`, not `file` alone.
    #[test]
    fn ch_disk_arg_literal_lookalike_fn_in_sanctioned_file_is_not_exempt() {
        let source = r#"
            impl CloudHypervisorVmm {
                async fn probe(&self) {
                    cmd.arg("--disk");
                }
            }
        "#;
        let violations =
            scan_source_ch_disk_arg_literal(source, Path::new("crates/overdrive-host/src/vmm.rs"))
                .expect("parses");
        assert_eq!(
            violations.len(),
            1,
            "a differently-named fn in the sanctioned FILE must not inherit the exemption; \
             got {violations:?}"
        );
    }

    /// (e) A `create` fn outside the sanctioned FILE does NOT inherit the
    /// exemption — the gate is `(file, fn)`, not `fn` alone.
    #[test]
    fn ch_disk_arg_literal_correct_fn_wrong_file_is_not_exempt() {
        let source = r#"
            impl SomeOtherType {
                async fn create(&self) {
                    cmd.arg("--disk");
                }
            }
        "#;
        let violations = scan_source_ch_disk_arg_literal(
            source,
            Path::new("crates/overdrive-worker/src/rogue.rs"),
        )
        .expect("parses");
        assert_eq!(
            violations.len(),
            1,
            "a `create` fn outside the sanctioned FILE must not inherit the exemption; \
             got {violations:?}"
        );
    }

    /// (f) Literals inside `#[cfg(test)]` items are exempt.
    #[test]
    fn ch_disk_arg_literal_in_cfg_test_is_exempt() {
        let source = r#"
            #[cfg(test)]
            mod tests {
                fn fixture() -> &'static str {
                    "--disk"
                }
            }
        "#;
        let violations = scan_source_ch_disk_arg_literal(
            source,
            Path::new("crates/overdrive-worker/src/rogue.rs"),
        )
        .expect("parses");
        assert!(violations.is_empty(), "cfg(test) literals are exempt; got {violations:?}");
    }

    /// A `--landlock-rules` literal outside the sanctioned site is
    /// flagged. Forward-looking clause — the literal is Slice 03 scope and
    /// does not exist in tree yet.
    #[test]
    fn ch_landlock_rules_arg_literal_outside_sanctioned_fn_is_flagged() {
        let source = r#"
            fn render_landlock_elsewhere() -> &'static str {
                "--landlock-rules"
            }
        "#;
        let violations = scan_source_ch_landlock_rules_arg_literal(
            source,
            Path::new("crates/overdrive-worker/src/rogue.rs"),
        )
        .expect("parses");
        assert_eq!(violations.len(), 1, "expected exactly one violation; got {violations:?}");
        assert_eq!(violations[0].kind, BannedKind::CloudHypervisorLandlockRulesArgLiteral);
    }

    /// A `--landlock-rules` literal inside the sanctioned `(vmm.rs,
    /// create)` pair is exempt.
    #[test]
    fn ch_landlock_rules_arg_literal_inside_sanctioned_site_is_exempt() {
        let source = r#"
            impl CloudHypervisorVmm {
                async fn create(&self) {
                    cmd.arg("--landlock-rules").arg(rules);
                }
            }
        "#;
        let violations = scan_source_ch_landlock_rules_arg_literal(
            source,
            Path::new("crates/overdrive-host/src/vmm.rs"),
        )
        .expect("parses");
        assert!(
            violations.is_empty(),
            "the sanctioned (file, fn) pair must not be flagged; got {violations:?}"
        );
    }

    /// A `--seccomp` literal outside the sanctioned site is flagged.
    #[test]
    fn ch_seccomp_arg_literal_outside_sanctioned_fn_is_flagged() {
        let source = r#"
            fn render_seccomp_elsewhere() -> &'static str {
                "--seccomp"
            }
        "#;
        let violations = scan_source_ch_seccomp_arg_literal(
            source,
            Path::new("crates/overdrive-worker/src/rogue.rs"),
        )
        .expect("parses");
        assert_eq!(violations.len(), 1, "expected exactly one violation; got {violations:?}");
        assert_eq!(violations[0].kind, BannedKind::CloudHypervisorSeccompArgLiteral);
    }

    /// A `--seccomp` literal inside the sanctioned `(vmm.rs, create)` pair
    /// is exempt.
    #[test]
    fn ch_seccomp_arg_literal_inside_sanctioned_site_is_exempt() {
        let source = r#"
            impl CloudHypervisorVmm {
                async fn create(&self) {
                    cmd.arg("--seccomp").arg(seccomp_arg);
                }
            }
        "#;
        let violations = scan_source_ch_seccomp_arg_literal(
            source,
            Path::new("crates/overdrive-host/src/vmm.rs"),
        )
        .expect("parses");
        assert!(
            violations.is_empty(),
            "the sanctioned (file, fn) pair must not be flagged; got {violations:?}"
        );
    }

    // ------- DWD-09 clause 4: MemoryPlan struct-literal ban -------

    /// (a) A representative sample of non-overdrive-core crates must scan
    /// clean — `MemoryPlan`'s private fields mean no other crate can
    /// construct the literal today; this clause is a forward-looking
    /// guard against a future visibility relaxation.
    #[test]
    fn memory_plan_literal_real_workspace_is_clean() {
        let roots = [
            workspace_root().join("crates/overdrive-host/src"),
            workspace_root().join("crates/overdrive-worker/src"),
            workspace_root().join("crates/overdrive-cli/src"),
            workspace_root().join("crates/overdrive-control-plane/src"),
            workspace_root().join("crates/overdrive-sim/src"),
        ];
        let mut scanned = 0usize;
        let mut violations = Vec::new();
        for src in roots {
            let files =
                collect_rs_files(&src).unwrap_or_else(|e| panic!("walk {}: {e}", src.display()));
            assert!(!files.is_empty(), "{} must contain .rs files", src.display());
            for rs in files {
                let rel = rs.strip_prefix(workspace_root()).unwrap_or(&rs).to_path_buf();
                if !memory_plan_literal_path_in_scope(&rel) {
                    continue;
                }
                scanned += 1;
                let source = std::fs::read_to_string(&rs)
                    .unwrap_or_else(|e| panic!("read {}: {e}", rs.display()));
                violations.extend(
                    scan_source_memory_plan_literal(&source, &rel)
                        .unwrap_or_else(|e| panic!("parse {}: {e}", rs.display())),
                );
            }
        }
        assert!(scanned > 0, "the scoped census must actually scan files");
        assert!(
            violations.is_empty(),
            "no crate outside overdrive-core may construct a MemoryPlan literal; \
             got {violations:?}"
        );
    }

    // ------- DWD-09 clause 5: release_supervision placement -------

    /// (a) The real `worker/exit_observer.rs` file scans clean — exactly
    /// one `release_supervision` call, outside `match outcome`.
    #[test]
    fn release_supervision_real_exit_observer_is_clean() {
        let path =
            workspace_root().join("crates/overdrive-control-plane/src/worker/exit_observer.rs");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let violations = scan_source_release_supervision_placement(
            &source,
            Path::new("worker/exit_observer.rs"),
        )
        .expect("parses");
        assert!(
            violations.is_empty(),
            "the real exit_observer.rs must carry exactly one release_supervision call \
             outside match outcome; got {violations:?}"
        );
    }

    /// (b) A SECOND `release_supervision` call (even both outside any
    /// `match`) is flagged — "more than one call" is banned regardless of
    /// where each call sits.
    #[test]
    fn release_supervision_two_calls_outside_match_is_flagged() {
        let source = r"
            fn spawn_with_runtime() {
                tokio::spawn(async move {
                    loop {
                        match outcome {
                            RetryOutcome::Wrote { .. } => {}
                        }
                        driver.release_supervision(&event.alloc);
                        driver.release_supervision(&event.alloc);
                    }
                });
            }
        ";
        let violations =
            scan_source_release_supervision_placement(source, Path::new("worker/exit_observer.rs"))
                .expect("parses");
        assert_eq!(
            violations.len(),
            1,
            "expected exactly one violation (the 2nd call); got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::ReleaseSupervisionMisplacement);
    }

    /// (c) A call placed INSIDE `match outcome` is flagged, even when it
    /// is the only call in the function — the release-only-on-one-arm
    /// shape.
    #[test]
    fn release_supervision_call_inside_match_is_flagged() {
        let source = r"
            fn spawn_with_runtime() {
                tokio::spawn(async move {
                    loop {
                        match outcome {
                            RetryOutcome::Wrote { .. } => {
                                driver.release_supervision(&event.alloc);
                            }
                            RetryOutcome::Failed { .. } => {}
                            RetryOutcome::NoPriorRow => {}
                        }
                    }
                });
            }
        ";
        let violations =
            scan_source_release_supervision_placement(source, Path::new("worker/exit_observer.rs"))
                .expect("parses");
        assert_eq!(
            violations.len(),
            1,
            "expected exactly one violation (inside match); got {violations:?}"
        );
        assert_eq!(violations[0].kind, BannedKind::ReleaseSupervisionMisplacement);
    }

    /// (d) Exactly one call, sitting outside `match outcome` — the
    /// sanctioned shape — is accepted.
    #[test]
    fn release_supervision_one_call_outside_match_is_accepted() {
        let source = r"
            fn spawn_with_runtime() {
                tokio::spawn(async move {
                    loop {
                        match outcome {
                            RetryOutcome::Wrote { .. } => {}
                            RetryOutcome::Failed { .. } => {}
                            RetryOutcome::NoPriorRow => {}
                        }
                        if let Some(driver) = driver_weak.upgrade() {
                            driver.release_supervision(&event.alloc);
                        }
                    }
                });
            }
        ";
        let violations =
            scan_source_release_supervision_placement(source, Path::new("worker/exit_observer.rs"))
                .expect("parses");
        assert!(
            violations.is_empty(),
            "the sanctioned shape must not be flagged; got {violations:?}"
        );
    }

    // -----------------------------------------------------------------
    // DWD-24 — the retired driver-start grammar guard.
    // -----------------------------------------------------------------

    /// A `StartRejected` variant carrying `reason: String` is rejected.
    #[test]
    fn retired_start_rejected_reason_string_field_is_flagged() {
        let source = r"
            pub enum DriverError {
                StartRejected { driver: DriverType, reason: String },
                NotFound { alloc: AllocationId },
            }
        ";
        let violations =
            scan_source_retired_driver_start_grammar(source, Path::new("traits/driver.rs"))
                .expect("parses");
        assert_eq!(violations.len(), 1, "expected exactly one violation; got {violations:?}");
        assert_eq!(violations[0].kind, BannedKind::RetiredDriverStartGrammar);
    }

    /// A `classify_driver_failure` function is rejected wherever it lives.
    #[test]
    fn retired_classify_driver_failure_fn_is_flagged() {
        let source = r"
            pub(crate) fn classify_driver_failure(
                text: &str,
                _driver: DriverType,
                _command: &str,
            ) -> TransitionReason {
                TransitionReason::DriverInternalError { detail: text.to_owned() }
            }
        ";
        let violations =
            scan_source_retired_driver_start_grammar(source, Path::new("action_shim/mod.rs"))
                .expect("parses");
        assert_eq!(violations.len(), 1, "expected exactly one violation; got {violations:?}");
        assert_eq!(violations[0].kind, BannedKind::RetiredDriverStartGrammar);
    }

    /// A sim adapter's fault-injection script is NOT the retired port
    /// boundary. Caught as a real false positive when the clause first
    /// ran against the workspace: `SimDriver`'s `FailureMode` carries an
    /// injected `reason` string, which is an input, not the
    /// driver-to-shim contract.
    #[test]
    fn sim_fault_injection_reason_field_is_not_flagged() {
        let source = r"
            enum FailureMode {
                StartRejected { reason: String },
            }
        ";
        let violations =
            scan_source_retired_driver_start_grammar(source, Path::new("adapters/driver.rs"))
                .expect("parses");
        assert!(
            violations.is_empty(),
            "an injected sim fault script must not be flagged; got {violations:?}",
        );
    }

    /// The typed shape the amendment mandates is ACCEPTED — without this
    /// the clause could pass by rejecting everything.
    #[test]
    fn typed_start_rejected_failure_envelope_is_accepted() {
        let source = r"
            pub enum DriverError {
                StartRejected { failure: DriverStartFailure },
                NotFound { alloc: AllocationId },
            }

            impl From<&DriverStartFailure> for TransitionReason {
                fn from(failure: &DriverStartFailure) -> Self {
                    match &failure.class {
                        DriverStartClass::Unclassified { .. } => {
                            Self::DriverInternalError { detail: failure.detail.clone() }
                        }
                    }
                }
            }
        ";
        let violations =
            scan_source_retired_driver_start_grammar(source, Path::new("traits/driver.rs"))
                .expect("parses");
        assert!(violations.is_empty(), "the typed shape must not be flagged; got {violations:?}");
    }

    /// The REAL tree is clean — the clause is checked against production
    /// source, not only against synthetic fixtures.
    #[test]
    fn real_workspace_has_no_retired_driver_start_grammar() {
        for relative in [
            "crates/overdrive-core/src/traits/driver.rs",
            "crates/overdrive-control-plane/src/action_shim/mod.rs",
        ] {
            let path = workspace_root().join(relative);
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
            let violations = scan_source_retired_driver_start_grammar(&source, Path::new(relative))
                .expect("parses");
            assert!(violations.is_empty(), "{relative} must be clean; got {violations:?}");
        }
    }

    /// (b) A `MemoryPlan` literal outside overdrive-core is flagged.
    #[test]
    fn memory_plan_literal_outside_overdrive_core_is_flagged() {
        let source = r"
            fn forge_a_plan() -> MemoryPlan {
                MemoryPlan { guest_bytes: 1, cgroup_max_bytes: 1 }
            }
        ";
        let violations = scan_source_memory_plan_literal(
            source,
            Path::new("crates/overdrive-worker/src/rogue.rs"),
        )
        .expect("parses");
        assert_eq!(violations.len(), 1, "expected exactly one violation; got {violations:?}");
        assert_eq!(violations[0].kind, BannedKind::MemoryPlanStructLiteral);
    }

    /// (c) Literals inside `#[cfg(test)]` items are exempt.
    #[test]
    fn memory_plan_literal_in_cfg_test_is_exempt() {
        let source = r"
            #[cfg(test)]
            mod tests {
                fn fixture() -> MemoryPlan {
                    MemoryPlan { guest_bytes: 1, cgroup_max_bytes: 1 }
                }
            }
        ";
        let violations = scan_source_memory_plan_literal(
            source,
            Path::new("crates/overdrive-worker/src/rogue.rs"),
        )
        .expect("parses");
        assert!(violations.is_empty(), "cfg(test) literals are exempt; got {violations:?}");
    }

    /// (d) The path predicate excludes overdrive-core and includes every
    /// other crate.
    #[test]
    fn memory_plan_literal_path_scope_excludes_overdrive_core() {
        assert!(!memory_plan_literal_path_in_scope(Path::new(
            "crates/overdrive-core/src/vm/config.rs"
        )));
        assert!(memory_plan_literal_path_in_scope(Path::new("crates/overdrive-host/src/vmm.rs")));
        assert!(memory_plan_literal_path_in_scope(Path::new(
            "crates/overdrive-worker/src/vm_driver.rs"
        )));
    }
}
