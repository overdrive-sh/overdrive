//! Shared helpers of the operator-tunnel lanes (feature `operator-tcp-tunnel`):
//! one deployed VM Service whose guest runs the `tunnel-peer` listener, the
//! injected-stdio harness around `commands::tunnel::tunnel`, and the node-state
//! universes the teardown and no-new-listener scenarios compare.
//!
//! **Driving shape.** Every scenario calls the CLI library surface
//! (`commands::tunnel::tunnel(args, stdin, stdout)`, contract C1) directly with
//! `tokio::io::duplex` halves as stdin and stdout and a `config_path` naming
//! the trust triple a real in-process `overdrive serve` wrote. No subprocess
//! (`crates/overdrive-cli/CLAUDE.md`). The server is the production
//! composition (`serve_fixture::serve` over the host dataplane, the real
//! guest-flow owner, a real Cloud Hypervisor guest); nothing in the tests
//! installs a rule, a listener or a route of its own.
//!
//! **Failure surfacing.** A stdio helper whose peer end broke first asks the
//! tunnel task why (`TunnelRun::explain`): when the task panicked, that panic
//! is the failure, so a not-yet-implemented client reads as itself and not as
//! a `BrokenPipe` of the harness.

#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]
#![allow(dead_code, reason = "each tunnel lane module uses the subset it needs")]
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use overdrive_cli::commands::tunnel::{TunnelArgs, TunnelCliError, tunnel};
use overdrive_cli::http_client::{ApiClient, CliError};
use overdrive_control_plane::api::ErrorBody;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::net::ListenPort;
use overdrive_testing::guest_app::{GUEST_PEER_GUEST_PATH, tunnel_peer};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::task::JoinHandle;

use super::vm_walking_skeleton::write_toml;
use super::vsock_support::{LANE_VM_MEMORY_BYTES, Lane, console_of};

/// The one declared TCP listener the tunnel Services of these lanes carry.
pub(super) const TUNNEL_PORT: u16 = 2222;

/// A Service reaches Running and its guest listener binds within this.
pub(super) const RUNNING_BOUND: Duration = Duration::from_secs(120);

/// One stdio operation of a session completes within this.
pub(super) const IO_BOUND: Duration = Duration::from_secs(60);

/// The failure a Service stop that leaves the open tunnel not ended with
/// `AllocationEnded` reports, whichever way it goes wrong (hang, other cause,
/// clean close).
pub(super) const STOP_NOT_ENDED: &str =
    "a Service stop did not end the open tunnel with AllocationEnded";

/// The operator-observable bound on a teardown (feature-delta C6): an open
/// tunnel ends within ten seconds of the Service stop reaching Terminated.
pub(super) const END_BOUND: Duration = Duration::from_secs(10);

/// The pipe capacity of a stdio half that must exert backpressure.
pub(super) const SMALL_PIPE: usize = 64 * 1024;

/// The tunnel verb's pipe handles and result.
pub(super) struct TunnelRun {
    to_guest: DuplexStream,
    from_guest: DuplexStream,
    join: Option<JoinHandle<Result<(), CliError>>>,
}

impl TunnelRun {
    /// Starts `commands::tunnel::tunnel` on a task with injected stdio of
    /// `pipe_capacity` bytes per half.
    pub(super) fn open(
        cfg: &Path,
        workload: &str,
        port: u16,
        alloc: Option<&AllocationId>,
        pipe_capacity: usize,
    ) -> Self {
        let args = TunnelArgs {
            workload: WorkloadId::new(workload).expect("a valid workload id"),
            port: ListenPort::new(port).expect("a non-zero port"),
            alloc: alloc.cloned(),
            config_path: cfg.to_path_buf(),
        };
        let (to_guest, stdin) = tokio::io::duplex(pipe_capacity);
        let (stdout, from_guest) = tokio::io::duplex(pipe_capacity);
        let join = tokio::spawn(async move { tunnel(args, stdin, stdout).await });
        Self { to_guest, from_guest, join: Some(join) }
    }

    /// Splits into the stdin writer, the stdout reader and the result handle,
    /// for scenarios that drive the two directions from separate tasks.
    pub(super) fn into_parts(
        self,
    ) -> (DuplexStream, DuplexStream, JoinHandle<Result<(), CliError>>) {
        (self.to_guest, self.from_guest, self.join.expect("the tunnel task has not been awaited"))
    }

    /// Why a stdio operation failed: the tunnel task's own panic when it has
    /// one, otherwise the operation's error with the task's result.
    pub(super) async fn explain(&mut self, what: &str, error: String) -> ! {
        let Some(join) = self.join.take() else {
            panic!("stdio {what} failed: {error}");
        };
        let ended = tokio::time::timeout(Duration::from_secs(5), join).await.unwrap_or_else(|_| {
            panic!("stdio {what} failed: {error}; the tunnel is still running")
        });
        let result = propagate(ended);
        panic!("stdio {what} failed: {error}; the tunnel ended first with {result:?}");
    }

    /// Writes `bytes` to the tunnel's stdin.
    pub(super) async fn write_all(&mut self, bytes: &[u8]) {
        let wrote = tokio::time::timeout(IO_BOUND, self.to_guest.write_all(bytes))
            .await
            .unwrap_or_else(|_| {
                panic!("writing {} bytes to stdin did not complete in {IO_BOUND:?}", bytes.len())
            });
        if let Err(e) = wrote {
            self.explain("write to stdin", e.to_string()).await;
        }
    }

    /// Ends the tunnel's stdin (the operator's end of input).
    pub(super) async fn end_stdin(&mut self) {
        if let Err(e) = self.to_guest.shutdown().await {
            self.explain("end of stdin", e.to_string()).await;
        }
    }

    /// Reads exactly `n` bytes of the tunnel's stdout.
    pub(super) async fn read_exactly(&mut self, n: usize) -> Vec<u8> {
        let mut buf = vec![0u8; n];
        let read = tokio::time::timeout(IO_BOUND, self.from_guest.read_exact(&mut buf))
            .await
            .unwrap_or_else(|_| {
                panic!("reading {n} bytes from stdout did not complete in {IO_BOUND:?}")
            });
        match read {
            Ok(_) => buf,
            Err(e) => self.explain("read from stdout", e.to_string()).await,
        }
    }

    /// Reads one `\n`-terminated line of the tunnel's stdout (without the `\n`).
    pub(super) async fn read_line(&mut self) -> String {
        let mut line = Vec::new();
        loop {
            let byte = self.read_exactly(1).await[0];
            if byte == b'\n' {
                return String::from_utf8_lossy(&line).into_owned();
            }
            line.push(byte);
        }
    }

    /// Whether stdout delivers nothing within `quiet` (no byte and no end).
    pub(super) async fn stdout_stays_quiet(&mut self, quiet: Duration) -> bool {
        let mut byte = [0u8; 1];
        tokio::time::timeout(quiet, self.from_guest.read(&mut byte)).await.is_err()
    }

    /// Waits for the tunnel's result within `bound`, then drains what stdout
    /// still holds. A panic of the task is propagated as the failure.
    pub(super) async fn outcome(self, bound: Duration) -> (Result<(), CliError>, Vec<u8>) {
        self.outcome_named(bound, "the tunnel did not end").await
    }

    /// [`Self::outcome`] whose bound-expiry failure reads `{failure} (within
    /// {bound})`: `failure` names the semantic fact the caller expected (for
    /// instance the Service stop not ending the tunnel), so a stall elsewhere
    /// never reads as that fact.
    pub(super) async fn outcome_named(
        mut self,
        bound: Duration,
        failure: &str,
    ) -> (Result<(), CliError>, Vec<u8>) {
        let join = self.join.take().expect("the tunnel task has not been awaited");
        let joined = tokio::time::timeout(bound, join)
            .await
            .unwrap_or_else(|_| panic!("{failure} (within {bound:?})"));
        let result = propagate(joined);
        let mut rest = Vec::new();
        tokio::time::timeout(IO_BOUND, self.from_guest.read_to_end(&mut rest))
            .await
            .unwrap_or_else(|_| panic!("stdout did not reach its end after the tunnel ended"))
            .expect("read the rest of stdout");
        (result, rest)
    }
}

/// The task's result; a panic inside it is re-raised as the caller's own.
pub(super) fn propagate<T>(joined: Result<T, tokio::task::JoinError>) -> T {
    match joined {
        Ok(value) => value,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => panic!("the tunnel task was cancelled: {e}"),
    }
}

/// The typed refusal of a tunnel that never reached `101`.
///
/// # Panics
///
/// When the result is anything else.
pub(super) fn expect_refused(result: Result<(), CliError>) -> (u16, ErrorBody) {
    match result {
        Err(CliError::Tunnel { source: TunnelCliError::Refused { status, body } }) => {
            (status, body)
        }
        other => panic!("expected a refusal before 101, got {other:?}"),
    }
}

/// The server-reported cause of a session that ended with an `END` frame.
///
/// # Panics
///
/// When the result is anything else.
pub(super) fn expect_ended(
    result: Result<(), CliError>,
) -> overdrive_control_plane::tunnel::wire::TunnelEnd {
    match result {
        Err(CliError::Tunnel { source: TunnelCliError::Ended { cause } }) => cause,
        other => panic!("expected a session ended with a cause, got {other:?}"),
    }
}

/// Asserts the session ended with exactly `want`. Every other outcome (a
/// different cause, a clean `Ok`, another error) fails with the one stable
/// message `failure`, followed by the observed outcome.
///
/// # Panics
///
/// When the result is not an `Ended` session carrying `want`.
pub(super) fn assert_ended_with(
    result: &Result<(), CliError>,
    want: overdrive_control_plane::tunnel::wire::TunnelEnd,
    failure: &str,
) {
    let got = match result {
        Err(CliError::Tunnel { source: TunnelCliError::Ended { cause } }) => Some(*cause),
        _ => None,
    };
    assert!(got == Some(want), "{failure}: observed {result:?}");
}

/// Every listening TCP socket the node has (IPv4 and IPv6), as `file:local`.
pub(super) fn listening_sockets() -> BTreeSet<String> {
    tcp_table(|state, _local, _remote| state == "0A")
}

/// The established TCP sockets that have `port` as their local or remote port
/// (the connections to and from `overdrive serve`'s endpoint).
pub(super) fn established_with_port(port: u16) -> BTreeSet<String> {
    let suffix = format!(":{port:04X}");
    tcp_table(|state, local, remote| {
        state == "01" && (local.ends_with(&suffix) || remote.ends_with(&suffix))
    })
}

fn tcp_table(keep: impl Fn(&str, &str, &str) -> bool) -> BTreeSet<String> {
    let mut rows = BTreeSet::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = std::fs::read_to_string(file)
            .unwrap_or_else(|e| panic!("precondition: read {file}: {e}"));
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if let (Some(local), Some(remote), Some(state)) =
                (fields.get(1), fields.get(2), fields.get(3))
                && keep(state, local, remote)
            {
                rows.insert(format!("{file} {local} {remote}"));
            }
        }
    }
    rows
}

/// The port `overdrive serve` listens on, from the trust triple's endpoint.
pub(super) fn serve_port(cfg: &Path) -> u16 {
    let client = ApiClient::from_config(cfg).expect("the trust triple loads");
    client.base_url().port_or_known_default().expect("the endpoint names a port")
}

/// Waits until no established connection names `port`, within `bound`.
pub(super) async fn wait_no_established(port: u16, bound: Duration) -> BTreeSet<String> {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let open = established_with_port(port);
        if open.is_empty() || tokio::time::Instant::now() >= deadline {
            return open;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The VM Service TOML: `replicas` instances of `args` as the guest command,
/// one declared TCP listener per entry of `listeners`.
fn service_toml(lane: &Lane, id: &str, replicas: u32, listeners: &[u16], args: &[&str]) -> String {
    use std::fmt::Write as _;
    let args_toml = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(", ");
    let mut body = format!(
        "[service]\nid = \"{id}\"\nreplicas = {replicas}\n\n[vm]\ncommand = \"{GUEST_PEER_GUEST_PATH}\"\n\
         args = [{args_toml}]\nkernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\ncpu = \"500m\"\n\
         memory = \"{LANE_VM_MEMORY_BYTES}B\"\n",
        lane.kit.kernel_path.display(),
        lane.image.rootfs.display(),
    );
    for port in listeners {
        write!(&mut body, "\n[[listener]]\nport = {port}\nprotocol = \"tcp\"\n")
            .expect("write listener TOML to a String");
    }
    body
}

/// Deploys a VM Service through the operator verb and returns its id.
pub(super) async fn deploy_service(
    lane: &Lane,
    id: &str,
    replicas: u32,
    listeners: &[u16],
    args: &[&str],
) -> String {
    let body = service_toml(lane, id, replicas, listeners, args);
    let spec = write_toml(lane.server_tmp.path(), &format!("{id}.toml"), &body);
    overdrive_cli::commands::deploy::deploy(overdrive_cli::commands::deploy::DeployArgs {
        spec,
        config_path: lane.cfg(),
    })
    .await
    .unwrap_or_else(|e| panic!("deploy Service {id}: {e}"))
    .workload_id
}

/// Deploys a one-instance Service whose guest is the `tunnel-peer` listener
/// on [`TUNNEL_PORT`] (tag = `id`), and waits until its allocation is Running
/// and the guest has bound the port.
pub(super) async fn deploy_peer(lane: &Lane, id: &str) -> AllocationId {
    deploy_service(lane, id, 1, &[TUNNEL_PORT], &["tunnel-peer", &TUNNEL_PORT.to_string(), id])
        .await;
    let alloc = lane.running_alloc(id, RUNNING_BOUND).await;
    wait_listening(lane, &alloc, TUNNEL_PORT).await;
    alloc
}

/// Waits until the guest of `alloc` printed that it bound `port`.
pub(super) async fn wait_listening(lane: &Lane, alloc: &AllocationId, port: u16) {
    let needle = format!("{}{port}", tunnel_peer::LISTENING_PREFIX);
    lane.wait_console(alloc, RUNNING_BOUND, |c| c.contains(&needle))
        .await
        .unwrap_or_else(|c| panic!("the guest listener did not bind {port}:\n{c}"));
}

/// The per-connection lines the guest of `alloc` has printed.
pub(super) fn conn_lines(alloc: &AllocationId) -> Vec<String> {
    console_of(alloc)
        .lines()
        .filter_map(|l| l.find(tunnel_peer::CONN_PREFIX).map(|at| l[at..].trim().to_owned()))
        .collect()
}

/// The path of the operator config of `lane`.
pub(super) fn cfg_of(lane: &Lane) -> PathBuf {
    lane.cfg()
}
