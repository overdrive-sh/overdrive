//! `cargo xtask placement-lint` — the eager check of the placement records a
//! test declares on itself.
//!
//! The lint lists the workspace's tests with `cargo nextest list
//! --message-format json` and hands the listing to
//! `infra/metal/test-wrapper.sh --check-placement`, the one reader of the
//! `overdrive_test_placement` records, so the lint and a Metal run cannot read
//! the format differently. It reports, one line each on stderr:
//!
//! - `placement-lint: unplaced <binary-id> <test>` for a test no record of its
//!   own, of its module or of its binary places;
//! - `placement-lint: conflict <binary-id>` for a binary with a default beside
//!   a record that is not host-pure;
//! - `placement-lint: missing-fixture <binary-id> <test> <fixture>` for a
//!   `lane_operator` / `lane_owner` test whose fixture is not a listed test of
//!   the package that provides it.
//!
//! It also reports, one line each on stderr, the rule that keeps
//! `overdrive-cli`'s tests on the CLI's own surface
//! (`.claude/rules/testing.md` § "Classify external execution before writing
//! it"):
//!
//! - `placement-lint: cli-test-starts-server <path> <remedy>` for a Rust file
//!   under `crates/overdrive-cli/tests/` that boots the server in-process;
//! - `placement-lint: stale-cli-server-boot-allowlist <path> <remedy>` for a
//!   file on [`CLI_SERVER_BOOT_ALLOWLIST`] that no longer boots it.
//!
//! It reads Linux test binaries (ELF) through the wrapper and writes nothing.
//! A binary the wrapper cannot read is an error, never a skipped file.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use proc_macro2::{TokenStream, TokenTree};

use color_eyre::eyre::{Result, WrapErr, eyre};
use serde_json::Value;

/// The feature a member declares to put its real-guest tests behind.
const KVM_FEATURE: &str = "kvm-tests";

/// The wrapper that reads the placement records, relative to the workspace root.
const WRAPPER: &str = "infra/metal/test-wrapper.sh";

/// The wrapper's exit status for findings (`unplaced`, `conflict`,
/// `missing-fixture`); any other non-zero status is a failure to check.
const FINDINGS_STATUS: i32 = 1;

/// Runs the lint from the workspace root; `Err` when it reported anything.
///
/// # Errors
///
/// The test listing fails, a listed binary cannot be read, or a finding was
/// reported.
pub fn run() -> Result<()> {
    let cli_findings = scan_cli_tests(Path::new(CLI_TESTS_DIR))?;
    for finding in &cli_findings {
        eprintln!("placement-lint: {finding}");
    }
    let listing = list_tests()?;
    let report = check_placement(&listing)?;
    let findings: Vec<String> =
        String::from_utf8_lossy(&report.stdout).lines().map(str::to_owned).collect();
    for finding in &findings {
        eprintln!("placement-lint: {finding}");
    }
    let diagnostics = String::from_utf8_lossy(&report.stderr);
    match report.status.code() {
        Some(0) if cli_findings.is_empty() => Ok(()),
        Some(0) => Err(eyre!("placement-lint found {} problem(s)", cli_findings.len())),
        Some(FINDINGS_STATUS) => {
            Err(eyre!("placement-lint found {} problem(s)", findings.len() + cli_findings.len()))
        }
        _ => Err(eyre!(
            "`{WRAPPER} --check-placement` could not read the listed test binaries ({}): {}",
            report.status,
            diagnostics.trim()
        )),
    }
}

/// The wrapper's report on a `cargo nextest list` JSON listing.
fn check_placement(listing: &[u8]) -> Result<std::process::Output> {
    let mut child = Command::new("bash")
        .args([WRAPPER, "--check-placement"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .wrap_err_with(|| format!("running `{WRAPPER} --check-placement`"))?;
    let mut stdin = child.stdin.take().ok_or_else(|| eyre!("the wrapper has no stdin"))?;
    // The wrapper may end before it has read the whole listing; its exit status
    // and report are what the lint acts on, so a broken pipe is not an error.
    let writer = std::thread::spawn({
        let listing = listing.to_vec();
        move || {
            let _ = stdin.write_all(&listing);
        }
    });
    let output = child.wait_with_output().wrap_err("waiting for the wrapper")?;
    writer.join().map_err(|_| eyre!("the listing writer panicked"))?;
    Ok(output)
}

/// The features that put every test behind a feature in the listing: the
/// shared `integration-tests` and each member's own `kvm-tests`.
fn listing_features() -> Result<String> {
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .wrap_err("running `cargo metadata`")?;
    if !output.status.success() {
        return Err(eyre!(
            "`cargo metadata` failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata: Value =
        serde_json::from_slice(&output.stdout).wrap_err("`cargo metadata` printed no JSON")?;
    let packages = metadata
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| eyre!("`cargo metadata` listed no packages"))?;
    let mut features = vec!["integration-tests".to_owned()];
    for package in packages {
        let declares = package
            .get("features")
            .and_then(Value::as_object)
            .is_some_and(|declared| declared.contains_key(KVM_FEATURE));
        if let (true, Some(name)) = (declares, package.get("name").and_then(Value::as_str)) {
            features.push(format!("{name}/{KVM_FEATURE}"));
        }
    }
    Ok(features.join(","))
}

fn list_tests() -> Result<Vec<u8>> {
    let output = Command::new("cargo")
        .args(["nextest", "list", "--message-format", "json", "--workspace"])
        .args(["--features", &listing_features()?])
        .output()
        .wrap_err("running `cargo nextest list`")?;
    if !output.status.success() {
        return Err(eyre!(
            "`cargo nextest list` failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice::<Value>(&output.stdout)
        .wrap_err("`cargo nextest list` printed no JSON")?;
    Ok(output.stdout)
}

/// The tests of `overdrive-cli`, relative to the workspace root.
const CLI_TESTS_DIR: &str = "crates/overdrive-cli/tests";

/// The legacy files under [`CLI_TESTS_DIR`] that still boot the server
/// in-process.
///
/// GH #428 tracks moving each one to the crate that owns the behaviour or to
/// `tests/conformance`, or rewriting it against a scripted control plane. Its
/// done condition is that this list is empty. Do not add to it: a new test of
/// server or system behaviour goes to its owning crate or `tests/conformance`.
/// A file that no longer boots the server is reported as stale; delete its
/// entry.
const CLI_SERVER_BOOT_ALLOWLIST: &[&str] = &[
    // The files GH #428 lists.
    "crates/overdrive-cli/tests/acceptance/service_kind_vm_workloads.rs",
    "crates/overdrive-cli/tests/integration/cluster_and_node_commands.rs",
    "crates/overdrive-cli/tests/integration/deploy.rs",
    "crates/overdrive-cli/tests/integration/deploy_udp_walking_skeleton.rs",
    "crates/overdrive-cli/tests/integration/endpoint_from_config.rs",
    "crates/overdrive-cli/tests/integration/http_client.rs",
    "crates/overdrive-cli/tests/integration/operator_tunnel_refusals.rs",
    "crates/overdrive-cli/tests/integration/public_ingress_gateway.rs",
    "crates/overdrive-cli/tests/integration/serve_fixture.rs",
    "crates/overdrive-cli/tests/integration/serve_probe_refusal.rs",
    "crates/overdrive-cli/tests/integration/service_submit_streaming_cli_dispatch.rs",
    "crates/overdrive-cli/tests/integration/submit_jq_pipeline.rs",
    "crates/overdrive-cli/tests/integration/vm_reclamation_tier3.rs",
    "crates/overdrive-cli/tests/integration/vm_stop_restart_and_vmm_death.rs",
    "crates/overdrive-cli/tests/integration/vm_walking_skeleton.rs",
    "crates/overdrive-cli/tests/integration/volume_boot_probe.rs",
    "crates/overdrive-cli/tests/integration/vsock_fault_matrix.rs",
    "crates/overdrive-cli/tests/integration/vsock_support.rs",
    "crates/overdrive-cli/tests/integration/walking_skeleton.rs",
    "crates/overdrive-cli/tests/integration/workload_restart.rs",
    // Files that boot the server and are not in GH #428's list. They need the
    // same disposition; the issue's file list is to be extended with them.
    "crates/overdrive-cli/tests/integration/guest_public_dns.rs",
    "crates/overdrive-cli/tests/integration/guest_stack_mtls_egress.rs",
    "crates/overdrive-cli/tests/integration/nested_virtualization_guest.rs",
    "crates/overdrive-cli/tests/integration/nested_virtualization_restart.rs",
    "crates/overdrive-cli/tests/integration/node_configuration.rs",
    "crates/overdrive-cli/tests/integration/operator_tunnel_routing.rs",
    "crates/overdrive-cli/tests/integration/operator_tunnel_session.rs",
    "crates/overdrive-cli/tests/integration/operator_tunnel_support.rs",
    "crates/overdrive-cli/tests/integration/operator_tunnel_teardown.rs",
    "crates/overdrive-cli/tests/integration/serve_lifetime_fail_stop.rs",
    "crates/overdrive-cli/tests/integration/vm_boot_failure_vocabulary.rs",
    "crates/overdrive-cli/tests/integration/vm_crash_mid_launch.rs",
    "crates/overdrive-cli/tests/integration/vm_resources_sizing.rs",
    "crates/overdrive-cli/tests/integration/volume_survives.rs",
    "crates/overdrive-cli/tests/integration/vsock_density.rs",
    "crates/overdrive-cli/tests/integration/vsock_walking_skeleton.rs",
];

const CLI_SERVER_BOOT_REMEDY: &str = "move the test to the crate that owns the behaviour or to \
     tests/conformance, or script the control plane (see testing.md \"overdrive-cli tests \
     cover the CLI's own surface only\")";

/// Whether the tokens start the server in-process: they name the production
/// boot (`run_server`, `serve::run`, `run_with_adapters`), a module in
/// `helpers`, or build the control plane's `ServerConfig`. Comments and string
/// literals never reach the tokens; a `mod <helper>;` declaration is not a
/// use. `ServerConfig` counts only in a file that names
/// `overdrive_control_plane`, so a TLS stack's own `ServerConfig` does not.
fn starts_server(tokens: &[Token], helpers: &[String]) -> bool {
    let names_control_plane = tokens.contains(&Token::Ident("overdrive_control_plane".to_owned()));
    tokens.iter().enumerate().any(|(index, token)| {
        let Token::Ident(ident) = token else { return false };
        let before = &tokens[..index];
        let after_mod = matches!(before.last(), Some(Token::Ident(word)) if word == "mod");
        let after_serve_path = matches!(
            before,
            [.., Token::Ident(word), Token::Punct(':'), Token::Punct(':')] if word == "serve"
        );
        match ident.as_str() {
            "ServerConfig" => names_control_plane,
            "run_server" | "run_with_adapters" => true,
            "run" => after_serve_path,
            name => !after_mod && helpers.iter().any(|helper| helper == name),
        }
    })
}

/// The tokens of a source file, or an error when it does not tokenize.
fn tokenize(source: &str) -> Result<Vec<Token>> {
    let stream: TokenStream =
        source.parse().map_err(|error| eyre!("the source does not tokenize: {error}"))?;
    let mut tokens = Vec::new();
    flatten(stream, &mut tokens);
    Ok(tokens)
}

/// The module name of a test file that other tests reach the boot through: a
/// `*_support` or `*_fixture` file's stem.
fn helper_module(path: &str) -> Option<String> {
    let stem = Path::new(path).file_stem()?.to_str()?;
    (stem.ends_with("_support") || stem.ends_with("_fixture")).then(|| stem.to_owned())
}

/// The paths of the files that start the server: those that boot it directly,
/// and those that reach it through a `*_support` / `*_fixture` module that
/// starts it. Growing the set until it is stable follows a helper that reaches
/// the boot through another helper.
fn server_starters(sources: &[(String, Vec<Token>)]) -> Vec<&str> {
    let mut helpers: Vec<String> = Vec::new();
    loop {
        let starters: Vec<&str> = sources
            .iter()
            .filter(|(_, tokens)| starts_server(tokens, &helpers))
            .map(|(path, _)| path.as_str())
            .collect();
        let grown: Vec<String> = starters.iter().filter_map(|path| helper_module(path)).collect();
        if grown.len() == helpers.len() {
            return starters;
        }
        helpers = grown;
    }
}

#[derive(PartialEq)]
enum Token {
    Ident(String),
    Punct(char),
}

/// The identifiers and punctuation of the stream in source order, groups
/// flattened.
fn flatten(stream: TokenStream, out: &mut Vec<Token>) {
    for tree in stream {
        match tree {
            TokenTree::Ident(ident) => out.push(Token::Ident(ident.to_string())),
            TokenTree::Punct(punct) => out.push(Token::Punct(punct.as_char())),
            TokenTree::Group(group) => flatten(group.stream(), out),
            TokenTree::Literal(_) => {}
        }
    }
}

/// The findings over `(workspace-relative path, source)` pairs of the CLI's
/// tests, sorted by path: a file that starts the server and is not on
/// `allowlist`, and an `allowlist` entry that no longer starts it (or whose
/// file is gone).
fn scan_cli_sources(sources: &[(String, String)], allowlist: &[&str]) -> Result<Vec<String>> {
    let mut tokenized = Vec::with_capacity(sources.len());
    for (path, source) in sources {
        tokenized
            .push((path.clone(), tokenize(source).wrap_err_with(|| format!("scanning {path}"))?));
    }
    let starters = server_starters(&tokenized);
    let mut findings = Vec::new();
    for (path, _) in &tokenized {
        let boots = starters.contains(&path.as_str());
        let listed = allowlist.contains(&path.as_str());
        if boots && !listed {
            findings.push(format!("cli-test-starts-server {path} {CLI_SERVER_BOOT_REMEDY}"));
        } else if !boots && listed {
            findings.push(format!(
                "stale-cli-server-boot-allowlist {path} the file no longer starts the server; \
                 remove it from CLI_SERVER_BOOT_ALLOWLIST in xtask/src/placement_lint.rs (GH #428)"
            ));
        }
    }
    for entry in allowlist {
        if !sources.iter().any(|(path, _)| path == entry) {
            findings.push(format!(
                "stale-cli-server-boot-allowlist {entry} the file does not exist; remove it from \
                 CLI_SERVER_BOOT_ALLOWLIST in xtask/src/placement_lint.rs (GH #428)"
            ));
        }
    }
    findings.sort();
    Ok(findings)
}

/// Every `.rs` file under `dir`, recursively, with its workspace-relative path.
fn read_rust_sources(dir: &Path, out: &mut Vec<(String, String)>) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .wrap_err_with(|| format!("reading {}", dir.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<_>>()
        .wrap_err_with(|| format!("listing {}", dir.display()))?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            read_rust_sources(&path, out)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = fs::read_to_string(&path)
                .wrap_err_with(|| format!("reading {}", path.display()))?;
            out.push((path.to_string_lossy().replace('\\', "/"), source));
        }
    }
    Ok(())
}

fn scan_cli_tests(dir: &Path) -> Result<Vec<String>> {
    let mut sources = Vec::new();
    read_rust_sources(dir, &mut sources)?;
    scan_cli_sources(&sources, CLI_SERVER_BOOT_ALLOWLIST)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTED: &str = "crates/overdrive-cli/tests/integration/listed.rs";
    const UNLISTED: &str = "crates/overdrive-cli/tests/integration/unlisted.rs";

    const BOOTS: &str = "async fn t() { let _ = run_server(config, adapters).await; }";
    const SCRIPTED: &str = "// boots nothing; run_server is only named here\n\
        /// `serve_fixture` in a doc comment\n\
        mod serve_fixture;\n\
        async fn t() { let reason = \"run_server\"; scripted_control_plane().await; }";

    fn scan(files: &[(&str, &str)], allowlist: &[&str]) -> Vec<String> {
        let sources: Vec<(String, String)> =
            files.iter().map(|(path, source)| ((*path).to_owned(), (*source).to_owned())).collect();
        scan_cli_sources(&sources, allowlist).expect("sources tokenize")
    }

    #[test]
    fn a_file_that_starts_the_server_is_reported_with_the_rule_and_remedy() {
        let findings = scan(&[(UNLISTED, BOOTS)], &[]);

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].starts_with(&format!("cli-test-starts-server {UNLISTED} ")));
        assert!(findings[0].contains("tests/conformance"));
    }

    #[test]
    fn every_server_boot_surface_is_detected() {
        for boot in [
            "async fn t() { run_server(config, adapters).await; }",
            "async fn t() { serve::run(args).await; }",
            "async fn t() { run_with_adapters(args, fs, build).await; }",
            "use overdrive_control_plane::ServerConfig;\nfn c() { ServerConfig::new(); }",
        ] {
            assert_eq!(scan(&[(UNLISTED, boot)], &[]).len(), 1, "{boot}");
        }
    }

    #[test]
    fn a_file_that_reaches_the_boot_through_a_support_module_is_reported() {
        let support = "crates/overdrive-cli/tests/integration/lane_support.rs";
        let user = "use super::lane_support::Lane;\nasync fn t() { Lane::boot().await; }";

        let findings = scan(&[(support, BOOTS), (UNLISTED, user)], &[support]);

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].starts_with(&format!("cli-test-starts-server {UNLISTED} ")));
    }

    #[test]
    fn a_module_named_like_a_test_but_not_a_support_module_is_not_a_boot_surface() {
        let booting = "crates/overdrive-cli/tests/integration/deploy.rs";
        let user =
            "use overdrive_cli::commands::deploy::deploy;\nasync fn t() { deploy(a).await; }";

        let findings = scan(&[(booting, BOOTS), (UNLISTED, user)], &[booting]);

        assert_eq!(findings, Vec::<String>::new());
    }

    #[test]
    fn a_scripted_control_plane_comments_strings_and_a_module_declaration_pass() {
        assert_eq!(scan(&[(UNLISTED, SCRIPTED)], &[]), Vec::<String>::new());
    }

    #[test]
    fn a_tls_stacks_own_server_config_is_not_the_servers() {
        let source = "use rustls::ServerConfig;\nfn c() { ServerConfig::builder(); }";

        assert_eq!(scan(&[(UNLISTED, source)], &[]), Vec::<String>::new());
    }

    #[test]
    fn an_allowlisted_file_that_starts_the_server_passes() {
        assert_eq!(scan(&[(LISTED, BOOTS)], &[LISTED]), Vec::<String>::new());
    }

    #[test]
    fn an_allowlisted_file_that_no_longer_starts_the_server_is_stale() {
        let findings = scan(&[(LISTED, SCRIPTED)], &[LISTED]);

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].starts_with(&format!("stale-cli-server-boot-allowlist {LISTED} ")));
    }

    #[test]
    fn an_allowlisted_file_that_is_gone_is_stale() {
        let findings = scan(&[], &[LISTED]);

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].starts_with(&format!("stale-cli-server-boot-allowlist {LISTED} ")));
    }

    #[test]
    fn the_workspace_cli_tests_hold_to_the_rule() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(CLI_TESTS_DIR);
        let mut sources = Vec::new();
        read_rust_sources(&dir, &mut sources).expect("the CLI's tests read");
        let sources: Vec<(String, String)> = sources
            .into_iter()
            .map(|(path, source)| {
                let relative = path
                    .split_once(CLI_TESTS_DIR)
                    .map_or_else(|| path.clone(), |(_, rest)| format!("{CLI_TESTS_DIR}{rest}"));
                (relative, source)
            })
            .collect();

        let findings = scan_cli_sources(&sources, CLI_SERVER_BOOT_ALLOWLIST).expect("tokenizes");

        assert_eq!(findings, Vec::<String>::new());
    }
}
