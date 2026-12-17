#![allow(clippy::expect_used, clippy::unwrap_used)]
//! Cross-process reproduction of `cargo dst --seed S` (DISTILL obligation 1, ADR-0391, ADR-0396).
//!
//! Process-scoped nondeterminism (address-space layout, hasher seeds, environment) cannot be
//! seen from inside one process: a seed run in two separate `dst` processes must print the same
//! full trace digest for every scenario, and a different seed must print a different one. Owner
//! path: the `dst` binary (`CARGO_BIN_EXE_dst`), the real driving port behind `cargo dst`.
//! Oracle: the 64-hex digest on each scenario's stdout result line.
//!
//! Scenarios: every scenario of the catalogue (`Invariant::ALL`), no hardcoded list. Each run
//! passes `--validate-every 0`, which turns Quint validation off (ADR-0402, ruling 2026-12-09):
//! the four scenarios with a Quint spec run without a probe and without a `quint` spawn, so no
//! code reachable from this test runs Quint. The binary nextest builds carries `tokio_unstable`
//! like every other build.
//!
//! Evidence tier: layer-3 example-only (two processes per example, no PBT). The in-process twin
//! and replay properties over 32 seeds are in `tests/acceptance/dst_replay.rs`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use overdrive_sim::Invariant;

/// Every scenario of the catalogue, by canonical name.
fn scenarios() -> Vec<&'static str> {
    Invariant::ALL.iter().map(|invariant| invariant.as_canonical()).collect()
}

fn dst_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_dst"))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root")
        .to_path_buf()
}

/// Run `dst --seed <seed> --only <scenario> --validate-every 0` in its own process with its own target directory.
fn run_one_seed(scenario: &str, seed: u64) -> Output {
    let target = tempfile::tempdir().expect("tempdir");
    Command::new(dst_bin())
        .args(["--seed", &seed.to_string(), "--only", scenario, "--validate-every", "0"])
        .current_dir(workspace_root())
        .env("CARGO_TARGET_DIR", target.path())
        .output()
        .expect("the dst binary must be invokable")
}

/// The first 64-lowercase-hex token on any stdout line that names `scenario`.
fn digest_of(out: &Output, scenario: &str) -> Option<String> {
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout.lines().filter(|line| line.contains(scenario)).find_map(|line| {
        line.split(|c: char| c.is_whitespace() || c == '=' || c == ',')
            .find(|token| {
                token.len() == 64 && token.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
            })
            .map(str::to_owned)
    })
}

fn digest_in_a_process(scenario: &str, seed: u64) -> String {
    let out = run_one_seed(scenario, seed);
    assert!(
        out.status.success(),
        "{scenario} with seed {seed} must pass; stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    digest_of(&out, scenario).unwrap_or_else(|| {
        panic!(
            "the result line of {scenario} must carry its full trace digest; stdout:\n{}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

/// Contract: one seed gives one trace, whichever process runs it, and a different seed gives a
/// different one (the scenario does not ignore its seed at the process boundary). Per scenario:
/// seed 42 green, seed 42 again with an equal digest, seed 43 with a different digest. Oracle: the
/// full digests the separate processes print. Pending RED: the binary does not yet accept
/// `--validate-every`, so the first run exits 2 and its stderr is in the assertion message.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "unexpected argument '--validate-every'")]
fn one_seed_prints_one_full_digest_in_every_process_and_another_seed_prints_another() {
    for scenario in scenarios() {
        let first = digest_in_a_process(scenario, 42);
        let second = digest_in_a_process(scenario, 42);
        assert_eq!(first, second, "{scenario}: seed 42 must print one digest in every process");
        let other = digest_in_a_process(scenario, 43);
        assert_ne!(
            first, other,
            "{scenario}: seeds 42 and 43 must not print the same trace digest"
        );
    }
}
