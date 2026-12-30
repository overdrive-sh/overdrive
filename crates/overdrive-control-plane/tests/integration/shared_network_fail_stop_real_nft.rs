//! The server halves of the shared guest-network fail-stop under a real host
//! fault (GH #295; ADR-0124, D-295-R15, D-295-R17; moved from the CLI's
//! `serve_lifetime_fail_stop`): the retained shared-network supervisor's typed
//! [`ServeShutdownRequest`] reaches the process owner on
//! [`ServerHandle::shutdown_requested`], and a loss the supervisor repairs
//! never produces one.
//!
//! # How it drives
//!
//! Each test calls `run_server(config, NodeAdapters::host(..))` over the host
//! dataplane and the real cgroupfs, the composition `overdrive serve` runs,
//! with the hermetic `SimKek` as the only replacement (the kernel keyring
//! refuses a cold boot). It reads the supervisor's request only through
//! `ServerHandle::shutdown_requested()`. The owner of the process lifetime
//! (the CLI's `ServeLifetime`) is not involved: its precedence, outer bound and
//! exit status are the CLI's own contracts.
//!
//! # The fault is real host state
//!
//! * Fail-stop: while no allocation holds a capability record, the one owned
//!   prerouting rule of the shared IPv4 intercept program (`table ip
//!   overdrive-mtls`) whose TPROXY target is the leg-C listener is rewritten to
//!   a different listener port through the netlink adapter's conditional
//!   replace. A present program whose target differs from the recorded one is
//!   never rewritten (S19-A), so every repair is refused until the five-second
//!   recovery deadline, when the supervisor sends `RecoveryDeadlineExceeded`
//!   for component `IpRules`. The worker's shared guard deletes only its
//!   recorded identity, so the retargeted program is deleted afterwards only
//!   while the kernel still carries exactly the retargeted identity.
//! * Repaired loss: deleting the whole table is a loss the supervisor repairs
//!   (D-295-R15) by recreating the program at the recorded targets.
//!
//! The only real-time waits are harness bounds: boot readiness, a healthy
//! baseline window spanning one one-second audit, the supervisor's own
//! detection and deadline, and the repair window.
//!
//! CONTRACT_SHAPE: bounded-change.

#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::too_many_lines,
    reason = "real-host proof fixture: fail-fast diagnostics"
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use overdrive_control_plane::{NodeAdapters, ServerConfig, ServerHandle, run_server};
use overdrive_core::guest_network::{
    ServeShutdownRequest, SharedGuestNetworkComponent, SharedGuestNetworkFailStopCause,
};
use overdrive_core::guest_transport::NodeVsockPortConfig;
use overdrive_host::RealCgroupFs;
use overdrive_netlink::nft::{self, SharedIpInterceptIdentity};
use overdrive_sim::adapters::SimKek;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::default_staging_root;
use serde_json::Value;
use serial_test::serial;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

const SHARED_IPV4_INTERCEPT_TABLE: &str = "overdrive-mtls";
const SHARED_IPV4_PREROUTING_CHAIN: &str = "prerouting";
/// Pinned supervisor evidence emitted immediately before the typed request.
const SUPERVISOR_FAIL_STOP_EVENT: &str = "guest_network.shared_owner_fail_stop";
const SUPERVISOR_FAIL_STOP_CLEANUP: &str = "abandoned_to_shutdown";
const UNHEALTHY_EVENT: &str = "guest_network.shared_owner_unhealthy";
const RETRY_EVENT: &str = "guest_network.shared_owner_retry";
const RESTORED_EVENT: &str = "guest_network.shared_owner_restored";
/// Harness bound for the real composition to boot.
const BOOT_BOUND: Duration = Duration::from_secs(90);
/// Pre-fault window spanning at least one one-second supervisor audit.
const HEALTHY_BASELINE_WINDOW: Duration = Duration::from_millis(1_500);
/// Bound for the supervisor's own 1 s detection plus 5 s repair deadline, with margin.
const REQUEST_DEADLINE: Duration = Duration::from_secs(20);
/// Real-time window after a repairable loss: the supervisor's 1 s detection plus its 5 s recovery
/// deadline, with margin. A loss that were not repaired would have requested shutdown inside it.
const REPAIR_OBSERVATION_WINDOW: Duration = Duration::from_secs(10);
/// How long the pending request is polled for after the repair window.
const PENDING_POLL: Duration = Duration::from_millis(200);
/// Drain bound of a graceful shutdown.
const DRAIN_BOUND: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
struct Captured {
    at: Duration,
    name: String,
    fields: BTreeMap<String, String>,
}

#[derive(Default)]
struct FieldVisitor {
    fields: BTreeMap<String, String>,
}

impl Visit for FieldVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.fields
            .insert(field.name().to_owned(), format!("{value:?}").trim_matches('"').to_owned());
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields.insert(field.name().to_owned(), value.to_owned());
    }
}

/// Records the supervisor's evidence events with their offset from the start of the test.
#[derive(Clone)]
struct Capture {
    start: Instant,
    events: Arc<Mutex<Vec<Captured>>>,
}

impl Capture {
    fn new() -> Self {
        Self { start: Instant::now(), events: Arc::new(Mutex::new(Vec::new())) }
    }

    fn snapshot(&self) -> Vec<Captured> {
        self.events.lock().expect("capture lock").clone()
    }

    fn count(&self, name: &str) -> usize {
        self.snapshot().iter().filter(|event| event.name == name).count()
    }

    /// The first event named `name` emitted at or after `since`.
    fn first_since(&self, name: &str, since: Duration) -> Option<Captured> {
        self.snapshot().into_iter().find(|event| event.name == name && event.at >= since)
    }

    fn render(&self) -> String {
        let mut out = String::new();
        for event in self.snapshot() {
            if [UNHEALTHY_EVENT, RETRY_EVENT, RESTORED_EVENT, SUPERVISOR_FAIL_STOP_EVENT]
                .contains(&event.name.as_str())
            {
                let _ = writeln!(
                    out,
                    "  +{:>6}ms {} {:?}",
                    event.at.as_millis(),
                    event.name,
                    event.fields
                );
            }
        }
        out
    }
}

impl<S: Subscriber> Layer<S> for Capture {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let mut visitor = FieldVisitor::default();
        event.record(&mut visitor);
        self.events.lock().expect("capture lock").push(Captured {
            at: self.start.elapsed(),
            name: event.metadata().name().to_owned(),
            fields: visitor.fields,
        });
    }
}

/// Runs `body` with the capture installed on a current-thread runtime, so the whole composition
/// emits into the thread-local default subscriber.
fn on_current_thread<F: std::future::Future>(capture: &Capture, body: F) -> F::Output {
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry()
            .with(capture.clone().with_filter(tracing_subscriber::filter::LevelFilter::INFO)),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current-thread proof runtime");
    let output = runtime.block_on(body);
    runtime.shutdown_background();
    output
}

fn observe_shared_ipv4_program() -> Option<SharedIpInterceptIdentity> {
    nft::observe_shared_ip_intercept().expect("observe the shared IPv4 intercept program")
}

/// A real `serve` composition (`run_server` over the host adapters) whose supervisor has audited
/// the shared network healthy across a baseline window.
async fn healthy_real_server(root: &std::path::Path, capture: &Capture) -> ServerHandle {
    let data_dir = root.join("data");
    let operator_config_dir = root.join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&operator_config_dir).expect("create config dir");
    let config = ServerConfig {
        bind: "127.0.0.1:0".parse().expect("loopback bind"),
        data_dir,
        operator_config_dir,
        vsock_ports: NodeVsockPortConfig::kernel_assigned(),
        ..ServerConfig::new()
    };
    overdrive_testing::forwarder_module::expect_forwarder_module();
    let adapters = NodeAdapters::host(
        &config,
        Arc::new(RealCgroupFs::new()),
        Arc::new(SimKek::for_boot()),
        1_048_576,
    )
    .expect("the host bundle opens its stores under the node's data_dir");
    let handle = tokio::time::timeout(BOOT_BOUND, run_server(config, adapters))
        .await
        .expect("the real composition boots within the harness bound")
        .expect("the real composition boots");
    assert!(
        observe_shared_ipv4_program().is_some(),
        "precondition: boot installed the shared IPv4 intercept program"
    );
    tokio::time::sleep(HEALTHY_BASELINE_WINDOW).await;
    assert_eq!(
        capture.count(UNHEALTHY_EVENT),
        0,
        "precondition: the shared network stays healthy across one audit before the fault\n{}",
        capture.render()
    );
    assert!(
        observe_shared_ipv4_program().is_some(),
        "precondition: the shared IPv4 intercept program survives the baseline window"
    );
    handle
}

/// Every TPROXY statement's target port in an `nft -j` listing, in listing order.
fn tproxy_ports(listing: &Value) -> Vec<u16> {
    let statements = listing
        .get("nftables")
        .and_then(Value::as_array)
        .expect("the nft JSON listing carries an `nftables` array")
        .iter()
        .filter_map(|entry| entry.get("rule"))
        .filter_map(|rule| rule.get("expr").and_then(Value::as_array))
        .flatten();
    statements
        .filter_map(|statement| statement.get("tproxy"))
        .map(|tproxy| {
            let port = tproxy.get("port").expect("a TPROXY statement names its target port");
            port.as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .or_else(|| port.as_str().and_then(|port| port.parse().ok()))
                .unwrap_or_else(|| panic!("unreadable TPROXY target port in the listing: {port}"))
        })
        .collect()
}

/// The recorded leg-C listener target, read from the kernel (a diagnostic read). The prerouting
/// chain carries exactly one TPROXY rule, the registered-destination diversion to leg C.
fn recorded_listener_target() -> u16 {
    let output = std::process::Command::new("nft")
        .args([
            "-j",
            "list",
            "chain",
            "ip",
            SHARED_IPV4_INTERCEPT_TABLE,
            SHARED_IPV4_PREROUTING_CHAIN,
        ])
        .output()
        .expect("run the diagnostic `nft -j list chain` read");
    assert!(
        output.status.success(),
        "`nft -j list chain ip {SHARED_IPV4_INTERCEPT_TABLE} {SHARED_IPV4_PREROUTING_CHAIN}` \
         failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let listing: Value =
        serde_json::from_slice(&output.stdout).expect("the nft JSON listing parses");
    let ports = tproxy_ports(&listing);
    let [leg_c] = ports.as_slice() else {
        panic!("expected exactly one TPROXY target (leg C) in the listing, found {ports:?}");
    };
    *leg_c
}

/// Asserts that `wrong` differs from `recorded` in exactly one owned prerouting rule.
fn one_differing_owned_rule(
    recorded: &SharedIpInterceptIdentity,
    wrong: &SharedIpInterceptIdentity,
) -> usize {
    let (recorded_tables, recorded_sets, recorded_prerouting, recorded_output) =
        recorded.normalized_parts();
    let (wrong_tables, wrong_sets, wrong_prerouting, wrong_output) = wrong.normalized_parts();
    assert_eq!(recorded_tables, wrong_tables, "the retarget keeps the table and chains");
    assert_eq!(recorded_sets, wrong_sets, "the retarget keeps the dynamic-set schemas");
    assert_eq!(recorded_output, wrong_output, "the retarget keeps every output rule");
    assert_eq!(
        recorded_prerouting.len(),
        wrong_prerouting.len(),
        "the retarget keeps the prerouting rule count"
    );
    let differing: Vec<usize> = recorded_prerouting
        .iter()
        .zip(&wrong_prerouting)
        .enumerate()
        .filter(|(_, (recorded, wrong))| recorded != wrong)
        .map(|(index, _)| index)
        .collect();
    let [index] = differing.as_slice() else {
        panic!(
            "the retarget must change exactly one owned rule; prerouting differs at {differing:?}"
        );
    };
    *index
}

/// A canonical wrong-target program the proof wrote over the recorded one. Dropping it deletes
/// the program only while the kernel still carries exactly that identity, so it never removes
/// state it did not write.
struct RetargetedSharedRule {
    wrong: SharedIpInterceptIdentity,
}

impl Drop for RetargetedSharedRule {
    fn drop(&mut self) {
        match nft::observe_shared_ip_intercept() {
            Ok(Some(current)) if current == self.wrong => {
                match nft::replace_shared_ip_intercept_atomically(Some(&self.wrong), None) {
                    Ok(()) => eprintln!(
                        "retarget cleanup: deleted the retargeted `ip \
                         {SHARED_IPV4_INTERCEPT_TABLE}` program"
                    ),
                    Err(error) => eprintln!(
                        "retarget cleanup: FAILED to delete the retargeted `ip \
                         {SHARED_IPV4_INTERCEPT_TABLE}` program: {error}"
                    ),
                }
            }
            Ok(Some(_)) => eprintln!(
                "retarget cleanup: left `ip {SHARED_IPV4_INTERCEPT_TABLE}` in place; it no \
                 longer carries the retargeted identity"
            ),
            Ok(None) => eprintln!(
                "retarget cleanup: nothing to delete; `ip {SHARED_IPV4_INTERCEPT_TABLE}` is absent"
            ),
            Err(error) => eprintln!(
                "retarget cleanup: left `ip {SHARED_IPV4_INTERCEPT_TABLE}` in place; observation \
                 failed: {error}"
            ),
        }
    }
}

/// Rewrites the owned leg-C rule of the shared IPv4 intercept program to a different listener
/// target and returns the guard that removes it afterwards.
fn retarget_one_owned_ipv4_rule() -> RetargetedSharedRule {
    let leg_c = recorded_listener_target();
    // The shared program carries no leg-F rule, so the leg-F port does not enter the identity.
    let recorded = SharedIpInterceptIdentity::for_listener_ports(leg_c, leg_c)
        .expect("canonical identity for the recorded listener targets");
    assert_eq!(
        observe_shared_ipv4_program().as_ref(),
        Some(&recorded),
        "precondition: the listed TPROXY targets (leg C {leg_c}) rebuild exactly the program the \
         adapter observes"
    );
    let wrong_leg_c = (1..=u16::MAX)
        .map(|step| leg_c.wrapping_add(step))
        .find(|port| *port != 0 && *port != leg_c)
        .expect("a non-zero listener target distinct from the recorded target");
    let wrong = SharedIpInterceptIdentity::for_listener_ports(leg_c, wrong_leg_c)
        .expect("canonical identity for the wrong leg-C target");
    let changed_rule = one_differing_owned_rule(&recorded, &wrong);
    nft::replace_shared_ip_intercept_atomically(Some(&recorded), Some(&wrong)).expect(
        "rewrite the owned leg-C rule to the wrong target (the conditional replace refuses \
         non-empty sets; this proof deploys nothing)",
    );
    let retarget = RetargetedSharedRule { wrong };
    eprintln!(
        "fault: rewrote `ip {SHARED_IPV4_INTERCEPT_TABLE}` {SHARED_IPV4_PREROUTING_CHAIN} rule \
         {changed_rule} from leg-C target 127.0.0.1:{leg_c} to 127.0.0.1:{wrong_leg_c}"
    );
    assert_eq!(
        observe_shared_ipv4_program().as_ref(),
        Some(&retarget.wrong),
        "the kernel carries exactly the retargeted program after the rewrite"
    );
    retarget
}

fn staging_root(prefix: &str) -> tempfile::TempDir {
    let root = default_staging_root();
    std::fs::create_dir_all(&root).expect("create the metal staging root");
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(root)
        .expect("proof tempdir on the metal staging root")
}

/// The shared-network supervisor's typed request reaches the process owner within the recovery
/// deadline when the real host rule it guards is lost and cannot be repaired: the request is
/// `RecoveryDeadlineExceeded` for component `IpRules`, preceded by the supervisor's own
/// fail-stop evidence.
///
/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[test]
#[serial(cgroup)]
fn the_real_nft_loss_reaches_the_shutdown_request_within_the_deadline() {
    let capture = Capture::new();
    on_current_thread(&capture, async {
        let root = staging_root("shared-network-fail-stop-");
        let mut handle = healthy_real_server(root.path(), &capture).await;
        let fault_at = capture.start.elapsed();
        let retarget = retarget_one_owned_ipv4_rule();

        let request = tokio::time::timeout(REQUEST_DEADLINE, handle.shutdown_requested())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "no shutdown request within {REQUEST_DEADLINE:?} of the retarget\n{}",
                    capture.render()
                )
            });

        let ServeShutdownRequest::SharedGuestNetwork(fail_stop) = &request;
        assert_eq!(
            fail_stop.cause,
            SharedGuestNetworkFailStopCause::RecoveryDeadlineExceeded,
            "the request names the exceeded recovery deadline: {request:?}"
        );
        assert_eq!(
            fail_stop.component,
            SharedGuestNetworkComponent::IpRules,
            "the request names the lost component: {request:?}"
        );
        let evidence = capture
            .snapshot()
            .into_iter()
            .find(|event| {
                event.name == SUPERVISOR_FAIL_STOP_EVENT
                    && event.fields.get("cleanup").map(String::as_str)
                        == Some(SUPERVISOR_FAIL_STOP_CLEANUP)
            })
            .unwrap_or_else(|| {
                panic!(
                    "the supervisor's fail-stop evidence precedes the request\n{}",
                    capture.render()
                )
            });
        assert!(
            evidence.at.saturating_sub(fault_at) <= REQUEST_DEADLINE,
            "the evidence arrived within the deadline of the retarget\n{}",
            capture.render()
        );

        // The server drains within the bound after the fail-stop request. The retargeted rule
        // and the staging root are released before the verdict, so a failed drain still cleans up.
        let drained = handle.shutdown(DRAIN_BOUND).await;
        drop(retarget);
        drop(root);
        drained.unwrap_or_else(|error| {
            panic!("the server drains within {DRAIN_BOUND:?} after the fail-stop request: {error}")
        });
    });
}

/// A loss the supervisor repairs never reaches the process owner: after the whole shared IPv4
/// intercept table is deleted the supervisor detects it as an `IpRules` failure, reports the
/// repair after detecting it, recreates the program at the recorded targets (the pre-fault
/// identity), emits no fail-stop, and `shutdown_requested` stays pending through the recovery
/// window.
///
/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[test]
#[serial(cgroup)]
fn a_repaired_shared_network_loss_never_requests_shutdown() {
    let capture = Capture::new();
    on_current_thread(&capture, async {
        let root = staging_root("shared-network-repaired-loss-");
        let mut handle = healthy_real_server(root.path(), &capture).await;
        let pre_fault = observe_shared_ipv4_program()
            .expect("precondition: boot installed the shared IPv4 intercept program");

        let lost_at = capture.start.elapsed();
        nft::delete_table(SHARED_IPV4_INTERCEPT_TABLE)
            .expect("delete the shared IPv4 intercept table");
        eprintln!(
            "fault +{}ms: deleted the whole `ip {SHARED_IPV4_INTERCEPT_TABLE}` table",
            lost_at.as_millis()
        );

        tokio::time::sleep(REPAIR_OBSERVATION_WINDOW).await;
        let request = tokio::time::timeout(PENDING_POLL, handle.shutdown_requested()).await;
        let unhealthy = capture.first_since(UNHEALTHY_EVENT, lost_at);
        let restored = capture.first_since(RESTORED_EVENT, lost_at);
        let program_after_window = observe_shared_ipv4_program();
        let trace = capture.render();

        assert!(
            request.is_err(),
            "a repaired loss leaves the shutdown request pending through the recovery window: \
             {request:?}\n{trace}"
        );
        assert_eq!(
            capture.count(SUPERVISOR_FAIL_STOP_EVENT),
            0,
            "the supervisor requests no fail-stop for a loss it repairs\n{trace}"
        );
        let ip_rules = format!("{:?}", SharedGuestNetworkComponent::IpRules);
        let unhealthy = unhealthy.unwrap_or_else(|| {
            panic!("the loss is detected: {UNHEALTHY_EVENT} was never emitted\n{trace}")
        });
        assert_eq!(
            unhealthy.fields.get("component").map(String::as_str),
            Some(ip_rules.as_str()),
            "the loss is detected as an IpRules failure\n{trace}"
        );
        let restored = restored.unwrap_or_else(|| {
            panic!("the repair is reported: {RESTORED_EVENT} was never emitted\n{trace}")
        });
        assert!(
            restored.at >= unhealthy.at,
            "the supervisor reports the repair after detecting the loss\n{trace}"
        );
        assert_eq!(
            program_after_window.as_ref(),
            Some(&pre_fault),
            "the program is repaired in place at the recorded targets (the pre-fault identity)\n{trace}"
        );

        handle.shutdown(DRAIN_BOUND).await.expect("a graceful shutdown after a repaired loss");
        drop(root);
    });
}
