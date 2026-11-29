//! US-NV-0 (AC-1): `overdrive serve --node-config <PATH>` is a recognised argument and has no default
//! path. In-process argv parsing only (`crates/overdrive-cli/CLAUDE.md`: tests never spawn the
//! binary); the effect of the flag on the booted node is in the `node_configuration` integration test.
//!
//! GUARD tests: the argument exists today as the scaffold's pinned surface; DELIVER wires `serve` to
//! read it.

#![allow(
    clippy::doc_markdown,
    reason = "the per-test CONTRACT_SHAPE declaration is a literal marker"
)]

use std::path::PathBuf;

use clap::Parser as _;
use overdrive_cli::cli::{Cli, Command};
use overdrive_testing::placement;

placement!(host_pure);

/// AC-1: the flag's value reaches the parsed `Serve` command.
/// CONTRACT_SHAPE: pure-function (argv in, parsed command or parse refusal out).
#[test]
fn serve_with_node_config_parses_the_path() {
    let cli = Cli::try_parse_from(["overdrive", "serve", "--node-config", "node.toml"])
        .expect("`--node-config` must be a recognised flag on `serve`");
    match cli.command {
        Command::Serve { node_config, .. } => {
            assert_eq!(node_config, Some(PathBuf::from("node.toml")));
        }
        other => panic!("expected Command::Serve, got {other:?}"),
    }
}

/// AC-1 ("no default path"): without the flag `serve` names no file, so it reads none.
/// CONTRACT_SHAPE: pure-function (argv in, parsed command or parse refusal out).
#[test]
fn serve_without_node_config_names_no_file() {
    let cli = Cli::try_parse_from(["overdrive", "serve"]).expect("`serve` parses without the flag");
    match cli.command {
        Command::Serve { node_config, .. } => assert_eq!(node_config, None),
        other => panic!("expected Command::Serve, got {other:?}"),
    }
}

/// AC-1 (Sad): the flag takes a path; given none, argv parsing refuses before anything boots.
/// CONTRACT_SHAPE: pure-function (argv in, parsed command or parse refusal out).
#[test]
fn sad_serve_node_config_without_a_path_is_refused_by_argv_parsing() {
    assert!(
        Cli::try_parse_from(["overdrive", "serve", "--node-config"]).is_err(),
        "`--node-config` with no value must be refused"
    );
}
