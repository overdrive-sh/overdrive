//! CLI surface of `overdrive tunnel` (feature `operator-tcp-tunnel`, contract
//! C1): argv parsing into the domain newtypes, the help text's statement of
//! the selection rule, and the one stderr text per ending.
//!
//! Default lane, in-process, pure: `Cli::try_parse_from` and `Display`. The
//! stderr texts here are already real (`ended_text`), so these tests pass
//! today and guard the table of C1 against drift. Placement: host-pure.
//! Contract shape: pure-function.

#![allow(
    clippy::doc_markdown,
    reason = "the required per-test CONTRACT_SHAPE declaration is a literal protocol marker"
)]

use std::time::Duration;

use axum::body::Bytes;
use clap::{CommandFactory as _, Parser as _};
use overdrive_cli::cli::{Cli, Command};
use overdrive_cli::commands::tunnel::{TunnelArgs, TunnelCliError, tunnel};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::ErrorBody;
use overdrive_control_plane::error::{ControlPlaneError, to_response};
use overdrive_control_plane::tunnel::TunnelRefusal;
use overdrive_control_plane::tunnel::wire::{TunnelEnd, TunnelFrame};
use overdrive_core::id::WorkloadId;
use overdrive_core::net::ListenPort;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_testing::placement;

use crate::scripted_control_plane::{Answer, ScriptedControlPlane, TrustCa, UpgradeScript};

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

/// How long the tunnel verb may take to end against a scripted refusal.
const BOUND: Duration = Duration::from_secs(30);

/// C1, US-OTT-1, US-OTT-4: a refusal the control plane answers before `101` (an
/// unknown service, a non-VM workload, an undeclared port, no running instance, an
/// allocation that is not running, a guest that refuses) ends the verb as `CliError::Tunnel`
/// carrying the status and the typed body, prints the server's message verbatim
/// as its text, and writes nothing to stdout, so a pipe reading it sees no byte.
/// The server's own refusals are asserted in `overdrive-control-plane`
/// (`operator_tunnel_refusals`).
/// CONTRACT_SHAPE: bounded-change. Universe: the verb's result, what stdout
/// received, and the one request the scripted plane served.
#[tokio::test]
async fn a_scripted_tunnel_refusal_prints_nothing_to_stdout() {
    use tokio::io::AsyncReadExt as _;

    // The bodies are the ones the control plane answers: built by its own `to_response` from the
    // typed errors the tunnel handler raises, so the scripted answer cannot drift from production.
    let cases = [
        to_response(ControlPlaneError::NotFound {
            resource: "herdr-bxo: no such workload; declared workloads: herdr-box".to_owned(),
        }),
        to_response(ControlPlaneError::Tunnel(TunnelRefusal::NotVmService)),
        to_response(ControlPlaneError::Tunnel(TunnelRefusal::PortNotDeclared {
            declared: vec![ListenPort::new(2222).expect("non-zero port")],
        })),
        to_response(ControlPlaneError::Tunnel(TunnelRefusal::NoRunningInstance {
            workload: WorkloadId::new("herdr-bxo").expect("valid id"),
            observed: vec![AllocState::Terminated],
        })),
        to_response(ControlPlaneError::Tunnel(TunnelRefusal::AllocNotRunning)),
        to_response(ControlPlaneError::Tunnel(TunnelRefusal::GuestRefused)),
    ];
    for (status, body) in cases {
        let status = status.as_u16();
        let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
        plane.on(
            "GET",
            "/v1/workloads/:id/tunnel",
            Answer::Json { status, body: serde_json::to_string(&body).expect("the body") },
        );
        let args = TunnelArgs {
            workload: WorkloadId::new("herdr-bxo").expect("valid id"),
            port: ListenPort::new(22).expect("non-zero port"),
            alloc: None,
            config_path: plane.config_path(),
        };
        let (_stdin_peer, stdin) = tokio::io::duplex(1024);
        let (stdout, mut stdout_peer) = tokio::io::duplex(1024);
        let task = tokio::spawn(async move { tunnel(args, stdin, stdout).await });
        let result = match tokio::time::timeout(BOUND, task).await.expect("the tunnel ends") {
            Ok(result) => result,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => panic!("tunnel task: {e}"),
        };
        let mut printed = Vec::new();
        stdout_peer.read_to_end(&mut printed).await.expect("read stdout");

        let err = result.expect_err("a refusal ends the verb with an error");
        assert_eq!(err.to_string(), body.message, "{status}: the server's message, verbatim");
        match err {
            CliError::Tunnel {
                source: TunnelCliError::Refused { status: seen, body: seen_body },
            } => {
                assert_eq!(seen, status);
                assert_eq!(seen_body.error, body.error);
                assert_eq!(seen_body.message, body.message);
            }
            other => panic!("{status}: expected CliError::Tunnel(Refused), got {other:?}"),
        }
        assert!(printed.is_empty(), "{status}: stdout is empty on a refusal, got {printed:?}");
        let requests = plane.requests();
        assert_eq!(requests.len(), 1, "one request reaches the control plane: {requests:?}");
        assert_eq!(
            (requests[0].method.as_str(), requests[0].path.as_str()),
            ("GET", "/v1/workloads/herdr-bxo/tunnel"),
        );
    }
}

fn tunnel_args(plane: &ScriptedControlPlane) -> TunnelArgs {
    TunnelArgs {
        workload: WorkloadId::new("herdr-box").expect("valid id"),
        port: ListenPort::new(22).expect("non-zero port"),
        alloc: None,
        config_path: plane.config_path(),
    }
}

/// A2: end of stdin reaches the connection as one `HALF_CLOSE` after the data.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn end_of_stdin_is_sent_to_the_connection_as_half_close() {
    use tokio::io::AsyncReadExt as _;

    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on(
        "GET",
        "/v1/workloads/:id/tunnel",
        Answer::Upgrade(UpgradeScript::EndAfterHalfClose { end: TunnelEnd::Completed }),
    );
    let (stdout, mut stdout_peer) = tokio::io::duplex(1024);

    let result = tokio::time::timeout(BOUND, tunnel(tunnel_args(&plane), &b"hello"[..], stdout))
        .await
        .expect("the session ends");

    assert!(result.is_ok(), "the session ends END(Completed): {result:?}");
    assert_eq!(
        plane.client_tunnel_frames(),
        vec![TunnelFrame::Data(Bytes::from_static(b"hello")), TunnelFrame::HalfClose],
        "stdin's bytes, then exactly one HALF_CLOSE at end of input"
    );
    let mut printed = Vec::new();
    stdout_peer.read_to_end(&mut printed).await.expect("stdout closes");
    assert!(printed.is_empty());
}

/// A2: the two directions are independent: a stdin that never yields does not stall what the
/// connection sends to stdout.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn a_silent_stdin_does_not_stall_what_the_connection_sends_to_stdout() {
    use tokio::io::AsyncReadExt as _;

    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on(
        "GET",
        "/v1/workloads/:id/tunnel",
        Answer::Upgrade(UpgradeScript::SendThenEnd {
            frames: vec![TunnelFrame::Data(Bytes::from_static(b"banner\n"))],
            end: TunnelEnd::Completed,
        }),
    );
    let (_stdin_peer, stdin) = tokio::io::duplex(64); // never written, never closed
    let (stdout, mut stdout_peer) = tokio::io::duplex(1024);

    let result = tokio::time::timeout(BOUND, tunnel(tunnel_args(&plane), stdin, stdout))
        .await
        .expect("the session ends although stdin is silent");

    assert!(result.is_ok(), "the session ends END(Completed): {result:?}");
    let mut printed = Vec::new();
    stdout_peer.read_to_end(&mut printed).await.expect("stdout closes");
    assert_eq!(printed, b"banner\n", "the connection's bytes reach stdout verbatim");
}

/// A1: a connection that ends after 101 with no `END` is a lost connection, not a clean ending.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn a_scripted_upgrade_then_drop_maps_to_connection_lost() {
    use tokio::io::AsyncReadExt as _;

    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("GET", "/v1/workloads/:id/tunnel", Answer::Upgrade(UpgradeScript::DropAfter101));
    let (_stdin_peer, stdin) = tokio::io::duplex(64);
    let (stdout, mut stdout_peer) = tokio::io::duplex(1024);

    let result = tokio::time::timeout(BOUND, tunnel(tunnel_args(&plane), stdin, stdout))
        .await
        .expect("the session ends");

    assert!(
        matches!(result, Err(CliError::Tunnel { source: TunnelCliError::ConnectionLost })),
        "a drop with no END is ConnectionLost: {result:?}"
    );
    let mut printed = Vec::new();
    stdout_peer.read_to_end(&mut printed).await.expect("stdout closes");
    assert!(printed.is_empty());
}
