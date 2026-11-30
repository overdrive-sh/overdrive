//! CLI surface of `overdrive tunnel` (feature `operator-tcp-tunnel`, contract
//! C1): argv parsing into the domain newtypes, the help text's statement of
//! the selection rule, and the one stderr text per ending.
//!
//! Default lane, in-process, pure: `Cli::try_parse_from` and `Display`. The
//! stderr texts here are already real (`ended_text`), so these tests pass
//! today and guard the table of C1 against drift. Placement: host-pure.
//! Contract shape: pure-function.

use clap::{CommandFactory as _, Parser as _};
use overdrive_cli::cli::{Cli, Command};
use overdrive_cli::commands::tunnel::TunnelCliError;
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::ErrorBody;
use overdrive_control_plane::tunnel::wire::TunnelEnd;
use overdrive_testing::placement;

placement!(host_pure);

fn parse(words: &[&str]) -> Result<Cli, clap::Error> {
    let mut argv = vec!["overdrive"];
    argv.extend_from_slice(words);
    Cli::try_parse_from(argv)
}

/// US-OTT-1: `overdrive tunnel herdr-box 22` parses into the workload and
/// port newtypes; `--alloc` is optional and parses into an `AllocationId`.
#[test]
fn tunnel_argv_parses_workload_port_and_optional_alloc() {
    let cli = parse(&["tunnel", "herdr-box", "22"]).expect("workload and port parse");
    match cli.command {
        Command::Tunnel { workload, port, alloc } => {
            assert_eq!(workload.to_string(), "herdr-box");
            assert_eq!(port.get(), 22);
            assert!(alloc.is_none());
        }
        other => panic!("expected Command::Tunnel, got {other:?}"),
    }
    let pinned = parse(&["tunnel", "herdr-box", "22", "--alloc", "alloc-herdr-box-0"])
        .expect("--alloc parses");
    match pinned.command {
        Command::Tunnel { alloc, .. } => {
            assert_eq!(alloc.expect("pinned").to_string(), "alloc-herdr-box-0");
        }
        other => panic!("expected Command::Tunnel, got {other:?}"),
    }
}

/// C1: parse errors are clap errors (exit status 2): port 0, a non-numeric or
/// out-of-range port, a malformed workload id, a malformed `--alloc`, a
/// missing argument, and an endpoint flag (config only, no endpoint flag).
#[test]
fn malformed_tunnel_argv_is_a_clap_error_with_exit_status_two() {
    for bad in [
        vec!["tunnel", "herdr-box", "0"],
        vec!["tunnel", "herdr-box", "ssh"],
        vec!["tunnel", "herdr-box", "65536"],
        vec!["tunnel", "Not A Workload!", "22"],
        vec!["tunnel", "herdr-box", "22", "--alloc", "not an alloc!"],
        vec!["tunnel", "herdr-box"],
        vec!["tunnel", "herdr-box", "22", "--endpoint", "https://127.0.0.1:7001"],
    ] {
        let err = parse(&bad).expect_err(&format!("{bad:?} must not parse"));
        assert_eq!(err.exit_code(), 2, "{bad:?}: {err}");
    }
}

/// C1: the verb's help states the instance-selection rule (DD-6).
#[test]
fn tunnel_help_states_the_selection_rule() {
    let mut command = Cli::command();
    let help = command
        .find_subcommand_mut("tunnel")
        .expect("a tunnel subcommand")
        .render_long_help()
        .to_string();
    for needle in ["Running", "most recent", "greatest", "--alloc"] {
        assert!(help.contains(needle), "help names {needle:?}:\n{help}");
    }
}

/// C1 table: the stderr text of each ending, exactly.
#[test]
fn each_ending_has_its_pinned_stderr_text() {
    let cases = [
        (TunnelCliError::Ended { cause: TunnelEnd::GuestReset }, "the guest reset the connection"),
        (
            TunnelCliError::Ended { cause: TunnelEnd::AllocationEnded },
            "the instance was stopped, replaced, or its guest network was paused by the node; connection closed",
        ),
        (
            TunnelCliError::Ended { cause: TunnelEnd::ServeShutdown },
            "overdrive serve is shutting down; the connection to serve was lost",
        ),
        (TunnelCliError::ConnectionLost, "lost the connection to overdrive serve"),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
        assert_eq!(
            CliError::from(error).to_string(),
            text,
            "CliError::Tunnel passes the text through"
        );
    }
}

/// C1: a refusal prints the server's typed message verbatim; a protocol error
/// and a local I/O error say which they are.
#[test]
fn refusals_protocol_and_local_io_errors_render_their_own_text() {
    let refused = TunnelCliError::Refused {
        status: 409,
        body: ErrorBody {
            error: "tunnel_port_not_declared".to_owned(),
            message: "port 5900 is not declared; declared ports: 22".to_owned(),
            field: None,
        },
    };
    assert_eq!(refused.to_string(), "port 5900 is not declared; declared ports: 22");
    assert_eq!(
        TunnelCliError::Protocol { detail: "DATA after HALF_CLOSE".to_owned() }.to_string(),
        "protocol error: DATA after HALF_CLOSE"
    );
    let io = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "stdout closed");
    assert_eq!(
        TunnelCliError::LocalIo { source: io }.to_string(),
        "local I/O error: stdout closed"
    );
}

/// K5: the abnormal endings an open session can report are pairwise distinct,
/// so the operator can tell a stopped instance from a guest fault from a serve
/// shutdown from a lost connection.
#[test]
fn the_abnormal_endings_have_pairwise_distinct_texts() {
    let texts: std::collections::BTreeSet<String> = [
        TunnelCliError::Ended { cause: TunnelEnd::GuestReset },
        TunnelCliError::Ended { cause: TunnelEnd::AllocationEnded },
        TunnelCliError::Ended { cause: TunnelEnd::ServeShutdown },
        TunnelCliError::ConnectionLost,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(texts.len(), 4, "{texts:#?}");
}
