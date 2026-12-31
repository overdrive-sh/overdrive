//! `cargo xtask conformance-lint` — a syntactic gate against hollow
//! `quint-connect` conformance drivers.
//!
//! A conformance driver replays traces generated from a Quint spec against the
//! production owner and compares the driver's `State` with the spec's state
//! after every step (`.claude/rules/testing.md` § "Quint conformance"). A
//! driver is hollow when it compiles and runs green while driving nothing:
//!
//! * an always-false `cfg` (`#![cfg(any())]`, `cfg(not(all()))`, `cfg(false)`)
//!   turns the file into an empty compilation unit, so `cargo check` stays
//!   green over a body that references absent types;
//! * a `switch!` arm, or the driver method it dispatches to, has an empty
//!   body, so the step advances the model and leaves the implementation
//!   untouched;
//! * `State::from_driver` reads a `Sim*` adapter or only the driver's own
//!   bookkeeping, so the comparison checks the model against itself.
//!
//! This module scans every quint-connect driver for those three shapes, and
//! three more that make a conformance target hollow or absent:
//!
//! * a driver pins none of the spec's named runs: it has `#[quint_run]`
//!   randomized traces but no `#[quint_test]`, or a `#[quint_test]` names a run
//!   the spec (and the files it imports) does not declare;
//! * a file references a Quint spec — a string literal naming `specs/quint/`
//!   or a `.qnt` file — without using quint-connect, i.e. checks the
//!   implementation against the spec by some other mechanism;
//! * test or conformance code spawns the `quint` CLI or REPL itself as an
//!   oracle (`Command::new("quint")`, through a `const`, or via a package
//!   runner such as `npx`).
//!
//! The scan covers every Rust file under `crates/*/src/`, `crates/*/bin/`,
//! `crates/*/tests/` and `tests/conformance/`. A file that never mentions quint or `.qnt` is
//! skipped unparsed; a driver is a file that uses quint-connect (a
//! `quint_connect` path or a `#[quint_run]` / `#[quint_test]` attribute).
//! Doc comments do not count as spec references, and neither does the value of
//! the `file` key of a `#[spec(file = "…")]` attribute (the build-time binding
//! of the `SpecEffect` derive; `quint-cli-oracle` has no such exemption). A
//! `#[quint_test]` spec path
//! is resolved against the owning crate's manifest directory, as quint-connect
//! resolves it. The `integration-tests` gate is fine; only always-false `cfg`s
//! are flagged. It is shaped like [`crate::cloexec_lint`]: pure functions over
//! already-read source ([`scan_source`], [`scan_file`]), file access only in
//! [`scan_workspace`] and [`run`]. The scanner is purely syntactic, reads Quint
//! specs with the lexical [`spec_index`], and imports no `overdrive-*` crate. It
//! fails closed: a file or spec it cannot read or parse is an error, never a
//! skipped file.
//!
//! One exemption marker exists, for the case the rule permits: a `Sim*`
//! adapter that is the authentic arbiter of a driven-port fact. Write
//! `// conformance-lint: sim-arbiter-ok <reason>` on the line of the read or
//! the line immediately above it. The marker suppresses `sim-in-projection`
//! on that line only, requires a non-empty reason, and counts the read as an
//! owner-side observation for `projection-without-owner-accessor`.
//!
//! For `projection-without-owner-accessor`, a driver field holds the owner
//! only when its type is a *recognised production type*: a path rooted at an
//! `overdrive_*` crate (not `overdrive_sim` / `overdrive_testing`) or, for a
//! driver in a crate's `src/`, at `crate` / `super`, with no test-support
//! segment (`*test*`, `*fixture*`, `*support*`, `sim`, `quint*`, …), held
//! directly or behind `Arc` / `Box` / `Mutex` and the like. `Option<T>` is
//! always bookkeeping. A struct declared in the driver file is followed
//! through its fields and inherent methods but is never an owner itself.
//! Anything else — a `tokio` runtime, a temp dir, a fixture, a name the file
//! does not import — is bookkeeping.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use color_eyre::eyre::{Result, WrapErr, eyre};
use proc_macro2::{Span, TokenStream, TokenTree};

use crate::quint::spec_index;
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{
    AttrStyle, Attribute, Block, Expr, Fields, FnArg, Ident, ImplItem, ImplItemFn, ItemImpl,
    ItemStruct, ItemUse, LitBool, Meta, Pat, Stmt, Token, Type, UseTree, braced, parenthesized,
};

/// The marker that exempts a justified `Sim*` arbiter read.
pub const SIM_ARBITER_MARKER: &str = "conformance-lint: sim-arbiter-ok";

/// The marker that exempts a file-level `#![cfg(any())]` on a driver written
/// ahead of the owner API it drives.
pub const PENDING_OWNER_API_MARKER: &str = "conformance-lint: pending-owner-api";

/// Why a construct is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConformanceRule {
    /// A `cfg` predicate that can never be true gates the driver out of the
    /// build.
    AlwaysFalseCfg,
    /// A `switch!` arm, or the driver method it dispatches to, does nothing.
    EmptyActionHandler,
    /// `State::from_driver` reads a `Sim*` adapter without the arbiter marker.
    SimInProjection,
    /// `State::from_driver` makes no call on a production owner field.
    ProjectionWithoutOwnerAccessor,
    /// A file references a Quint spec but does not use quint-connect.
    SpecWithoutQuintConnect,
    /// Test or conformance code spawns the `quint` CLI (or its REPL) itself.
    QuintCliOracle,
    /// A quint-connect driver pins none of the spec's named runs.
    NoQuintTest,
    /// A `#[quint_test]` names a run its spec does not declare.
    UnknownQuintRun,
}

impl ConformanceRule {
    /// Kebab-case rule name used in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AlwaysFalseCfg => "always-false-cfg",
            Self::EmptyActionHandler => "empty-action-handler",
            Self::SimInProjection => "sim-in-projection",
            Self::ProjectionWithoutOwnerAccessor => "projection-without-owner-accessor",
            Self::SpecWithoutQuintConnect => "spec-without-quint-connect",
            Self::QuintCliOracle => "quint-cli-oracle",
            Self::NoQuintTest => "no-quint-test",
            Self::UnknownQuintRun => "unknown-quint-run",
        }
    }

    /// The remedy printed with every violation of this rule.
    pub const fn remedy(self) -> &'static str {
        match self {
            Self::AlwaysFalseCfg => {
                "gate the driver on `integration-tests` (in a crate: \
                 `#[cfg(all(test, feature = \"integration-tests\"))]`) and mark an inactive driver \
                 `#[should_panic(expected = \"<its semantic RED>\")]`; only a driver written ahead \
                 of its owner's port may carry `#![cfg(any())]`, with \
                 `// conformance-lint: pending-owner-api <port or accessor and the step that adds \
                 it>` on the line above"
            }
            Self::EmptyActionHandler => {
                "every mapped Quint action must call the production owner through a driving \
                 port; let `switch!` fail on unmapped actions instead of a silent `_ => {}`"
            }
            Self::SimInProjection => {
                "project State from the owner's pinned accessors; a `Sim*` read is allowed only \
                 for the authentic arbiter of a driven-port fact, marked \
                 `// conformance-lint: sim-arbiter-ok <reason>` and paired with a Tier-3 test"
            }
            Self::ProjectionWithoutOwnerAccessor => {
                "State must be read through the accessors the design pins on the production \
                 owner, held directly in a driver field of its production type (an `overdrive_*` \
                 or in-crate type, optionally in `Arc`/`Box`/`Mutex`); never from the driver's \
                 own maps, counters, literals, `Option`s or test fixtures"
            }
            Self::SpecWithoutQuintConnect => {
                "the only conformance mechanism is quint-connect trace replay of a stateful spec; \
                 drive the production owner from a quint-connect driver, and model a stateless \
                 definition as a state machine of the production-reachable transitions"
            }
            Self::QuintCliOracle => {
                "never use the quint CLI or REPL as an oracle; replay the spec's traces with \
                 quint-connect (`#[quint_test]` / `#[quint_run]`) against the production owner"
            }
            Self::NoQuintTest => {
                "pin each of the spec's named runs with `#[quint_test(spec, main, test = \"<run>\")]` \
                 beside the `#[quint_run]` randomized traces; a spec without named runs is a \
                 DESIGN gap"
            }
            Self::UnknownQuintRun => {
                "name a `run` the spec (or a file it imports) declares, with the spec path \
                 relative to the owning crate's manifest directory"
            }
        }
    }
}

/// One rejected construct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceViolation {
    /// The `file` label passed to [`scan_source`].
    pub file: PathBuf,
    /// 1-based line.
    pub line: usize,
    /// 1-based column.
    pub column: usize,
    /// The rule the construct violates.
    pub rule: ConformanceRule,
    /// What was found, in one sentence.
    pub detail: String,
}

/// Scan one already-read conformance driver.
///
/// Parses `source` with `syn`; a parse failure (including an unparseable
/// `switch!` body) is `Err`, distinct from a clean file. Returns violations in
/// source order.
pub fn scan_source(source: &str, file: impl AsRef<Path>) -> Result<Vec<ConformanceViolation>> {
    let file = file.as_ref().to_path_buf();
    let parsed = syn::parse_file(source)
        .wrap_err_with(|| format!("parse Rust source {}", file.display()))?;
    let mut report = Reporter { file, out: Vec::new() };

    // (a) always-false cfg anywhere in the file.
    let mut cfgs = CfgScanner { source, hits: Vec::new() };
    cfgs.visit_file(&parsed);
    for (span, text) in cfgs.hits {
        report.push(
            span,
            ConformanceRule::AlwaysFalseCfg,
            format!("`{text}` can never be true, so the driver compiles to nothing"),
        );
    }

    let mut items = ItemCollector::default();
    items.visit_file(&parsed);
    let scope = TypeScope::new(&report.file, &items.uses, &items.structs);
    let structs: BTreeMap<String, FieldMap> =
        items.structs.iter().map(|item| (item.ident.to_string(), scope.field_map(item))).collect();
    let mut inherent: MethodsByType<'_> = BTreeMap::new();
    for item in items.impls.iter().filter(|item| item.trait_.is_none()) {
        let Some(type_name) = self_type_name(item) else { continue };
        let methods = inherent.entry(type_name).or_default();
        for impl_item in &item.items {
            if let ImplItem::Fn(method) = impl_item {
                methods.insert(method.sig.ident.to_string(), method);
            }
        }
    }

    // (b) empty switch! arms and empty dispatched-to driver methods.
    for item in items.impls.iter().filter(|item| trait_name(item).as_deref() == Some("Driver")) {
        check_driver_impl(item, &inherent, &mut report)?;
    }

    // (c) State::from_driver projection.
    for item in items.impls.iter().filter(|item| trait_name(item).as_deref() == Some("State")) {
        for impl_item in &item.items {
            if let ImplItem::Fn(method) = impl_item
                && method.sig.ident == "from_driver"
            {
                check_projection(method, &structs, &inherent, source, &mut report);
            }
        }
    }

    let mut out = report.out;
    out.sort_by_key(|v| (v.line, v.column, v.rule));
    out.dedup();
    Ok(out)
}

type MethodsByType<'ast> = BTreeMap<String, BTreeMap<String, &'ast ImplItemFn>>;

struct Reporter {
    file: PathBuf,
    out: Vec<ConformanceViolation>,
}

impl Reporter {
    fn push(&mut self, span: Span, rule: ConformanceRule, detail: String) {
        let start = span.start();
        self.out.push(ConformanceViolation {
            file: self.file.clone(),
            line: start.line,
            column: start.column + 1,
            rule,
            detail,
        });
    }
}

fn check_driver_impl(
    item: &ItemImpl,
    inherent: &MethodsByType<'_>,
    report: &mut Reporter,
) -> Result<()> {
    let Some(type_name) = self_type_name(item) else { return Ok(()) };
    let mut switches = SwitchCollector::default();
    switches.visit_item_impl(item);
    let mut dispatched = BTreeSet::new();
    for tokens in switches.bodies {
        let switch: Switch = syn::parse2(tokens).wrap_err_with(|| {
            format!(
                "parse switch! body in `impl Driver for {type_name}` in {}",
                report.file.display()
            )
        })?;
        for case in switch.cases {
            match (&case.action, &case.handler) {
                (Some(action), None) => {
                    dispatched.insert(action.to_string());
                }
                (action, Some(handler)) if is_stub_expr(handler) => {
                    let label = action.as_ref().map_or_else(|| "_".to_owned(), ToString::to_string);
                    report.push(
                        case.span,
                        ConformanceRule::EmptyActionHandler,
                        format!("switch! arm `{label}` has an empty handler"),
                    );
                }
                (_, Some(handler)) => {
                    let mut calls = SelfMethodCalls::default();
                    calls.visit_expr(handler);
                    dispatched.extend(calls.names);
                }
                (None, None) => {}
            }
        }
    }
    let Some(methods) = inherent.get(&type_name) else { return Ok(()) };
    for name in &dispatched {
        if let Some(method) = methods.get(name)
            && is_stub_block(&method.block)
        {
            report.push(
                method.sig.ident.span(),
                ConformanceRule::EmptyActionHandler,
                format!(
                    "action handler `{type_name}::{name}` (dispatched from switch!) has an \
                     empty body"
                ),
            );
        }
    }
    Ok(())
}

fn check_projection(
    method: &ImplItemFn,
    structs: &BTreeMap<String, FieldMap>,
    inherent: &MethodsByType<'_>,
    source: &str,
    report: &mut Reporter,
) {
    let Some((param, driver_type)) = driver_param(method) else { return };
    let mut scan = ProjectionScan {
        structs,
        inherent,
        visited: BTreeSet::new(),
        sim_hits: Vec::new(),
        accessor_found: false,
    };
    scan.scan_block(&method.block, &param, driver_type.as_deref());
    for (span, what) in std::mem::take(&mut scan.sim_hits) {
        if has_arbiter_marker(source, span.start().line) {
            scan.accessor_found = true;
        } else {
            report.push(
                span,
                ConformanceRule::SimInProjection,
                format!("`from_driver` reads `Sim*` state ({what})"),
            );
        }
    }
    if !scan.accessor_found {
        report.push(
            method.sig.ident.span(),
            ConformanceRule::ProjectionWithoutOwnerAccessor,
            "`from_driver` makes no call on a field holding a recognised production type \
             (an `Option`, a test fixture or an unresolved type is not one)"
                .to_owned(),
        );
    }
}

/// Whether `source` uses quint-connect: a `quint_connect` path or `use`, or a
/// `#[quint_run]` / `#[quint_test]` attribute.
///
/// A cheap substring check gates the parse so unrelated files are never
/// parsed; a file that mentions quint but cannot be parsed is `Err`.
pub fn is_quint_driver(source: &str, file: impl AsRef<Path>) -> Result<bool> {
    if !["quint_connect", "quint_run", "quint_test"].iter().any(|needle| source.contains(needle)) {
        return Ok(false);
    }
    let parsed = syn::parse_file(source)
        .wrap_err_with(|| format!("parse Rust source {}", file.as_ref().display()))?;
    let mut detector = QuintDetector::default();
    detector.visit_file(&parsed);
    Ok(detector.found)
}

#[derive(Default)]
struct QuintDetector {
    found: bool,
}

fn use_tree_mentions_quint(tree: &UseTree) -> bool {
    match tree {
        UseTree::Path(path) => path.ident == "quint_connect" || use_tree_mentions_quint(&path.tree),
        UseTree::Name(name) => name.ident == "quint_connect",
        UseTree::Rename(rename) => rename.ident == "quint_connect",
        UseTree::Group(group) => group.items.iter().any(use_tree_mentions_quint),
        UseTree::Glob(_) => false,
    }
}

impl<'ast> Visit<'ast> for QuintDetector {
    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        self.found |= use_tree_mentions_quint(&item.tree);
        syn::visit::visit_item_use(self, item);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.found |= path.segments.iter().any(|segment| segment.ident == "quint_connect");
        syn::visit::visit_path(self, path);
    }

    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        self.found |=
            attr.path().segments.last().is_some_and(|segment| {
                segment.ident == "quint_run" || segment.ident == "quint_test"
            });
        syn::visit::visit_attribute(self, attr);
    }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries =
        fs::read_dir(dir).wrap_err_with(|| format!("read directory {}", dir.display()))?;
    for entry in entries {
        let entry = entry.wrap_err_with(|| format!("read entry in {}", dir.display()))?;
        let path = entry.path();
        let kind = entry.file_type().wrap_err_with(|| format!("stat {}", path.display()))?;
        if kind.is_dir() {
            collect_rs_files(&path, out)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

/// Candidate files under the workspace `root`: `crates/*/src/**/*.rs`,
/// `crates/*/bin/**/*.rs`, `crates/*/tests/**/*.rs` and `tests/conformance/**/*.rs`, sorted.
///
/// Fails closed: a missing `crates` or `tests/conformance` directory is `Err`
/// naming the path.
pub fn candidate_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let crates = root.join("crates");
    let members = fs::read_dir(&crates)
        .wrap_err_with(|| format!("read crates directory {}", crates.display()))?;
    for member in members {
        let member = member.wrap_err_with(|| format!("read entry in {}", crates.display()))?;
        for sub in ["src", "bin", "tests"] {
            let dir = member.path().join(sub);
            if dir.is_dir() {
                collect_rs_files(&dir, &mut files)?;
            }
        }
    }
    collect_rs_files(&conformance_root(root), &mut files)?;
    files.sort();
    Ok(files)
}

/// One `#[quint_test]` attribute: the spec it names, as written (relative to
/// the owning crate's manifest directory), and its run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuintTestRef {
    /// The `spec = "…"` argument.
    pub spec: String,
    /// The `test = "…"` argument: the name of a `run` in the spec.
    pub run: String,
    /// 1-based line of the attribute.
    pub line: usize,
    /// 1-based column of the attribute.
    pub column: usize,
}

/// What [`scan_file`] found in one file.
#[derive(Debug, Default)]
pub struct FileScan {
    /// Violations, in source order.
    pub violations: Vec<ConformanceViolation>,
    /// The file's `#[quint_test]` attributes, for [`scan_workspace`] to
    /// resolve against their specs.
    pub quint_tests: Vec<QuintTestRef>,
}

/// Whether a file can concern Quint at all; every other file is skipped
/// unparsed.
fn mentions_quint(source: &str) -> bool {
    source.contains("quint") || source.contains(".qnt")
}

/// Scan one already-read file for every rule that needs no other file.
///
/// - Any file whose code (not its doc comments) holds a string literal
///   naming a Quint spec — a `specs/quint/` path or a `.qnt` file — must use
///   quint-connect (`spec-without-quint-connect`).
/// - No file may spawn the `quint` CLI: `Command::new` with the quint program,
///   directly or through a `const`, or a package runner (`npx`, `deno`, …)
///   given a `quint` argument (`quint-cli-oracle`).
/// - A quint-connect driver gets every [`scan_source`] rule, and must carry at
///   least one `#[quint_test]` (`no-quint-test`).
///
/// A file that mentions quint but cannot be parsed is `Err`.
pub fn scan_file(source: &str, file: impl AsRef<Path>) -> Result<FileScan> {
    let file = file.as_ref().to_path_buf();
    if !mentions_quint(source) {
        return Ok(FileScan::default());
    }
    let parsed = syn::parse_file(source)
        .wrap_err_with(|| format!("parse Rust source {}", file.display()))?;
    let tokens: TokenStream =
        source.parse().map_err(|e| eyre!("lex Rust source {}: {e}", file.display()))?;
    let mut report = Reporter { file: file.clone(), out: Vec::new() };
    let driver = is_quint_driver(source, &file)?;

    let exempt = is_dst_binary_file(&file);

    if !driver
        && !exempt
        && let Some((span, text)) = first_spec_literal(tokens)
    {
        report.push(
            span,
            ConformanceRule::SpecWithoutQuintConnect,
            format!("references the Quint spec {text} but does not use quint-connect"),
        );
    }

    let mut consts = StrConsts::default();
    consts.visit_file(&parsed);
    let mut spawns = QuintSpawns { consts: &consts.values, hits: Vec::new() };
    if !exempt {
        spawns.visit_file(&parsed);
    }
    for (span, what) in spawns.hits {
        report.push(span, ConformanceRule::QuintCliOracle, what);
    }

    let mut quint_tests = Vec::new();
    if driver {
        let mut attrs = QuintAttrs::default();
        attrs.visit_file(&parsed);
        if attrs.tests.is_empty() {
            let (line, column) = attrs.first_run.map_or((1, 1), |span| {
                let start = span.start();
                (start.line, start.column + 1)
            });
            report.out.push(ConformanceViolation {
                file: file.clone(),
                line,
                column,
                rule: ConformanceRule::NoQuintTest,
                detail: "the driver has no `#[quint_test]`: none of the spec's named runs is \
                         replayed"
                    .to_owned(),
            });
        }
        quint_tests = attrs.tests;
        report.out.append(&mut scan_source(source, &file)?);
    }

    let mut violations = report.out;
    violations.sort_by_key(|v| (v.line, v.column, v.rule));
    violations.dedup();
    Ok(FileScan { violations, quint_tests })
}

/// Whether `file` belongs to the `dst` binary target of `overdrive-sim`: its
/// entry point and binary-only modules under `crates/overdrive-sim/bin/dst/`.
///
/// That runtime tool validates DST traces by spawning `quint test` over runs it
/// generates, which `.claude/rules/testing.md` § "Quint conformance" permits for
/// the binary target's own modules only. Library modules, tests and every other
/// crate stay subject to `quint-cli-oracle` and `spec-without-quint-connect`.
fn is_dst_binary_file(file: &Path) -> bool {
    let parts: Vec<_> = file.components().map(std::path::Component::as_os_str).collect();
    parts
        .windows(5)
        .any(|w| w[0] == "crates" && w[1] == "overdrive-sim" && w[2] == "bin" && w[3] == "dst")
        && file.extension().is_some_and(|ext| ext == "rs")
}

/// The first string literal in `tokens` that names a Quint spec, skipping
/// doc attributes (`///` and `//!` comments lex as `#[doc = "…"]`) and the
/// `file` literal of a `#[spec(file = "…")]` attribute (see
/// [`spec_attribute_arguments`]).
fn first_spec_literal(tokens: TokenStream) -> Option<(Span, String)> {
    let mut iter = tokens.into_iter().peekable();
    while let Some(tree) = iter.next() {
        match tree {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                let mut look = iter.clone();
                if matches!(look.peek(), Some(TokenTree::Punct(bang)) if bang.as_char() == '!') {
                    look.next();
                }
                if let Some(TokenTree::Group(g)) = look.next()
                    && g.delimiter() == proc_macro2::Delimiter::Bracket
                {
                    if matches!(g.stream().into_iter().next(), Some(TokenTree::Ident(i)) if i == "doc")
                    {
                        iter = look;
                    } else if let Some(arguments) = spec_attribute_arguments(&g) {
                        iter = look;
                        if let Some(hit) = first_unbound_spec_literal(arguments) {
                            return Some(hit);
                        }
                    }
                }
            }
            TokenTree::Group(g) => {
                if let Some(hit) = first_spec_literal(g.stream()) {
                    return Some(hit);
                }
            }
            TokenTree::Literal(lit) => {
                let text = lit.to_string();
                if names_spec(&text) {
                    return Some((lit.span(), text));
                }
            }
            TokenTree::Ident(_) | TokenTree::Punct(_) => {}
        }
    }
    None
}

/// The arguments of `#[spec(...)]` when `attribute` (the bracket group of an
/// outer or inner attribute) is exactly that: the derive helper attribute of
/// `SpecEffect`, whose `file` key binds a `.qnt` file at build time.
fn spec_attribute_arguments(attribute: &proc_macro2::Group) -> Option<TokenStream> {
    let mut parts = attribute.stream().into_iter();
    let (Some(TokenTree::Ident(name)), Some(TokenTree::Group(arguments)), None) =
        (parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    (name == "spec" && arguments.delimiter() == proc_macro2::Delimiter::Parenthesis)
        .then(|| arguments.stream())
}

/// The first literal in the arguments of a `#[spec(...)]` that names a Quint
/// spec, except the value of its own top-level `file = "…"` key: that literal
/// is the input of a build-time derive, not a way to evaluate the spec. The
/// `file` binding is an exemption from `spec-without-quint-connect` only;
/// `quint-cli-oracle` is unaffected.
fn first_unbound_spec_literal(arguments: TokenStream) -> Option<(Span, String)> {
    let trees: Vec<TokenTree> = arguments.into_iter().collect();
    for (at, tree) in trees.iter().enumerate() {
        let hit = match tree {
            TokenTree::Group(group) => first_spec_literal(group.stream()),
            TokenTree::Literal(literal) => {
                let text = literal.to_string();
                let is_file_value = at >= 2
                    && matches!(&trees[at - 1], TokenTree::Punct(p) if p.as_char() == '=')
                    && matches!(&trees[at - 2], TokenTree::Ident(key) if key == "file")
                    && (at == 2
                        || matches!(&trees[at - 3], TokenTree::Punct(p) if p.as_char() == ','));
                (names_spec(&text) && !is_file_value).then(|| (literal.span(), text))
            }
            TokenTree::Ident(_) | TokenTree::Punct(_) => None,
        };
        if hit.is_some() {
            return hit;
        }
    }
    None
}

/// Whether a literal's source text names a Quint spec: a `specs/quint/` path
/// or a `.qnt` file.
fn names_spec(text: &str) -> bool {
    text.contains("specs/quint/")
        || text.match_indices(".qnt").any(|(at, _)| {
            !text[at + 4..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
}

/// `const` / `static` string items of a file, by name.
#[derive(Default)]
struct StrConsts {
    values: BTreeMap<String, String>,
}

fn str_lit(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value()),
        Expr::Reference(r) => str_lit(&r.expr),
        Expr::Group(g) => str_lit(&g.expr),
        Expr::Paren(p) => str_lit(&p.expr),
        _ => None,
    }
}

impl<'ast> Visit<'ast> for StrConsts {
    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        if let Some(v) = str_lit(&item.expr) {
            self.values.insert(item.ident.to_string(), v);
        }
        syn::visit::visit_item_const(self, item);
    }

    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        if let Some(v) = str_lit(&item.expr) {
            self.values.insert(item.ident.to_string(), v);
        }
        syn::visit::visit_item_static(self, item);
    }
}

/// Package runners that can launch the Quint CLI from its npm package.
const PACKAGE_RUNNERS: [&str; 8] = ["npx", "bunx", "pnpx", "npm", "pnpm", "yarn", "deno", "node"];

/// Whether `program` (as passed to `Command::new`) is the quint CLI.
fn is_quint_program(program: &str) -> bool {
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let base = base.strip_suffix(".cmd").or_else(|| base.strip_suffix(".exe")).unwrap_or(base);
    base == "quint"
}

fn is_quint_package_arg(arg: &str) -> bool {
    arg == "quint" || arg.starts_with("@informalsystems/quint")
}

/// Calls that spawn the quint CLI.
struct QuintSpawns<'c> {
    consts: &'c BTreeMap<String, String>,
    hits: Vec<(Span, String)>,
}

impl QuintSpawns<'_> {
    /// The program a `Command::new(<program>)` call names, if it is one.
    fn command_program(&self, expr: &Expr) -> Option<String> {
        let Expr::Call(call) = expr else { return None };
        let Expr::Path(func) = &*call.func else { return None };
        let segments: Vec<String> =
            func.path.segments.iter().map(|segment| segment.ident.to_string()).collect();
        if !segments.ends_with(&["Command".to_owned(), "new".to_owned()]) {
            return None;
        }
        let arg = call.args.first()?;
        str_lit(arg).or_else(|| match arg {
            Expr::Path(path) => {
                path.path.get_ident().and_then(|ident| self.consts.get(&ident.to_string()).cloned())
            }
            _ => None,
        })
    }

    fn arg_values(expr: &Expr) -> Vec<String> {
        match expr {
            Expr::Array(array) => array.elems.iter().filter_map(str_lit).collect(),
            Expr::Reference(r) => Self::arg_values(&r.expr),
            Expr::Macro(m) if m.mac.path.is_ident("vec") => m
                .mac
                .parse_body_with(syn::punctuated::Punctuated::<Expr, Token![,]>::parse_terminated)
                .map(|elems| elems.iter().filter_map(str_lit).collect())
                .unwrap_or_default(),
            other => str_lit(other).into_iter().collect(),
        }
    }
}

impl<'ast> Visit<'ast> for QuintSpawns<'_> {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let expr = Expr::Call(call.clone());
        if let Some(program) = self.command_program(&expr)
            && is_quint_program(&program)
        {
            self.hits.push((
                call.span(),
                format!("spawns the quint CLI (`Command::new(\"{program}\")`) as an oracle"),
            ));
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "arg" || call.method == "args" {
            let mut root = &*call.receiver;
            while let Expr::MethodCall(inner) = root {
                root = &inner.receiver;
            }
            if let Some(runner) = self.command_program(root)
                && PACKAGE_RUNNERS.contains(&runner.rsplit('/').next().unwrap_or(&runner))
                && let Some(arg) =
                    call.args.iter().flat_map(Self::arg_values).find(|a| is_quint_package_arg(a))
            {
                self.hits.push((
                    call.span(),
                    format!("spawns the quint CLI through `{runner} {arg}` as an oracle"),
                ));
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

/// The quint-connect test attributes of a driver.
#[derive(Default)]
struct QuintAttrs {
    tests: Vec<QuintTestRef>,
    first_run: Option<Span>,
}

impl<'ast> Visit<'ast> for QuintAttrs {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        let last = attr.path().segments.last().map(|segment| segment.ident.to_string());
        match last.as_deref() {
            Some("quint_run") => {
                self.first_run.get_or_insert_with(|| attr.span());
            }
            Some("quint_test") => {
                let (mut spec, mut run) = (None, None);
                // A malformed attribute fails to compile; only read what parses.
                let _ = attr.parse_nested_meta(|meta| {
                    let value = meta.value()?;
                    if meta.path.is_ident("spec") {
                        spec = Some(value.parse::<syn::LitStr>()?.value());
                    } else if meta.path.is_ident("test") {
                        run = Some(value.parse::<syn::LitStr>()?.value());
                    } else {
                        value.parse::<Expr>()?;
                    }
                    Ok(())
                });
                let start = attr.span().start();
                if let (Some(spec), Some(run)) = (spec, run) {
                    self.tests.push(QuintTestRef {
                        spec,
                        run,
                        line: start.line,
                        column: start.column + 1,
                    });
                }
            }
            _ => {}
        }
        syn::visit::visit_attribute(self, attr);
    }
}

/// The directory of the crate that owns `file`: its nearest ancestor holding
/// a `Cargo.toml`, below `root`. quint-connect resolves a spec path against
/// it (the test's working directory).
fn crate_dir(root: &Path, file: &Path) -> PathBuf {
    file.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| dir.join("Cargo.toml").is_file())
        .unwrap_or(root)
        .to_path_buf()
}

/// Every run declared by `spec` or a file it imports (transitively). An
/// unreadable or unindexable spec is `Err`.
fn reachable_runs(spec: &Path) -> Result<BTreeSet<String>> {
    let mut runs = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut todo = vec![spec.to_path_buf()];
    while let Some(next) = todo.pop() {
        if !seen.insert(next.clone()) {
            continue;
        }
        let body = fs::read_to_string(&next)
            .wrap_err_with(|| format!("read Quint spec {}", next.display()))?;
        let idx = spec_index::index(&body)
            .map_err(|e| eyre!("index Quint spec {}: {e}", next.display()))?;
        runs.extend(idx.run_names().map(str::to_owned));
        let dir = next.parent().unwrap_or_else(|| Path::new("."));
        for import in &idx.imports {
            let mut path = dir.join(import);
            if path.extension().is_none_or(|ext| ext != "qnt") {
                path.set_extension("qnt");
            }
            if path.is_file() {
                todo.push(path);
            }
        }
    }
    Ok(runs)
}

/// The `unknown-quint-run` violation of one `#[quint_test]`, if any.
fn check_quint_test(
    root: &Path,
    file: &Path,
    r: &QuintTestRef,
) -> Result<Option<ConformanceViolation>> {
    let base = crate_dir(root, file);
    let spec = base.join(&r.spec);
    let detail = if spec.is_file() {
        let runs = reachable_runs(&spec)?;
        if runs.contains(&r.run) {
            return Ok(None);
        }
        let declared = if runs.is_empty() {
            "none".to_owned()
        } else {
            runs.iter().map(|run| format!("`{run}`")).collect::<Vec<_>>().join(", ")
        };
        format!(
            "`#[quint_test]` names run `{}`, which {} and the files it imports do not declare \
             (declared: {declared})",
            r.run, r.spec
        )
    } else {
        format!(
            "`#[quint_test]` names the spec {}, which does not exist (resolved against {})",
            r.spec,
            base.display()
        )
    };
    Ok(Some(ConformanceViolation {
        file: file.to_path_buf(),
        line: r.line,
        column: r.column,
        rule: ConformanceRule::UnknownQuintRun,
        detail,
    }))
}

/// Scan every candidate file in the workspace rooted at `root`: the
/// [`scan_file`] rules, then each `#[quint_test]` against its spec.
///
/// Fails closed: an unreadable file, a quint-mentioning file that cannot be
/// parsed, or a spec a `#[quint_test]` names that cannot be read or indexed,
/// is `Err` naming the path.
pub fn scan_workspace(root: &Path) -> Result<Vec<ConformanceViolation>> {
    let mut violations = Vec::new();
    for path in candidate_files(root)? {
        let source = fs::read_to_string(&path)
            .wrap_err_with(|| format!("read candidate file {}", path.display()))?;
        let scan = scan_file(&source, &path)?;
        violations.extend(scan.violations);
        for r in &scan.quint_tests {
            violations.extend(check_quint_test(root, &path, r)?);
        }
    }
    Ok(violations)
}

/// The `unknown-quint-run` violations of every `#[quint_test]` in the
/// workspace rooted at `root` whose spec lies under one of `subsystems`.
///
/// `cargo xtask quint typecheck` and `check` call this so that a spec edit
/// renaming or deleting a run a live driver pins fails on the command that
/// checks the spec, not only on the next `conformance-lint` run. Paths are
/// compared after lexical normalisation, so a spec named through `../..`
/// matches its subsystem directory, and a `#[quint_test]` whose spec file is
/// missing is reported when its normalised path lies under a subsystem.
///
/// Fails closed exactly as [`scan_workspace`] does.
pub fn unknown_runs_under(
    root: &Path,
    subsystems: &[PathBuf],
) -> Result<Vec<ConformanceViolation>> {
    let dirs: Vec<PathBuf> = subsystems.iter().map(|d| normalize(d)).collect();
    let mut violations = Vec::new();
    for path in candidate_files(root)? {
        let source = fs::read_to_string(&path)
            .wrap_err_with(|| format!("read candidate file {}", path.display()))?;
        if !mentions_quint(&source) {
            continue;
        }
        for r in &scan_file(&source, &path)?.quint_tests {
            let spec = normalize(&crate_dir(root, &path).join(&r.spec));
            if dirs.iter().any(|dir| spec.starts_with(dir)) {
                violations.extend(check_quint_test(root, &path, r)?);
            }
        }
    }
    Ok(violations)
}

/// `path` with `.` components dropped and each `..` folded into its parent,
/// without touching the filesystem.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The root of the root-level, multi-owner conformance package under `root`.
pub fn conformance_root(root: &Path) -> PathBuf {
    root.join("tests").join("conformance")
}

/// The workspace root for the root manifest at `manifest_path`.
pub fn workspace_root(manifest_path: &Path) -> PathBuf {
    manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

/// Render one violation as the line [`run`] writes to stderr.
pub fn render_violation(v: &ConformanceViolation) -> String {
    format!(
        "{}:{}:{}: conformance-lint [{}]: {}\n    fix: {} (.claude/rules/testing.md § \"Quint conformance\")",
        v.file.display(),
        v.line,
        v.column,
        v.rule.as_str(),
        v.detail,
        v.rule.remedy(),
    )
}

/// Entry point for `cargo xtask conformance-lint`: writes each
/// [`render_violation`] block to stderr and returns `Err` when any violation
/// exists.
pub fn run(manifest_path: &Path) -> Result<()> {
    let violations = scan_workspace(&workspace_root(manifest_path))?;
    for violation in &violations {
        eprintln!("{}", render_violation(violation));
    }
    if violations.is_empty() {
        Ok(())
    } else {
        Err(eyre!("conformance-driver gate found {} violation(s)", violations.len()))
    }
}

// ---------------------------------------------------------------------------
// (a) cfg evaluation
// ---------------------------------------------------------------------------

struct CfgScanner<'src> {
    source: &'src str,
    hits: Vec<(Span, String)>,
}

impl CfgScanner<'_> {
    /// A file-level `#![cfg(any())]` whose directly preceding line carries
    /// the `pending-owner-api` marker with a non-empty reason.
    fn is_marked_pending_gate(&self, attr: &Attribute, list_tokens: &TokenStream) -> bool {
        let is_empty_any = list_tokens.to_string().replace(' ', "") == "any()";
        let line = attr.span().start().line;
        matches!(attr.style, AttrStyle::Inner(_))
            && is_empty_any
            && line > 1
            && self
                .source
                .lines()
                .nth(line - 2)
                .is_some_and(|text| has_reasoned_marker(text, PENDING_OWNER_API_MARKER))
    }
}

impl<'ast> Visit<'ast> for CfgScanner<'_> {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if attr.path().is_ident("cfg")
            && let Meta::List(list) = &attr.meta
            && eval_cfg(&list.tokens) == Some(false)
            && !self.is_marked_pending_gate(attr, &list.tokens)
        {
            let text = format!("cfg({})", list.tokens).replace(" (", "(").replace("( ", "(");
            self.hits.push((attr.span(), text));
        }
        syn::visit::visit_attribute(self, attr);
    }
}

/// Statically evaluate a `cfg` predicate. `None` means "depends on the build"
/// (a feature, target, or other configuration name).
fn eval_cfg(tokens: &TokenStream) -> Option<bool> {
    if let Ok(lit) = syn::parse2::<LitBool>(tokens.clone()) {
        return Some(lit.value);
    }
    let Ok(Meta::List(list)) = syn::parse2::<Meta>(tokens.clone()) else { return None };
    let args: Vec<Option<bool>> = split_top_level(&list.tokens).iter().map(eval_cfg).collect();
    let name = list.path.get_ident()?.to_string();
    match name.as_str() {
        "any" if args.contains(&Some(true)) => Some(true),
        "any" if args.iter().all(|a| *a == Some(false)) => Some(false),
        "all" if args.contains(&Some(false)) => Some(false),
        "all" if args.iter().all(|a| *a == Some(true)) => Some(true),
        "not" if args.len() == 1 => args[0].map(|value| !value),
        _ => None,
    }
}

fn split_top_level(tokens: &TokenStream) -> Vec<TokenStream> {
    let mut parts = Vec::new();
    let mut current = TokenStream::new();
    for tree in tokens.clone() {
        if matches!(&tree, TokenTree::Punct(p) if p.as_char() == ',') {
            parts.push(std::mem::take(&mut current));
        } else {
            current.extend([tree]);
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

// ---------------------------------------------------------------------------
// item collection helpers
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ItemCollector<'ast> {
    impls: Vec<&'ast ItemImpl>,
    structs: Vec<&'ast ItemStruct>,
    uses: Vec<&'ast ItemUse>,
}

impl<'ast> Visit<'ast> for ItemCollector<'ast> {
    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        self.impls.push(item);
        syn::visit::visit_item_impl(self, item);
    }

    fn visit_item_struct(&mut self, item: &'ast ItemStruct) {
        self.structs.push(item);
        syn::visit::visit_item_struct(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        self.uses.push(item);
    }
}

fn last_ident_of_type(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
        Type::Reference(reference) => last_ident_of_type(&reference.elem),
        Type::Paren(paren) => last_ident_of_type(&paren.elem),
        _ => None,
    }
}

fn self_type_name(item: &ItemImpl) -> Option<String> {
    last_ident_of_type(&item.self_ty)
}

fn trait_name(item: &ItemImpl) -> Option<String> {
    item.trait_
        .as_ref()
        .and_then(|(_, path, _)| path.segments.last())
        .map(|segment| segment.ident.to_string())
}

/// How a driver field is classified for the projection rule.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FieldKind {
    /// The type names a `Sim*` adapter.
    Sim,
    /// Driver bookkeeping: a std collection, primitive, `Option` of anything,
    /// or any type that is not a recognised production type (test fixtures,
    /// `tokio` runtimes, temp dirs, …).
    Bookkeeping,
    /// A recognised production type, held directly or behind a sharing/locking
    /// wrapper (`Arc`, `Box`, `Mutex`, …).
    Owner,
    /// A struct declared in the scanned file. It is not a production type
    /// itself; a projection reaches the owner through its fields or methods.
    Local(String),
}

type FieldMap = BTreeMap<String, FieldKind>;

/// Std types that are always driver bookkeeping.
const BOOKKEEPING: &[&str] = &[
    "BTreeMap", "BTreeSet", "HashMap", "HashSet", "Vec", "VecDeque", "String", "Option", "bool",
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "char",
];

/// Wrappers that share, box or lock a value: classified by what they wrap.
const WRAPPERS: &[&str] = &["Arc", "Rc", "Box", "Mutex", "RwLock", "RefCell", "Cell"];

/// Path segments that mark a module as test support rather than production:
/// a type imported through one of these is a fixture, not the owner.
fn is_test_support_segment(segment: &str) -> bool {
    segment == "sim"
        || segment.starts_with("sim_")
        || segment.starts_with("quint")
        || ["test", "fixture", "support", "mock", "fake"]
            .iter()
            .any(|marker| segment.contains(marker))
}

/// Where the type names a driver file uses come from.
///
/// A field counts as the production owner only when its type is a
/// *recognised production type*: imported (or written) through a path rooted
/// at an `overdrive_*` crate other than `overdrive_sim` / `overdrive_testing`,
/// or — for a driver in a crate's `src/` — at `crate` / `super`, with no
/// test-support segment on the way. An unqualified name that is not imported
/// by name counts only when the file glob-imports nothing but production
/// paths. Everything else (`tokio::runtime::Runtime`, `tempfile::TempDir`,
/// a fixture from `…::test_support`, an unresolved name) is bookkeeping.
struct TypeScope {
    /// Unqualified name → the path it was imported from.
    imports: BTreeMap<String, Vec<String>>,
    production_glob: bool,
    foreign_glob: bool,
    /// The scanned file is in a crate's `src/`, where `crate`/`super` are
    /// the production crate (not a test crate).
    in_crate_src: bool,
    /// Structs declared in the scanned file.
    locals: BTreeSet<String>,
}

impl TypeScope {
    fn new(file: &Path, uses: &[&ItemUse], structs: &[&ItemStruct]) -> Self {
        let in_crate_src =
            file.components().any(|c| c.as_os_str() == "src" || c.as_os_str() == "bin")
                && !file.components().any(|c| c.as_os_str() == "tests");
        let mut scope = Self {
            imports: BTreeMap::new(),
            production_glob: false,
            foreign_glob: false,
            in_crate_src,
            locals: structs.iter().map(|item| item.ident.to_string()).collect(),
        };
        for item in uses {
            scope.walk(&item.tree, &mut Vec::new());
        }
        scope
    }

    fn walk(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.walk(&path.tree, prefix);
                prefix.pop();
            }
            UseTree::Name(name) => {
                let ident = name.ident.to_string();
                if ident == "self" {
                    if let Some(last) = prefix.last() {
                        self.imports.insert(last.clone(), prefix.clone());
                    }
                } else {
                    let mut full = prefix.clone();
                    full.push(ident.clone());
                    self.imports.insert(ident, full);
                }
            }
            UseTree::Rename(rename) => {
                let alias = rename.rename.to_string();
                if alias != "_" {
                    let mut full = prefix.clone();
                    if rename.ident != "self" {
                        full.push(rename.ident.to_string());
                    }
                    self.imports.insert(alias, full);
                }
            }
            UseTree::Glob(_) => {
                if self.is_production_path(prefix) {
                    self.production_glob = true;
                } else {
                    self.foreign_glob = true;
                }
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.walk(item, prefix);
                }
            }
        }
    }

    fn is_production_path(&self, segments: &[String]) -> bool {
        let Some(root) = segments.first() else { return false };
        let root_ok = (root.starts_with("overdrive_")
            && root != "overdrive_sim"
            && root != "overdrive_testing")
            || (self.in_crate_src && (root == "crate" || root == "super"));
        root_ok && !segments.iter().any(|segment| is_test_support_segment(segment))
    }

    fn classify(&self, ty: &Type) -> FieldKind {
        if names_sim(ty) {
            return FieldKind::Sim;
        }
        match ty {
            Type::Reference(reference) => self.classify(&reference.elem),
            Type::Paren(paren) => self.classify(&paren.elem),
            Type::Path(path) => {
                let Some(last) = path.path.segments.last() else {
                    return FieldKind::Bookkeeping;
                };
                let name = last.ident.to_string();
                if name == "Option" || BOOKKEEPING.contains(&name.as_str()) {
                    // `Option<T>` is always bookkeeping: an owner held in one
                    // may be absent, so the projection could read nothing.
                    return FieldKind::Bookkeeping;
                }
                if WRAPPERS.contains(&name.as_str()) {
                    return match &last.arguments {
                        syn::PathArguments::AngleBracketed(args) => match args.args.first() {
                            Some(syn::GenericArgument::Type(inner)) => self.classify(inner),
                            _ => FieldKind::Bookkeeping,
                        },
                        _ => FieldKind::Bookkeeping,
                    };
                }
                let segments: Vec<String> =
                    path.path.segments.iter().map(|s| s.ident.to_string()).collect();
                let production = if segments.len() > 1 {
                    self.is_production_path(&segments)
                } else if self.locals.contains(&name) {
                    return FieldKind::Local(name);
                } else if let Some(full) = self.imports.get(&name) {
                    self.is_production_path(full)
                } else {
                    self.production_glob && !self.foreign_glob
                };
                if production { FieldKind::Owner } else { FieldKind::Bookkeeping }
            }
            _ => FieldKind::Bookkeeping,
        }
    }

    fn field_map(&self, item: &ItemStruct) -> FieldMap {
        let Fields::Named(named) = &item.fields else { return FieldMap::new() };
        named
            .named
            .iter()
            .filter_map(|field| {
                field.ident.as_ref().map(|ident| (ident.to_string(), self.classify(&field.ty)))
            })
            .collect()
    }
}

fn is_sim_ident(ident: &Ident) -> bool {
    let name = ident.to_string();
    name.strip_prefix("Sim").and_then(|rest| rest.chars().next()).is_some_and(char::is_uppercase)
}

fn names_sim(ty: &Type) -> bool {
    #[derive(Default)]
    struct SimFinder {
        found: bool,
    }
    impl<'ast> Visit<'ast> for SimFinder {
        fn visit_ident(&mut self, ident: &'ast Ident) {
            self.found |= is_sim_ident(ident);
        }
    }
    let mut finder = SimFinder::default();
    finder.visit_type(ty);
    finder.found
}

// ---------------------------------------------------------------------------
// (b) switch! parsing and stub detection
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SwitchCollector {
    bodies: Vec<TokenStream>,
}

impl<'ast> Visit<'ast> for SwitchCollector {
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac.path.segments.last().is_some_and(|segment| segment.ident == "switch") {
            self.bodies.push(mac.tokens.clone());
        }
        syn::visit::visit_macro(self, mac);
    }
}

/// Mirror of `quint_connect::switch!`'s grammar: `step { case, … }` where a
/// case is `_ => expr` or `Action[(picks)] [=> expr]`.
struct Switch {
    cases: Vec<Case>,
}

struct Case {
    span: Span,
    action: Option<Ident>,
    handler: Option<Expr>,
}

impl Parse for Switch {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let _step: Ident = input.parse()?;
        let body;
        braced!(body in input);
        let mut cases = Vec::new();
        while !body.is_empty() {
            let case: Case = body.parse()?;
            let is_block = matches!(case.handler, Some(Expr::Block(_)));
            cases.push(case);
            if !body.is_empty() {
                if is_block {
                    let _ = body.parse::<Option<Token![,]>>()?;
                } else {
                    body.parse::<Token![,]>()?;
                }
            }
        }
        Ok(Self { cases })
    }
}

impl Parse for Case {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let (span, action) = if input.peek(Token![_]) {
            let underscore: Token![_] = input.parse()?;
            (underscore.span, None)
        } else {
            let action: Ident = input.parse()?;
            if input.peek(syn::token::Paren) {
                let picks;
                parenthesized!(picks in input);
                let _: TokenStream = picks.parse()?;
            }
            (action.span(), Some(action))
        };
        let handler = if input.peek(Token![=>]) {
            input.parse::<Token![=>]>()?;
            Some(input.parse()?)
        } else {
            None
        };
        Ok(Self { span, action, handler })
    }
}

fn is_stub_block(block: &Block) -> bool {
    match block.stmts.as_slice() {
        [] => true,
        [Stmt::Expr(expr, _)] => is_stub_expr(expr),
        [Stmt::Macro(mac)] => is_stub_macro(&mac.mac),
        _ => false,
    }
}

fn is_stub_macro(mac: &syn::Macro) -> bool {
    mac.path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "todo" || segment.ident == "unimplemented")
}

fn is_stub_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Block(block) => is_stub_block(&block.block),
        Expr::Tuple(tuple) => tuple.elems.is_empty(),
        Expr::Paren(paren) => is_stub_expr(&paren.expr),
        Expr::Macro(mac) => is_stub_macro(&mac.mac),
        Expr::Call(call) => {
            matches!(&*call.func, Expr::Path(path) if path.path.is_ident("Ok"))
                && call.args.len() == 1
                && call.args.first().is_some_and(is_stub_expr)
        }
        _ => false,
    }
}

#[derive(Default)]
struct SelfMethodCalls {
    names: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for SelfMethodCalls {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if matches!(&*call.receiver, Expr::Path(path) if path.path.is_ident("self")) {
            self.names.insert(call.method.to_string());
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

// ---------------------------------------------------------------------------
// (c) from_driver projection
// ---------------------------------------------------------------------------

/// The `from_driver` parameter name and the driver's type name, if resolvable.
fn driver_param(method: &ImplItemFn) -> Option<(String, Option<String>)> {
    let FnArg::Typed(arg) = method.sig.inputs.first()? else { return None };
    let Pat::Ident(ident) = &*arg.pat else { return None };
    Some((ident.ident.to_string(), last_ident_of_type(&arg.ty)))
}

/// `root.f1.f2…` → `(root, [f1, f2, …])`, peeling `&`, `*` and parentheses.
fn field_chain(expr: &Expr) -> Option<(String, Vec<String>)> {
    match expr {
        Expr::Path(path) => path.path.get_ident().map(|ident| (ident.to_string(), Vec::new())),
        Expr::Field(field) => {
            let (root, mut chain) = field_chain(&field.base)?;
            if let syn::Member::Named(name) = &field.member {
                chain.push(name.to_string());
            } else {
                chain.push(String::new());
            }
            Some((root, chain))
        }
        Expr::Reference(reference) => field_chain(&reference.expr),
        Expr::Paren(paren) => field_chain(&paren.expr),
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) => field_chain(&unary.expr),
        _ => None,
    }
}

struct ProjectionScan<'a, 'ast> {
    structs: &'a BTreeMap<String, FieldMap>,
    inherent: &'a MethodsByType<'ast>,
    visited: BTreeSet<(String, String)>,
    sim_hits: Vec<(Span, String)>,
    accessor_found: bool,
}

impl ProjectionScan<'_, '_> {
    fn scan_block(&mut self, block: &Block, root: &str, type_name: Option<&str>) {
        let mut visitor = ProjectionVisitor {
            scan: self,
            root: root.to_owned(),
            type_name: type_name.map(str::to_owned),
        };
        visitor.visit_block(block);
    }

    /// Follow an inherent method of a type declared in the file (once).
    fn follow_method(&mut self, type_name: &str, method: &str) {
        let Some(found) = self.inherent.get(type_name).and_then(|m| m.get(method)).copied() else {
            return;
        };
        if self.visited.insert((type_name.to_owned(), method.to_owned())) {
            self.scan_block(&found.block, "self", Some(type_name));
        }
    }

    /// The kind of `field` on `type_name`; an unknown type or field is not an
    /// owner.
    fn kind(&self, type_name: Option<&str>, field: &str) -> FieldKind {
        type_name
            .and_then(|name| self.structs.get(name))
            .and_then(|fields| fields.get(field))
            .cloned()
            .unwrap_or(FieldKind::Bookkeeping)
    }
}

/// Where a driver-rooted field chain ends.
enum ChainEnd {
    /// Not a chain rooted at the projection root.
    NotChain,
    /// Fully classified.
    Done,
    /// Ends at a value of a struct declared in the file.
    Local(String),
}

struct ProjectionVisitor<'s, 'a, 'ast> {
    scan: &'s mut ProjectionScan<'a, 'ast>,
    root: String,
    type_name: Option<String>,
}

impl ProjectionVisitor<'_, '_, '_> {
    /// Classify a field chain rooted at the projection root, descending
    /// through structs declared in the file.
    fn classify_chain(&mut self, expr: &Expr, via_call: bool) -> ChainEnd {
        let Some((root, chain)) = field_chain(expr) else { return ChainEnd::NotChain };
        if root != self.root {
            return ChainEnd::NotChain;
        }
        let mut type_name = self.type_name.clone();
        for (index, field) in chain.iter().enumerate() {
            match self.scan.kind(type_name.as_deref(), field) {
                FieldKind::Sim => {
                    self.scan.sim_hits.push((expr.span(), format!("field `{field}`")));
                    return ChainEnd::Done;
                }
                FieldKind::Owner => {
                    if via_call {
                        self.scan.accessor_found = true;
                    }
                    return ChainEnd::Done;
                }
                FieldKind::Bookkeeping => return ChainEnd::Done,
                FieldKind::Local(name) if index + 1 == chain.len() => {
                    return ChainEnd::Local(name);
                }
                FieldKind::Local(name) => type_name = Some(name),
            }
        }
        ChainEnd::Done
    }
}

impl<'ast> Visit<'ast> for ProjectionVisitor<'_, '_, '_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        match expr {
            Expr::MethodCall(call) => {
                let receiver_is_root = matches!(
                    &*call.receiver,
                    Expr::Path(path) if path.path.is_ident(self.root.as_str())
                );
                let method = call.method.to_string();
                if receiver_is_root {
                    // A method on the root itself: follow its body.
                    if let Some(type_name) = self.type_name.clone() {
                        self.scan.follow_method(&type_name, &method);
                    }
                } else {
                    match self.classify_chain(&call.receiver, true) {
                        ChainEnd::NotChain => self.visit_expr(&call.receiver),
                        ChainEnd::Done => {}
                        // A method on a struct declared in the file: follow it.
                        ChainEnd::Local(type_name) => self.scan.follow_method(&type_name, &method),
                    }
                }
                for arg in &call.args {
                    self.visit_expr(arg);
                }
            }
            Expr::Call(call) => {
                self.visit_expr(&call.func);
                for arg in &call.args {
                    if matches!(self.classify_chain(arg, true), ChainEnd::NotChain) {
                        self.visit_expr(arg);
                    }
                }
            }
            Expr::Field(_) => {
                if matches!(self.classify_chain(expr, false), ChainEnd::NotChain) {
                    syn::visit::visit_expr(self, expr);
                }
            }
            _ => syn::visit::visit_expr(self, expr),
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if let Some(segment) = path.segments.iter().find(|segment| is_sim_ident(&segment.ident)) {
            self.scan.sim_hits.push((path.span(), format!("path `{}`", segment.ident)));
        }
        syn::visit::visit_path(self, path);
    }
}

fn has_reasoned_marker(text: &str, marker: &str) -> bool {
    text.split_once("//")
        .and_then(|(_, comment)| comment.trim_start().strip_prefix(marker))
        .is_some_and(|reason| !reason.trim().is_empty())
}

fn has_arbiter_marker(source: &str, line: usize) -> bool {
    let has_reason = |text: &str| has_reasoned_marker(text, SIM_ARBITER_MARKER);
    source.lines().nth(line.saturating_sub(1)).is_some_and(has_reason)
        || line > 1 && source.lines().nth(line - 2).is_some_and(has_reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(source: &str) -> Vec<(usize, ConformanceRule)> {
        scan_source(source, "fixture.rs")
            .expect("fixture parses")
            .into_iter()
            .map(|v| (v.line, v.rule))
            .collect()
    }

    fn count(found: &[(usize, ConformanceRule)], rule: ConformanceRule) -> usize {
        found.iter().filter(|(_, r)| *r == rule).count()
    }

    /// The shape of the hollow driver this gate exists for: always-false gate,
    /// empty handlers, a silent catch-all, and a projection built from a
    /// `Sim*` adapter plus the driver's own maps.
    const HOLLOW: &str = r"
#![cfg(any())]
use std::collections::BTreeMap;
use std::sync::Arc;
use quint_connect::{Driver, Result, State, Step, switch};

struct LeaseState { kern: BTreeMap<u32, u32>, lease: BTreeMap<u32, u32>, cursor: u32 }

impl State<LeaseDriver> for LeaseState {
    fn from_driver(driver: &LeaseDriver) -> Result<Self> {
        let held = driver.cid_claim.held_cids();
        let mut kern: BTreeMap<u32, u32> = (0..driver.span).map(|o| (o, 0u32)).collect();
        for cid in held { kern.insert(cid, *driver.holder.get(&cid).unwrap_or(&0)); }
        let lease = driver.observe_leases();
        let cursor = driver.observe_cursor();
        Ok(LeaseState { kern, lease, cursor })
    }
}

struct LeaseDriver {
    cid_claim: Arc<SimGuestCidClaim>,
    span: u32,
    holder: BTreeMap<u32, u32>,
}

impl LeaseDriver {
    fn observe_leases(&self) -> BTreeMap<u32, u32> { self.holder.clone() }
    fn observe_cursor(&self) -> u32 { 0 }
    fn init(&mut self) {}
    fn survivor_create(&mut self, o: u32) { self.holder.insert(o, 1); }
    fn assign_begin(&mut self, _a: u32) {}
    fn stop(&mut self, _a: u32) { Ok(()) }
    fn boot(&mut self) { todo!() }
}

impl Driver for LeaseDriver {
    type State = LeaseState;
    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            init,
            SurvivorCreate(o: u32) => self.survivor_create(o),
            AssignBegin(a: u32) => self.assign_begin(a),
            Stop(a: u32) => { self.stop(a) }
            Boot => self.boot(),
            Redeploy(a: u32) => {},
            _ => {}
        })
    }
}
";

    #[test]
    fn hollow_driver_trips_every_rule() {
        let found = rules(HOLLOW);
        assert_eq!(count(&found, ConformanceRule::AlwaysFalseCfg), 1, "{found:?}");
        // init, assign_begin, stop, boot (empty methods) + Redeploy + `_` arms.
        assert_eq!(count(&found, ConformanceRule::EmptyActionHandler), 6, "{found:?}");
        // `driver.cid_claim` (a Sim field).
        assert_eq!(count(&found, ConformanceRule::SimInProjection), 1, "{found:?}");
        assert_eq!(count(&found, ConformanceRule::ProjectionWithoutOwnerAccessor), 1, "{found:?}");
        // survivor_create has a body; it is not reported.
        let details = scan_source(HOLLOW, "fixture.rs").expect("fixture parses");
        assert!(details.iter().all(|v| !v.detail.contains("survivor_create")), "{details:#?}");
    }

    const HEALTHY: &str = r#"
#![cfg(feature = "integration-tests")]
use std::sync::Arc;
use overdrive_control_plane::guest_network::GuestAddressPool;
use quint_connect::{Driver, Result, State, Step, quint_run, switch};

struct LeaseState { lease: Vec<u32>, cursor: u32, kern: Vec<u32> }

impl State<LeaseDriver> for LeaseState {
    fn from_driver(driver: &LeaseDriver) -> Result<Self> {
        let obs = driver.pool.observe_leases()?;
        // conformance-lint: sim-arbiter-ok the kernel holder table is the claim port's arbiter; Tier-3 twin in cid_claim_real.rs
        let kern = driver.cid_claim.held_cids();
        Ok(LeaseState { lease: obs.leases, cursor: obs.cursor, kern })
    }
}

struct LeaseDriver {
    pool: GuestAddressPool,
    cid_claim: Arc<SimGuestCidClaim>,
}

impl LeaseDriver {
    fn init(&mut self) { self.pool.reset(); }
    fn assign_begin(&mut self, a: u32) -> anyhow::Result<()> { self.pool.assign(a) }
}

impl Driver for LeaseDriver {
    type State = LeaseState;
    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            init,
            AssignBegin(a: u32) => self.assign_begin(a)?,
            Stop(a: u32) => { self.pool.stop(a)?; }
            _ => anyhow::bail!("unmapped action {}", step.action_taken),
        })
    }
}

#[cfg(test)]
mod nested {
    #[cfg(all(feature = "integration-tests", unix))]
    fn gated() {}
}

#[quint_run(spec = "../../specs/quint/x/lease.qnt", main = "lease_ok")]
#[ignore = "pending DELIVER 03-01"]
fn lease_conformance() -> impl Driver { LeaseDriver::new() }
"#;

    #[test]
    fn healthy_driver_passes() {
        let found = scan_source(HEALTHY, "fixture.rs").expect("fixture parses");
        assert!(found.is_empty(), "{found:#?}");
    }

    #[test]
    fn a_file_gate_with_a_pending_owner_api_marker_is_accepted_and_nothing_else_is() {
        let marked = "// conformance-lint: pending-owner-api Owner::cursor, added by the owner step\n#![cfg(any())]\nfn a() {}\n";
        assert!(rules(marked).is_empty(), "{:?}", rules(marked));

        let no_reason = "// conformance-lint: pending-owner-api\n#![cfg(any())]\nfn a() {}\n";
        assert_eq!(count(&rules(no_reason), ConformanceRule::AlwaysFalseCfg), 1);

        let unmarked = "#![cfg(any())]\nfn a() {}\n";
        assert_eq!(count(&rules(unmarked), ConformanceRule::AlwaysFalseCfg), 1);

        let not_adjacent =
            "// conformance-lint: pending-owner-api Owner::cursor\n\n#![cfg(any())]\nfn a() {}\n";
        assert_eq!(count(&rules(not_adjacent), ConformanceRule::AlwaysFalseCfg), 1);

        let item_level =
            "// conformance-lint: pending-owner-api Owner::cursor\n#[cfg(any())]\nmod m {}\n";
        assert_eq!(count(&rules(item_level), ConformanceRule::AlwaysFalseCfg), 1);

        let other_predicate = "// conformance-lint: pending-owner-api Owner::cursor\n#![cfg(not(all()))]\nfn a() {}\n";
        assert_eq!(count(&rules(other_predicate), ConformanceRule::AlwaysFalseCfg), 1);
    }

    #[test]
    fn always_false_cfg_shapes_are_detected_anywhere() {
        let src = r#"
#[cfg(any())]
mod pending {}
#[cfg(not(all()))]
fn a() {}
#[cfg(false)]
fn b() {}
#[cfg(all(feature = "integration-tests", any()))]
fn c() {}
#[cfg(any(any(), not(any(feature = "x", all()))))]
fn d() {}
#[cfg(any(feature = "x", any()))]
fn depends() {}
#[cfg(not(any()))]
fn always_true() {}
"#;
        let found = rules(src);
        let lines: Vec<usize> = found
            .iter()
            .filter(|(_, r)| *r == ConformanceRule::AlwaysFalseCfg)
            .map(|(l, _)| *l)
            .collect();
        assert_eq!(lines, vec![2, 4, 6, 8, 10], "{found:?}");
    }

    #[test]
    fn unmarked_or_reasonless_sim_read_trips_and_marker_covers_only_its_line() {
        let src = r"
use overdrive_core::Owner;
impl State<D> for S {
    fn from_driver(driver: &D) -> Result<Self> {
        let a = driver.owner.view();
        // conformance-lint: sim-arbiter-ok
        let b = driver.sim.held();
        let c = SimClock::now_of(&driver.owner);
        Ok(S { a, b, c })
    }
}
struct D { owner: Owner, sim: SimThing }
";
        let found = rules(src);
        assert_eq!(
            found
                .iter()
                .filter(|(_, r)| *r == ConformanceRule::SimInProjection)
                .map(|(l, _)| *l)
                .collect::<Vec<_>>(),
            vec![7, 8],
            "{found:?}"
        );
        assert_eq!(count(&found, ConformanceRule::ProjectionWithoutOwnerAccessor), 0);
    }

    #[test]
    fn projection_through_driver_helper_that_reads_owner_passes() {
        let src = r"
use overdrive_core::Pool;
impl State<D> for S {
    fn from_driver(driver: &D) -> Result<Self> { Ok(S { x: driver.observe() }) }
}
struct D { pool: Pool, seen: Vec<u32> }
impl D { fn observe(&self) -> u32 { self.pool.cursor() } }
";
        assert!(rules(src).is_empty());
        let bookkeeping_only = r"
use overdrive_core::Pool;
impl State<D> for S {
    fn from_driver(driver: &D) -> Result<Self> { Ok(S { x: driver.observe(), y: driver.seen.len() }) }
}
struct D { pool: Pool, seen: Vec<u32> }
impl D { fn observe(&self) -> u32 { self.seen.clone().len() as u32 } }
";
        assert_eq!(
            rules(bookkeeping_only),
            vec![(4, ConformanceRule::ProjectionWithoutOwnerAccessor)]
        );
    }

    fn rules_at(source: &str, file: &str) -> Vec<(usize, ConformanceRule)> {
        scan_source(source, file)
            .expect("fixture parses")
            .into_iter()
            .map(|v| (v.line, v.rule))
            .collect()
    }

    /// A driver whose only projection is `driver.f.view()` over a field `f`
    /// of type `ty`, with `uses` as the file's imports.
    fn single_field_driver(uses: &str, ty: &str) -> String {
        format!(
            "{uses}
impl State<D> for S {{
    fn from_driver(driver: &D) -> Result<Self> {{ Ok(S {{ x: driver.f.view() }}) }}
}}
struct D {{ f: {ty} }}
"
        )
    }

    #[test]
    fn an_owner_type_held_directly_or_behind_a_wrapper_passes() {
        let uses = "use overdrive_control_plane::guest_network::GuestNetwork;";
        for ty in [
            "GuestNetwork",
            "Arc<GuestNetwork>",
            "Arc<Mutex<GuestNetwork>>",
            "Box<GuestNetwork>",
            "&'static GuestNetwork",
            "overdrive_worker::VmDriver",
        ] {
            let src = single_field_driver(uses, ty);
            assert!(rules(&src).is_empty(), "{ty}: {:?}", rules(&src));
        }
        // In a crate's `src/`, `crate::` / `super::` paths are the production crate.
        for (uses, ty) in [
            ("use super::GuestNetwork;", "GuestNetwork"),
            ("use crate::guest_network::{GuestAddressPool as Pool};", "Pool"),
            ("use super::*;", "GuestNetwork"),
            ("", "crate::AppState"),
        ] {
            let src = single_field_driver(uses, ty);
            let found = rules_at(&src, "crates/owner/src/guest_network/quint_x.rs");
            assert!(found.is_empty(), "{uses} {ty}: {found:?}");
        }
    }

    #[test]
    fn an_option_is_bookkeeping_whatever_it_holds() {
        let uses = "use overdrive_control_plane::guest_network::GuestNetwork;";
        for ty in [
            "Option<GuestNetwork>",
            "Option<Arc<GuestNetwork>>",
            "Arc<Option<GuestNetwork>>",
            "Mutex<Option<GuestNetwork>>",
            "std::option::Option<GuestNetwork>",
            "Option<Launch>",
        ] {
            let src = format!(
                "{}struct Launch {{ owner: GuestNetwork }}\n",
                single_field_driver(uses, ty)
            );
            assert_eq!(
                rules(&src),
                vec![(3, ConformanceRule::ProjectionWithoutOwnerAccessor)],
                "{ty} must be bookkeeping"
            );
        }
    }

    #[test]
    fn an_unrecognised_field_type_is_not_an_owner() {
        for (uses, ty, file) in [
            ("use tokio::runtime::Runtime;", "Runtime", "fixture.rs"),
            ("", "tokio::runtime::Runtime", "fixture.rs"),
            ("use tempfile::TempDir;", "TempDir", "fixture.rs"),
            ("", "std::path::PathBuf", "fixture.rs"),
            // Not imported at all.
            ("", "GuestNetwork", "fixture.rs"),
            // A glob from a non-production path makes an unresolved name ambiguous.
            ("use super::*; use tokio::runtime::*;", "Runtime", "crates/o/src/x.rs"),
            // Test fixtures in the owning crate.
            ("use super::test_support::GuestProcess;", "GuestProcess", "crates/o/src/x.rs"),
            (
                "use super::owner_acceptance::support::Composition;",
                "Composition",
                "crates/o/src/x.rs",
            ),
            ("use super::probe_count_fixture::ProbeWorld;", "ProbeWorld", "crates/o/src/x.rs"),
            (
                "use crate::shared_network_test_ports::composed::ComposedNode;",
                "ComposedNode",
                "crates/o/src/x.rs",
            ),
            ("use super::quint_itf::Qualified;", "Qualified", "crates/o/src/x.rs"),
            // The sim / testing crates are never the owner.
            ("use overdrive_sim::adapters::Recorder;", "Recorder", "fixture.rs"),
            ("use overdrive_testing::netns::NetNs;", "NetNs", "fixture.rs"),
            // In a test crate, `crate::` / `super::` are the test crate.
            ("use crate::helpers::GuestNetwork;", "GuestNetwork", "tests/conformance/tests/x.rs"),
            ("use super::GuestNetwork;", "GuestNetwork", "crates/o/tests/integration/x.rs"),
        ] {
            let src = single_field_driver(uses, ty);
            assert_eq!(
                rules_at(&src, file),
                vec![(3, ConformanceRule::ProjectionWithoutOwnerAccessor)],
                "{uses} {ty} in {file} must not count as an owner"
            );
        }
    }

    #[test]
    fn a_local_struct_is_followed_to_its_owner_field() {
        let through_field = r"
use overdrive_control_plane::guest_network::GuestNetwork;
impl State<D> for S {
    fn from_driver(driver: &D) -> Result<Self> { Ok(S { x: driver.launch.owner.view() }) }
}
struct Launch { owner: GuestNetwork, seen: u32 }
struct D { launch: Launch }
";
        assert!(rules(through_field).is_empty(), "{:?}", rules(through_field));
        let through_method = r"
use overdrive_control_plane::guest_network::GuestNetwork;
impl State<D> for S {
    fn from_driver(driver: &D) -> Result<Self> { Ok(S { x: driver.launch.view() }) }
}
struct Launch { owner: GuestNetwork, seen: u32 }
impl Launch { fn view(&self) -> u32 { self.owner.cursor() } }
struct D { launch: Launch }
";
        assert!(rules(through_method).is_empty(), "{:?}", rules(through_method));
        let bookkeeping_field = r"
use overdrive_control_plane::guest_network::GuestNetwork;
impl State<D> for S {
    fn from_driver(driver: &D) -> Result<Self> { Ok(S { x: driver.launch.seen.clone() }) }
}
struct Launch { owner: GuestNetwork, seen: u32 }
struct D { launch: Launch }
";
        assert_eq!(
            rules(bookkeeping_field),
            vec![(4, ConformanceRule::ProjectionWithoutOwnerAccessor)]
        );
        let bookkeeping_method = r"
use overdrive_control_plane::guest_network::GuestNetwork;
impl State<D> for S {
    fn from_driver(driver: &D) -> Result<Self> { Ok(S { x: driver.launch.view() }) }
}
struct Launch { owner: GuestNetwork, seen: u32 }
impl Launch { fn view(&self) -> u32 { self.seen } }
struct D { launch: Launch }
";
        assert_eq!(
            rules(bookkeeping_method),
            vec![(4, ConformanceRule::ProjectionWithoutOwnerAccessor)]
        );
    }

    #[test]
    fn render_names_file_line_and_rule() {
        let v = scan_source(HOLLOW, "tests/conformance/tests/x_conformance.rs")
            .expect("fixture parses")
            .into_iter()
            .next()
            .expect("at least one violation");
        let text = render_violation(&v);
        assert!(
            text.starts_with(
                "tests/conformance/tests/x_conformance.rs:2:1: conformance-lint [always-false-cfg]"
            ),
            "{text}"
        );
    }

    fn fixture_workspace() -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(root.path().join("crates/owner/src/deep")).expect("mkdir");
        fs::create_dir_all(root.path().join("crates/owner/tests")).expect("mkdir");
        fs::create_dir_all(root.path().join("tests/conformance/tests")).expect("mkdir");
        fs::create_dir_all(root.path().join("tests/conformance/src")).expect("mkdir");
        fs::create_dir_all(root.path().join("specs/quint/x")).expect("mkdir");
        fs::write(root.path().join("crates/owner/Cargo.toml"), "[package]\nname = \"owner\"\n")
            .expect("write");
        fs::write(root.path().join("specs/quint/x/lease.qnt"), LEASE_SPEC).expect("write");
        fs::write(root.path().join("specs/quint/x/lease_ok.qnt"), LEASE_INSTANCE).expect("write");
        root
    }

    /// A stateful spec with one named run, and an instance file importing it.
    const LEASE_SPEC: &str = "module lease {\n  var n: int\n  action init = n' = 0\n  action step = n' = n + 1\n  run happyPath = init.then(step)\n}\n";
    const LEASE_INSTANCE: &str = "module lease_ok { import lease.* from \"./lease\" }\n";

    /// A hollow driver placed as a gated module inside a crate's `src/`.
    const HOLLOW_IN_CRATE: &str = r#"
#[cfg(all(test, feature = "integration-tests"))]
mod conformance {
    use quint_connect::{Driver, Result, State, Step, switch};
    struct S { x: u32 }
    struct D { seen: Vec<u32> }
    impl State<D> for S {
        fn from_driver(driver: &D) -> Result<Self> { Ok(S { x: driver.seen.len() as u32 }) }
    }
    impl Driver for D {
        type State = S;
        fn step(&mut self, step: &Step) -> Result {
            switch!(step { Stop(a: u32) => {}, _ => {} })
        }
    }
}
"#;

    /// A healthy driver in the same placement; the `integration-tests` gate is
    /// not an always-false cfg.
    const HEALTHY_IN_CRATE: &str = r#"
#[cfg(all(test, feature = "integration-tests"))]
mod conformance {
    use quint_connect::{Driver, Result, State, Step, switch};
    use super::Owner;
    struct S { x: u32 }
    struct D { owner: Owner }
    impl State<D> for S {
        fn from_driver(driver: &D) -> Result<Self> { Ok(S { x: driver.owner.cursor() }) }
    }
    impl Driver for D {
        type State = S;
        fn step(&mut self, step: &Step) -> Result {
            switch!(step {
                Stop(a: u32) => self.owner.stop(a)?,
                _ => anyhow::bail!("unmapped"),
            })
        }
    }
    #[quint_test(spec = "../../specs/quint/x/lease.qnt", main = "lease", test = "happyPath")]
    fn happy_path() -> impl Driver { D::new() }
    #[quint_run(spec = "../../specs/quint/x/lease.qnt", main = "lease")]
    fn random() -> impl Driver { D::new() }
}
"#;

    #[test]
    fn scan_workspace_finds_in_crate_drivers_and_flags_only_the_hollow_one() {
        let root = fixture_workspace();
        fs::write(root.path().join("crates/owner/src/deep/hollow.rs"), HOLLOW_IN_CRATE)
            .expect("write");
        fs::write(root.path().join("crates/owner/src/healthy.rs"), HEALTHY_IN_CRATE)
            .expect("write");
        fs::write(root.path().join("tests/conformance/tests/multi.rs"), HOLLOW).expect("write");
        let found = scan_workspace(root.path()).expect("scan");
        assert!(found.iter().any(|v| v.file.ends_with("deep/hollow.rs")), "{found:#?}");
        assert!(found.iter().any(|v| v.file.ends_with("tests/multi.rs")), "{found:#?}");
        assert!(found.iter().all(|v| !v.file.ends_with("healthy.rs")), "{found:#?}");
        assert!(
            found.iter().all(
                |v| v.rule != ConformanceRule::AlwaysFalseCfg || !v.file.ends_with("hollow.rs")
            ),
            "the integration-tests gate must not be flagged: {found:#?}"
        );
    }

    #[test]
    fn non_quint_src_file_is_ignored_even_when_it_looks_hollow() {
        let root = fixture_workspace();
        // Always-false cfg and an empty `Driver` impl, but no quint-connect use.
        let src = "#[cfg(any())]\nmod m {}\nimpl Driver for D { fn step(&mut self) { switch!(step { _ => {} }) } }\n";
        fs::write(root.path().join("crates/owner/src/plain.rs"), src).expect("write");
        // A file that mentions quint only in prose or a string is not a driver.
        fs::write(
            root.path().join("crates/owner/src/prose.rs"),
            "// see quint_connect docs\nfn f() -> &'static str { \"quint_run\" }\n",
        )
        .expect("write");
        assert!(scan_workspace(root.path()).expect("scan").is_empty());
    }

    #[test]
    fn unknown_runs_under_reports_only_drivers_of_the_named_subsystems() {
        let root = fixture_workspace();
        fs::create_dir_all(root.path().join("specs/quint/y")).expect("mkdir");
        fs::write(root.path().join("specs/quint/y/other.qnt"), LEASE_SPEC).expect("write");
        let stale = HEALTHY_IN_CRATE.replace("test = \"happyPath\"", "test = \"renamedAway\"");
        fs::write(root.path().join("crates/owner/src/stale.rs"), stale).expect("write");
        let x = root.path().join("specs/quint/x");
        let y = root.path().join("specs/quint/y");

        let found = unknown_runs_under(root.path(), &[x]).expect("scan");
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].rule, ConformanceRule::UnknownQuintRun);
        assert!(found[0].file.ends_with("stale.rs"), "{found:#?}");
        assert!(found[0].detail.contains("renamedAway"), "{found:#?}");

        assert!(unknown_runs_under(root.path(), &[y]).expect("scan").is_empty());
    }

    #[test]
    fn scan_workspace_fails_closed() {
        let root = fixture_workspace();
        fs::write(root.path().join("crates/owner/src/broken.rs"), "use quint_connect::; fn (")
            .expect("write");
        assert!(scan_workspace(root.path()).is_err());
        assert!(scan_workspace(&root.path().join("missing")).is_err());
    }

    #[test]
    fn quint_driver_detection_covers_use_path_and_attributes() {
        for src in [
            "use quint_connect::Driver;",
            "use quint_connect::{Driver, State};",
            "fn f() { let _ = quint_connect::Step::default(); }",
            "#[quint_run(spec = \"x\")] fn t() {}",
            "#[quint_connect::quint_test(spec = \"x\")] fn t() {}",
        ] {
            assert!(is_quint_driver(src, "f.rs").expect("parses"), "{src}");
        }
        assert!(!is_quint_driver("fn f() {}", "f.rs").expect("parses"));
    }

    fn file_rules(source: &str) -> Vec<(usize, ConformanceRule)> {
        scan_file(source, "fixture.rs")
            .expect("fixture parses")
            .violations
            .into_iter()
            .map(|v| (v.line, v.rule))
            .collect()
    }

    #[test]
    fn a_spec_reference_without_quint_connect_is_flagged_but_a_doc_mention_is_not() {
        // The tests/conformance prefix_landing shape: the spec path built into
        // a const, evaluated by some other mechanism.
        let src = r#"//! Spec: `specs/quint/x/landing.qnt`, referenced in place.
/// Replays nothing; see specs/quint/x/landing.qnt.
const SPEC: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../specs/quint/x/landing.qnt");
fn lands() -> bool { true }
"#;
        assert_eq!(file_rules(src), vec![(4, ConformanceRule::SpecWithoutQuintConnect)]);
        // Only doc comments mention the spec: not a reference.
        let doc_only =
            "//! Spec: `specs/quint/x/landing.qnt`.\n/// see `prefix_boot.qnt`\nfn f() {}\n";
        assert!(file_rules(doc_only).is_empty(), "{:?}", file_rules(doc_only));
        // A bare `.qnt` file literal counts; a longer extension does not.
        assert_eq!(
            file_rules("fn f() -> &'static str { \"owner_flows.qnt\" }"),
            vec![(1, ConformanceRule::SpecWithoutQuintConnect)]
        );
        assert!(file_rules("fn f() -> &'static str { \"quint.qnty\" }").is_empty());
        // In a quint-connect driver the reference is the point.
        let driver =
            "#[quint_test(spec = \"../../specs/quint/x/lease.qnt\", test = \"r\")]\nfn t() {}\n";
        assert_eq!(count(&file_rules(driver), ConformanceRule::SpecWithoutQuintConnect), 0);
    }

    #[test]
    fn spawning_the_quint_cli_is_flagged_in_every_shape() {
        let src = r#"
use std::process::Command;
const QUINT: &str = "quint";
fn a() { Command::new("quint").arg("repl"); }
fn b() { std::process::Command::new("/usr/local/bin/quint").arg("test"); }
fn c() { Command::new(QUINT).arg("run"); }
fn d() { Command::new("npx").arg("@informalsystems/quint").arg("repl"); }
fn e() { tokio::process::Command::new("npx").args(["quint", "test"]); }
fn f() { Command::new("quint.cmd"); }
"#;
        let lines: Vec<usize> = file_rules(src)
            .into_iter()
            .filter(|(_, r)| *r == ConformanceRule::QuintCliOracle)
            .map(|(l, _)| l)
            .collect();
        assert_eq!(lines, vec![4, 5, 6, 7, 8, 9]);
        // Not the quint CLI.
        let fine = r#"
use std::process::Command;
fn a() { Command::new("rustc").arg("--edition=2024"); }
fn b() { Command::new("quintessence"); }
fn c() { Command::new("npx").arg("prettier"); }
fn d() -> &'static str { "quint" }
"#;
        assert!(file_rules(fine).is_empty(), "{:?}", file_rules(fine));
    }

    #[test]
    fn a_driver_without_a_quint_test_is_flagged_at_its_first_quint_run() {
        let src = "use quint_connect::Driver;\n\n#[quint_run(spec = \"s.qnt\", main = \"m\")]\nfn random() -> impl Driver { D::new() }\n";
        assert_eq!(count(&file_rules(src), ConformanceRule::NoQuintTest), 1);
        assert!(
            file_rules(src).contains(&(3, ConformanceRule::NoQuintTest)),
            "{:?}",
            file_rules(src)
        );
        let pinned = format!(
            "{src}#[quint_test(spec = \"s.qnt\", main = \"m\", test = \"happy\")]\nfn happy() -> impl Driver {{ D::new() }}\n"
        );
        assert_eq!(count(&file_rules(&pinned), ConformanceRule::NoQuintTest), 0);
        let scan = scan_file(&pinned, "fixture.rs").expect("parses");
        assert_eq!(
            scan.quint_tests,
            vec![QuintTestRef { spec: "s.qnt".into(), run: "happy".into(), line: 5, column: 1 }]
        );
        // A non-driver is never required to carry one.
        assert_eq!(count(&file_rules("fn quint_helper() {}"), ConformanceRule::NoQuintTest), 0);
    }

    #[test]
    fn a_quint_test_must_name_a_run_its_spec_declares() {
        let root = fixture_workspace();
        let driver = |test: &str, spec: &str| {
            format!(
                "use quint_connect::Driver;\n#[quint_test(spec = \"{spec}\", main = \"lease_ok\", test = \"{test}\")]\nfn t() -> impl Driver {{ D::new() }}\n"
            )
        };
        let path = root.path().join("crates/owner/tests/lease_conformance.rs");
        // Declared by the spec, or by a file the named spec imports.
        for spec in ["../../specs/quint/x/lease.qnt", "../../specs/quint/x/lease_ok.qnt"] {
            fs::write(&path, driver("happyPath", spec)).expect("write");
            let found = scan_workspace(root.path()).expect("scan");
            assert!(found.iter().all(|v| v.rule != ConformanceRule::UnknownQuintRun), "{found:#?}");
        }
        fs::write(&path, driver("happyPth", "../../specs/quint/x/lease.qnt")).expect("write");
        let found = scan_workspace(root.path()).expect("scan");
        let unknown: Vec<_> =
            found.iter().filter(|v| v.rule == ConformanceRule::UnknownQuintRun).collect();
        assert_eq!(unknown.len(), 1, "{found:#?}");
        assert!(
            unknown[0].detail.contains("names run `happyPth`")
                && unknown[0].detail.contains("(declared: `happyPath`)"),
            "{}",
            unknown[0].detail
        );
        assert_eq!((unknown[0].line, unknown[0].file.clone()), (2, path.clone()));
        fs::write(&path, driver("happyPath", "../../specs/quint/x/missing.qnt")).expect("write");
        let found = scan_workspace(root.path()).expect("scan");
        assert!(
            found.iter().any(|v| v.rule == ConformanceRule::UnknownQuintRun
                && v.detail.contains("does not exist")),
            "{found:#?}"
        );
    }

    #[test]
    fn scope_covers_crate_tests_and_the_whole_conformance_package() {
        let root = fixture_workspace();
        let oracle = "fn f() { std::process::Command::new(\"quint\").arg(\"repl\"); }\n";
        fs::write(root.path().join("crates/owner/tests/oracle.rs"), oracle).expect("write");
        fs::write(root.path().join("tests/conformance/src/landing.rs"), oracle).expect("write");
        let found = scan_workspace(root.path()).expect("scan");
        for file in ["crates/owner/tests/oracle.rs", "tests/conformance/src/landing.rs"] {
            assert!(
                found
                    .iter()
                    .any(|v| v.file.ends_with(file) && v.rule == ConformanceRule::QuintCliOracle),
                "{file}: {found:#?}"
            );
        }
        let files = candidate_files(root.path()).expect("candidates");
        assert!(files.iter().any(|f| f.ends_with("crates/owner/tests/oracle.rs")));
        assert!(files.iter().all(|f| f.extension().is_some_and(|e| e == "rs")));
    }

    /// One source line per rule that the `dst` binary target is exempt from.
    const ORACLE_SPAWN: &str = "fn f() { std::process::Command::new(\"quint\").arg(\"test\"); }\n";
    const SPEC_PATH_LITERAL: &str = "const SPEC: &str = \"specs/quint/x/landing.qnt\";\n";

    fn oracle_rules_in(src: &str, file: &str) -> Vec<ConformanceRule> {
        scan_file(src, file)
            .expect("fixture parses")
            .violations
            .into_iter()
            .map(|v| v.rule)
            .collect()
    }

    #[test]
    fn the_dst_binary_target_directory_is_exempt_from_the_two_quint_oracle_rules() {
        // The entry point and every module under `bin/dst/`, including the
        // nested `quint/` modules, at a relative and an absolute root.
        for file in [
            "crates/overdrive-sim/bin/dst/main.rs",
            "/w/crates/overdrive-sim/bin/dst/quint/render.rs",
            "crates/overdrive-sim/bin/dst/quint/mod.rs",
            "crates/overdrive-sim/bin/dst/quint/verdict.rs",
        ] {
            assert!(
                oracle_rules_in(ORACLE_SPAWN, file).is_empty(),
                "dst binary target file must be exempt from quint-cli-oracle: {file}"
            );
            assert!(
                oracle_rules_in(SPEC_PATH_LITERAL, file).is_empty(),
                "dst binary target file must be exempt from spec-without-quint-connect: {file}"
            );
        }
    }

    #[test]
    fn the_same_constructs_still_fire_outside_the_dst_binary_target() {
        for file in [
            "crates/overdrive-sim/src/lib.rs",
            "crates/overdrive-sim/src/quint/render.rs",
            "crates/overdrive-sim/tests/dst_trace.rs",
            "crates/overdrive-sim/tests/bin/dst.rs",
            // Another crate's `bin/`, even with the dst binary's own file names.
            "crates/other/bin/dst/main.rs",
            "crates/other/bin/tool.rs",
            // Elsewhere in overdrive-sim's `bin/`: only `bin/dst/**` is exempt.
            "crates/overdrive-sim/bin/other/main.rs",
            "crates/overdrive-sim/bin/dst.rs",
            "crates/overdrive-sim/bin/dstx/main.rs",
            "tests/conformance/src/bin/dst.rs",
        ] {
            assert_eq!(
                oracle_rules_in(ORACLE_SPAWN, file),
                vec![ConformanceRule::QuintCliOracle],
                "{file}"
            );
            assert_eq!(
                oracle_rules_in(SPEC_PATH_LITERAL, file),
                vec![ConformanceRule::SpecWithoutQuintConnect],
                "{file}"
            );
        }
    }

    #[test]
    fn scan_scope_covers_crate_bin_directories_and_exempts_only_the_dst_binary() {
        let root = fixture_workspace();
        for dir in ["crates/owner/bin/tool", "crates/overdrive-sim/bin/dst/quint"] {
            fs::create_dir_all(root.path().join(dir)).expect("mkdir");
        }
        let both = format!("{ORACLE_SPAWN}{SPEC_PATH_LITERAL}");
        let scanned = "crates/owner/bin/tool/main.rs";
        let exempt = "crates/overdrive-sim/bin/dst/quint/mod.rs";
        fs::write(root.path().join(scanned), &both).expect("write");
        fs::write(root.path().join(exempt), &both).expect("write");

        let files = candidate_files(root.path()).expect("candidates");
        assert!(
            files.iter().any(|f| f.ends_with(scanned)),
            "crate bin directory must be scanned: {files:#?}"
        );
        let found = scan_workspace(root.path()).expect("scan");
        let rules_of = |file: &str| -> Vec<ConformanceRule> {
            found.iter().filter(|v| v.file.ends_with(file)).map(|v| v.rule).collect()
        };
        assert_eq!(
            rules_of(scanned),
            vec![ConformanceRule::QuintCliOracle, ConformanceRule::SpecWithoutQuintConnect],
            "{found:#?}"
        );
        assert!(rules_of(exempt).is_empty(), "{found:#?}");
    }

    #[test]
    fn a_spec_attribute_file_literal_is_not_a_spec_reference() {
        // The derive's binding: the literal is a build input, not a way to
        // evaluate the spec. Every shape below must pass.
        for src in [
            "#[spec(file = \"specs/quint/x/lease.qnt\", owner = \"lease\")]\nenum E {}\n",
            "#[spec(owner = \"lease\", file = \"specs/quint/x/lease.qnt\")]\nenum E {}\n",
            "#[derive(Clone, SpecEffect)]\n#[spec(\n    file = \"specs/quint/x/lease.qnt\",\n    owner = \"lease\"\n)]\npub enum E {}\n",
            "#[spec(file = \"crates/overdrive-sim/tests/compile_fail/qnt/fixture.qnt\")]\nenum E {}\n",
        ] {
            let found = file_rules(src);
            assert!(
                found.is_empty(),
                "a #[spec(file = ..)] literal fired spec-without-quint-connect: {found:?} in {src}"
            );
        }
    }

    #[test]
    fn a_spec_path_literal_anywhere_else_still_fires() {
        let fires = |src: &str| {
            let found = file_rules(src);
            assert_eq!(
                found.iter().map(|(_, r)| *r).collect::<Vec<_>>(),
                vec![ConformanceRule::SpecWithoutQuintConnect],
                "{src}"
            );
        };
        // A const, a function argument, a `spec` key other than `file`, the
        // `file` key of another attribute, a nested literal.
        fires("const SPEC: &str = \"specs/quint/x/lease.qnt\";\n");
        fires("fn f() { load(\"specs/quint/x/lease.qnt\"); }\n");
        fires("#[spec(owner = \"specs/quint/x/lease.qnt\")]\nenum E {}\n");
        fires("#[spec(trace = \"lease.qnt\")]\nenum E {}\n");
        fires("#[other(file = \"specs/quint/x/lease.qnt\")]\nenum E {}\n");
        fires("#[spec_like(file = \"specs/quint/x/lease.qnt\")]\nenum E {}\n");
        fires("#[spec(file(\"specs/quint/x/lease.qnt\"))]\nenum E {}\n");
        fires("#[cfg_attr(test, other(path = \"specs/quint/x/lease.qnt\"))]\nenum E {}\n");
    }

    #[test]
    fn the_exemption_covers_the_file_literal_only_not_the_rest_of_the_file() {
        // The attribute's own literal is exempt; the const on line 2 is not.
        let src = "#[spec(file = \"specs/quint/x/lease.qnt\")]\nconst OTHER: &str = \"specs/quint/x/other.qnt\";\n";
        assert_eq!(
            file_rules(src),
            vec![(2, ConformanceRule::SpecWithoutQuintConnect)],
            "the literal outside the attribute must still fire, at its own line"
        );
    }

    #[test]
    fn the_spec_attribute_has_no_exemption_from_the_quint_cli_oracle() {
        let src = r#"
use std::process::Command;
#[spec(file = "specs/quint/x/lease.qnt", owner = "lease")]
enum E {}
const QUINT: &str = "quint";
fn a() { Command::new("quint").arg("test"); }
fn b() { Command::new(QUINT).arg("run"); }
fn c() { Command::new("npx").arg("quint").arg("repl"); }
"#;
        let oracle: Vec<usize> = file_rules(src)
            .into_iter()
            .filter(|(_, r)| *r == ConformanceRule::QuintCliOracle)
            .map(|(l, _)| l)
            .collect();
        assert_eq!(oracle, vec![6, 7, 8]);
    }

    #[test]
    fn workspace_root_resolves_relative_to_manifest() {
        assert_eq!(workspace_root(Path::new("Cargo.toml")), Path::new("."));
        assert_eq!(workspace_root(Path::new("/w/Cargo.toml")), Path::new("/w"));
        assert_eq!(conformance_root(Path::new("/w")), Path::new("/w/tests/conformance"));
    }
}
