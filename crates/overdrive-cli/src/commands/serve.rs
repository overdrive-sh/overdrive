//! `overdrive serve` — start the Phase 1 control-plane server.
//!
//! Wraps `overdrive_control_plane::run_server` into the CLI-facing shape:
//! the handler returns a [`ServeHandle`] whose `endpoint()` names the
//! actually-bound address (ephemeral port in tests) and whose
//! `shutdown()` drains in-flight connections before closing the listener.
//!
//! Per `crates/overdrive-cli/CLAUDE.md`, this is a plain `async fn` that
//! tests call directly. What happens after boot — the internal shutdown
//! request versus operator signals, the fail-stop outer bound, and the exit
//! status — is owned by [`crate::commands::serve_lifetime`], which `main.rs`
//! runs over the returned [`ServeHandle`].

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::error::ControlPlaneError;
use overdrive_control_plane::node_adapters::NodeAdapters;
use overdrive_control_plane::{
    BoundVsockPorts, ServerConfig, ServerHandle, load_node_config, run_server,
};
use overdrive_core::guest_network::ServeShutdownRequest;
use overdrive_core::id::PublicCertifiedKeyId;
use overdrive_core::traits::cgroup_fs::CgroupFs;
use overdrive_gateway::{
    GatewayConfig, GatewayConfigError, GatewayConfigField, ManualCertifiedKeyConfig,
};
use overdrive_host::RealCgroupFs;
use url::Url;

use crate::http_client::CliError;

/// Default drain deadline for `ServeHandle::shutdown`. In-flight
/// requests complete within this window; new connections are refused
/// immediately. The window matches the 5s assertion in the integration
/// tests and leaves headroom for realistic request shapes.
const DEFAULT_DRAIN_DEADLINE: Duration = Duration::from_secs(5);

/// Arguments to [`run`].
#[derive(Debug, Clone)]
pub struct ServeArgs {
    /// Socket address to bind the HTTPS listener. Use `127.0.0.1:0` in
    /// tests to request an ephemeral port.
    pub bind: SocketAddr,
    /// Storage root for the redb file and per-primitive libSQL files
    /// (ADR-0013 §5). The trust triple does NOT live here — see
    /// [`Self::config_dir`].
    pub data_dir: PathBuf,
    /// Operator-config base directory. The trust triple is written to
    /// `<config_dir>/.overdrive/config` so the operator CLI reads the
    /// same file the server writes (whitepaper §8, ADR-0019). The
    /// binary wrapper in `main.rs` defaults this via
    /// `commands::cluster::default_operator_config_dir()`; tests pass
    /// an explicit subdirectory of their `TempDir`.
    pub config_dir: PathBuf,
    /// The node configuration file (`--node-config`, ADR-0370): the only
    /// operator source of the node identity, dataplane and vsock listener
    /// ports. `None` reads no file and the node runs on the base
    /// configuration (ADR-0218 default vsock ports).
    pub node_config: Option<PathBuf>,
    /// Public-ingress gateway bind address (`--gateway-address`). The four
    /// gateway fields are all `None` (gateway disabled) or all `Some`.
    pub gateway_address: Option<Ipv4Addr>,
    /// Public-ingress gateway certified-key identity
    /// (`--gateway-certified-key-id`).
    pub gateway_certified_key_id: Option<PublicCertifiedKeyId>,
    /// Host-local leaf-first PEM certificate chain
    /// (`--gateway-certificate-chain`).
    pub gateway_certificate_chain: Option<PathBuf>,
    /// Host-local PKCS#8 private-key file (`--gateway-private-key`).
    pub gateway_private_key: Option<PathBuf>,
}

impl ServeArgs {
    /// Project the four gateway arguments onto the all-or-none gateway
    /// enablement: `Ok(None)` when all four are absent, `Ok(Some(..))` when
    /// all four are present, and `Err(PartialEnablement { missing })` for every
    /// other combination, `missing` listed in `Address, CertifiedKeyId,
    /// CertificateChainPath, PrivateKeyPath` order.
    ///
    /// # Errors
    ///
    /// [`GatewayConfigError::PartialEnablement`] for a partial set.
    pub fn gateway_config(&self) -> Result<Option<GatewayConfig>, GatewayConfigError> {
        match (
            self.gateway_address,
            self.gateway_certified_key_id.as_ref(),
            self.gateway_certificate_chain.as_ref(),
            self.gateway_private_key.as_ref(),
        ) {
            (None, None, None, None) => Ok(None),
            (Some(address), Some(id), Some(chain), Some(key)) => {
                let manual = ManualCertifiedKeyConfig::new(id.clone(), chain.clone(), key.clone());
                Ok(Some(GatewayConfig::new(address, manual)))
            }
            (address, id, chain, key) => {
                let present = [
                    (GatewayConfigField::Address, address.is_some()),
                    (GatewayConfigField::CertifiedKeyId, id.is_some()),
                    (GatewayConfigField::CertificateChainPath, chain.is_some()),
                    (GatewayConfigField::PrivateKeyPath, key.is_some()),
                ];
                let missing = present
                    .into_iter()
                    .filter(|(_, supplied)| !supplied)
                    .map(|(field, _)| field)
                    .collect();
                Err(GatewayConfigError::PartialEnablement { missing })
            }
        }
    }
}

/// Handle to a running control-plane server, owned by the CLI layer.
///
/// Wraps [`overdrive_control_plane::ServerHandle`] with the
/// CLI-specific URL shape returned by [`endpoint`]. Consumed by
/// [`shutdown`], which drains in-flight connections before closing the
/// listener.
///
/// [`endpoint`]: ServeHandle::endpoint
/// [`shutdown`]: ServeHandle::shutdown
#[derive(Debug)]
pub struct ServeHandle {
    inner: ServerHandle,
    endpoint: Url,
}

impl ServeHandle {
    /// The URL the server is actually listening on, including the
    /// ephemerally-resolved port when `bind` was `127.0.0.1:0`.
    #[must_use]
    pub const fn endpoint(&self) -> &Url {
        &self.endpoint
    }

    /// PORTS-CONFIG (ADR-0218): the ports this server's node-global vsock
    /// listeners bound, as `ServerHandle::vsock_ports` reports them.
    #[must_use]
    pub fn vsock_ports(&self) -> BoundVsockPorts {
        self.inner.vsock_ports()
    }

    /// Wait for the retained shared guest-network owner to request shutdown.
    pub async fn shutdown_requested(&mut self) -> ServeShutdownRequest {
        self.inner.shutdown_requested().await
    }

    /// Trigger graceful shutdown. In-flight requests complete within a
    /// 5-second deadline; new connections are refused immediately.
    /// Awaits the server task and every accepted connection's service to
    /// completion. On return, every store handle the node opened is released,
    /// qualified by the exposure documented on
    /// `overdrive_control_plane::ServerHandle::shutdown`.
    ///
    /// # Errors
    ///
    /// Returns the typed, one-shot mTLS owner result when authoritative
    /// userspace teardown does not converge. No public retry capability exists.
    pub async fn shutdown(self) -> Result<(), CliError> {
        self.inner
            .shutdown(DEFAULT_DRAIN_DEADLINE)
            .await
            .map_err(|source| CliError::ServerShutdown { source: Box::new(source) })
    }

    /// Killed mode of the serve lifetime port
    /// ([`crate::commands::serve_lifetime::ServeSignal::Kill`]): abandon the
    /// in-process `serve` owner without graceful drain or workload cleanup so
    /// a test can boot again against the unchanged durable directories. The
    /// lifetime owner is the only caller; see
    /// [`overdrive_control_plane::ServerHandle::kill_for_test`] for exactly
    /// which in-process cleanup still runs.
    #[cfg(feature = "integration-tests")]
    pub(crate) async fn kill_for_test(self) {
        let overdrive_control_plane::AbruptServerResidue { .. } = self.inner.kill_for_test().await;
    }
}

/// Start the Phase 1 control-plane server over the host adapters
/// (`NodeAdapters::host` with the production `SystemdCredsKeyring` KEK,
/// ADR-0063). A call of [`run_with_adapters`].
///
/// `nofile_soft` is the soft descriptor limit the binary entry read back after
/// raising it (ADR-0363).
///
/// # Errors
///
/// As [`run_with_adapters`].
#[expect(
    clippy::result_large_err,
    reason = "the bundle builder returns the boot's typed `ControlPlaneError` unboxed, as `run_server` does"
)]
pub async fn run(args: ServeArgs, nofile_soft: u64) -> Result<ServeHandle, CliError> {
    run_with_adapters(args, Arc::new(RealCgroupFs::new()), |config, fs| {
        NodeAdapters::host(
            config,
            fs,
            Arc::new(overdrive_host::ca::SystemdCredsKeyring::new()),
            nofile_soft,
        )
    })
    .await
}

/// Start the control-plane server over the adapters `adapters` builds
/// (NO-OVERRIDE-SEAMS, PROBE-ROOT-ENV; ADR-0219).
///
/// Builds the `ServerConfig` from `args` (`bind`, `data_dir`,
/// `operator_config_dir` = `config_dir`, the rest `ServerConfig::new()`), then,
/// in this order:
/// 0. applies the node configuration file named by `args.node_config`
///    ([`load_node_config`]); a refusal returns
///    [`CliError::NodeConfiguration`] before the probe, any store or any bind;
/// 1. probes `cgroup_fs` (ADR-0054); on `Err` emits `health.startup.refused`
///    (reason `cgroup_fs.probe`) and returns `CliError::ProbeRefused` —
///    `adapters` is never called, so a refused probe opens no store;
/// 2. calls `adapters(&config, cgroup_fs)` — the probed handle is the one
///    the bundle carries;
/// 3. `run_server(config, bundle)`.
///
/// # Errors
///
/// [`CliError::NodeConfiguration`] when the node configuration file is
/// unreadable or refused; [`CliError::ProbeRefused`] when the cgroupfs probe
/// fails;
/// [`CliError::Transport`] for every error of step 2 or 3 (a `ViewStoreBoot` or
/// `JournalBoot` error emits `health.startup.refused` first).
pub async fn run_with_adapters<F>(
    args: ServeArgs,
    cgroup_fs: Arc<dyn CgroupFs>,
    adapters: F,
) -> Result<ServeHandle, CliError>
where
    F: FnOnce(&ServerConfig, Arc<dyn CgroupFs>) -> Result<NodeAdapters, ControlPlaneError>,
{
    // The first operation: a partial `--gateway-*` set is refused before any
    // startup effect (probe, store open, bind).
    let gateway =
        args.gateway_config().map_err(|source| CliError::GatewayConfiguration { source })?;
    let requested_endpoint = format!("https://{}", args.bind);

    // The node configuration file is read next, still before any startup
    // effect: a refusal binds nothing and opens no store.
    let base = ServerConfig {
        bind: args.bind,
        data_dir: args.data_dir,
        operator_config_dir: args.config_dir,
        gateway,
        ..ServerConfig::new()
    };
    let config = load_node_config(args.node_config.as_deref(), base).await.map_err(|e| {
        CliError::NodeConfiguration { path: e.path, section: e.section, key: e.key, cause: e.cause }
    })?;

    // ADR-0054 § Composition root wiring — Earned-Trust probe, BEFORE the
    // bundle is built (so a refused probe opens no store) and before
    // `cgroup_preflight` (ADR-0028). The probed handle is the used handle.
    if let Err(probe_err) = cgroup_fs.probe().await {
        let cause = probe_err.to_string();
        tracing::error!(
            name: "health.startup.refused",
            target: "overdrive::health",
            reason = "cgroup_fs.probe",
            cause = %cause,
            adapter = cgroup_fs.kind(),
            "CgroupFs probe refused; composition root will not start worker subsystem"
        );
        return Err(CliError::ProbeRefused { cause });
    }

    let map_boot_error = |e: ControlPlaneError| {
        // ADR-0035 §5: a `ViewStore` boot failure surfaces as the typed
        // `ControlPlaneError::ViewStoreBoot`; branch on the variant, not on
        // `Display`, before mapping to `CliError::Transport`.
        if matches!(e, ControlPlaneError::ViewStoreBoot(_)) {
            tracing::error!(
                target: "overdrive::health",
                event = "health.startup.refused",
                cause = %e,
                "ViewStore boot failed; refusing to start"
            );
        }
        if matches!(e, ControlPlaneError::JournalBoot(_)) {
            tracing::error!(
                target: "overdrive::health",
                event = "health.startup.refused",
                cause = %e,
                "workflow journal boot failed; refusing to start"
            );
        }
        CliError::Transport {
            endpoint: requested_endpoint.clone(),
            cause: stripped_server_error(&e.to_string()),
        }
    };
    let bundle = adapters(&config, cgroup_fs).map_err(map_boot_error)?;
    let inner = run_server(config, bundle).await.map_err(map_boot_error)?;

    let bound = inner.local_addr().await.ok_or_else(|| CliError::Transport {
        endpoint: requested_endpoint.clone(),
        cause: "server bound but did not report a local address".to_owned(),
    })?;

    let endpoint = Url::parse(&format!("https://{bound}")).map_err(|e| CliError::Transport {
        endpoint: requested_endpoint,
        cause: format!("parse bound endpoint: {e}"),
    })?;

    Ok(ServeHandle { inner, endpoint })
}

/// Condense a `ControlPlaneError::Internal(...)` rendering into an
/// operator-facing string that still names the offending address.
/// Preserves the bind address token so the Display output remains
/// actionable (step 05-02 test `serve_run_bind_failure_returns_cli_error`
/// asserts the rendered message contains the occupied port).
fn stripped_server_error(msg: &str) -> String {
    // `ControlPlaneError::Internal` renders as `internal: bind
    // 127.0.0.1:PORT: <os-specific detail>`. Keep the full message —
    // the port is the load-bearing token; OS-specific detail ("Address
    // already in use", "permission denied") is actionable context.
    msg.trim_start_matches("internal: ").to_owned()
}

/// The refusals `serve` makes before it starts a server. Each test calls
/// [`run_with_adapters`] over a simulated cgroup filesystem and an adapters
/// builder that records whether it ran, so no listener, store or guest exists.
#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::doc_markdown,
    reason = "test code: `expect` names the broken precondition; CONTRACT_SHAPE is the contract-shape tag"
)]
mod refusals_before_the_server_starts {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use overdrive_sim::SimCgroupFs;
    use tempfile::TempDir;
    use tracing::field::{Field, Visit};
    use tracing::{Event, Subscriber};
    use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};
    use tracing_subscriber::registry::LookupSpan;

    use super::*;

    /// One structured event: its name and its fields rendered as text.
    #[derive(Debug, Clone)]
    struct EventRow {
        name: String,
        fields: std::collections::BTreeMap<String, String>,
    }

    #[derive(Default)]
    struct FieldText(std::collections::BTreeMap<String, String>);

    impl Visit for FieldText {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0
                .insert(field.name().to_owned(), format!("{value:?}").trim_matches('"').to_owned());
        }
        fn record_str(&mut self, field: &Field, value: &str) {
            self.0.insert(field.name().to_owned(), value.to_owned());
        }
    }

    #[derive(Clone, Default)]
    struct EventCollector(Arc<std::sync::Mutex<Vec<EventRow>>>);

    impl EventCollector {
        fn snapshot(&self) -> Vec<EventRow> {
            self.0.lock().expect("collector lock").clone()
        }
    }

    impl<S> Layer<S> for EventCollector
    where
        S: Subscriber + for<'a> LookupSpan<'a>,
    {
        fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
            let mut fields = FieldText::default();
            event.record(&mut fields);
            self.0
                .lock()
                .expect("collector lock")
                .push(EventRow { name: event.metadata().name().to_owned(), fields: fields.0 });
        }
    }

    /// The refusal of a boot that must not succeed.
    fn refusal(result: Result<ServeHandle, CliError>, what: &str) -> CliError {
        match result {
            Err(error) => error,
            Ok(_) => panic!("{what} must refuse the boot, but it started a server"),
        }
    }

    fn args(tmp: &TempDir, node_config: Option<PathBuf>) -> ServeArgs {
        let data_dir = tmp.path().join("data");
        let config_dir = tmp.path().join("conf");
        std::fs::create_dir_all(&data_dir).expect("create data dir");
        std::fs::create_dir_all(&config_dir).expect("create operator config dir");
        ServeArgs {
            bind: "127.0.0.1:0".parse().expect("parse bind"),
            data_dir,
            config_dir,
            node_config,
            gateway_address: None,
            gateway_certified_key_id: None,
            gateway_certificate_chain: None,
            gateway_private_key: None,
        }
    }

    /// Calls `run_with_adapters` with a probe that fails (`probe_fails`) or
    /// passes, and an adapters builder that records that it ran.
    #[expect(
        clippy::result_large_err,
        reason = "the builder returns the boot's typed `ControlPlaneError` unboxed, as `run_server` does"
    )]
    async fn refused_boot(
        args: ServeArgs,
        probe_fails: bool,
    ) -> (Result<ServeHandle, CliError>, bool) {
        let cgroup_fs = SimCgroupFs::new();
        if probe_fails {
            cgroup_fs.inject_round_trip_mismatch();
        }
        let builder_ran = Arc::new(AtomicBool::new(false));
        let ran = Arc::clone(&builder_ran);
        let result = run_with_adapters(args, Arc::new(cgroup_fs), move |_config, _fs| {
            ran.store(true, Ordering::SeqCst);
            Err(ControlPlaneError::internal("the adapters builder must not run", "refused boot"))
        })
        .await;
        (result, builder_ran.load(Ordering::SeqCst))
    }

    /// `serve` refuses to start when the cgroupfs probe fails: the typed
    /// `ProbeRefused` whose text names the probe, the `health.startup.refused`
    /// event naming the probe with the typed probe error as its `cause`, no
    /// preflight event, and the adapters builder never called.
    ///
    /// "Binds nothing" is the builder never running and the data directory
    /// staying empty: the only path from `run_with_adapters` to a listener, a
    /// store or the trust triple is the builder followed by `run_server`, so a
    /// trust-triple check here could not fail and is not made (D33).
    /// CONTRACT_SHAPE: unbounded-preservation (a refused boot starts nothing).
    #[tokio::test(flavor = "current_thread")]
    async fn serve_refuses_to_start_when_cgroup_fs_probe_fails() {
        let tmp = TempDir::new().expect("tempdir");
        let collector = EventCollector::default();
        let _trace_guard = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(collector.clone()),
        );

        let (result, builder_ran) = refused_boot(args(&tmp, None), true).await;

        let error = refusal(result, "a failed cgroupfs probe");
        assert!(
            matches!(error, CliError::ProbeRefused { .. }),
            "a failed cgroupfs probe must refuse the boot with CliError::ProbeRefused, not a \
             transport error: {error:?}"
        );
        let display = error.to_string();
        assert!(
            display.contains("CgroupFs probe refused") && display.contains("round-trip mismatch"),
            "the refusal must name the probe and carry the substrate cause so the operator sees \
             what was wrong with the filesystem surface: {display}"
        );
        let events = collector.snapshot();
        let refused: Vec<&EventRow> =
            events.iter().filter(|e| e.name == "health.startup.refused").collect();
        assert!(
            refused
                .iter()
                .any(|e| e.fields.get("reason").map(String::as_str) == Some("cgroup_fs.probe")),
            "the refusal must emit health.startup.refused with reason cgroup_fs.probe: {refused:?}"
        );
        assert!(
            refused.iter().any(|e| e
                .fields
                .get("cause")
                .is_some_and(|c| c.contains("CgroupFs probe round-trip mismatch"))),
            "the health.startup.refused event must carry the typed probe error as its `cause` \
             field, not a flattened string: {refused:?}"
        );
        let preflight = events.iter().find(|e| e.name.contains("preflight"));
        assert!(
            preflight.is_none(),
            "a refused probe must precede every preflight: saw {preflight:?}"
        );
        assert!(!builder_ran, "a refused probe must open no store: the adapters builder never ran");
        let data_entries =
            std::fs::read_dir(tmp.path().join("data")).expect("read the data dir").count();
        assert_eq!(data_entries, 0, "a refused probe opens no store under data_dir");
    }

    /// The node-file refusals; each refuses before the probe, any store or any
    /// bind. The probe is armed to fail, so a refusal that came after the probe
    /// would surface as `ProbeRefused` and fail the variant check.
    mod node_file {
        use super::*;

        async fn refused_by_node_file(body: &str) -> (CliError, bool, TempDir, PathBuf) {
            let tmp = TempDir::new().expect("tempdir");
            let node_file = tmp.path().join("node.toml");
            std::fs::write(&node_file, body).expect("write the node configuration file");
            refused_by_named_file(tmp, node_file).await
        }

        async fn refused_by_named_file(
            tmp: TempDir,
            node_file: PathBuf,
        ) -> (CliError, bool, TempDir, PathBuf) {
            let (result, builder_ran) =
                refused_boot(args(&tmp, Some(node_file.clone())), true).await;
            let error = refusal(result, "the node file");
            (error, builder_ran, tmp, node_file)
        }

        /// The refusal is the node file's (`NodeConfiguration`, not the armed
        /// probe's `ProbeRefused`) and the adapters builder, the only path to a
        /// store or a listener, never ran.
        fn assert_refused_before_anything_started(error: &CliError, builder_ran: bool, what: &str) {
            assert!(
                matches!(error, CliError::NodeConfiguration { .. }),
                "boot must be refused for {what} by the node file, before the probe: {error:?}"
            );
            assert!(!builder_ran, "boot must be refused for {what} before the adapters builder");
        }

        /// AC-3 (Sad): a `[vsock]` beacon port in the reserved range refuses
        /// boot, naming the file, the `[vsock]` section and the `beacon_port` key.
        /// CONTRACT_SHAPE: unbounded-preservation.
        #[tokio::test]
        async fn sad_a_reserved_vsock_port_refuses_boot_naming_the_section_and_key() {
            let (error, ran, _tmp, node_file) =
                refused_by_node_file("[vsock]\nbeacon_port = 80\n").await;
            assert_refused_before_anything_started(&error, ran, "a reserved [vsock] beacon_port");
            let text = error.to_string();
            assert!(
                text.contains(&format!("node configuration {}", node_file.display()))
                    && text.contains("invalid [vsock] section, key beacon_port"),
                "boot must be refused for a reserved [vsock] beacon_port, naming the file, the \
                 section and the key: {text}"
            );
        }

        /// AC-3 (Sad): an invalid `[node] id` refuses boot naming `[node]` and `id`.
        /// CONTRACT_SHAPE: unbounded-preservation.
        #[tokio::test]
        async fn sad_an_invalid_node_id_refuses_boot_naming_the_section_and_key() {
            let (error, ran, _tmp, _file) = refused_by_node_file("[node]\nid = \"edge 1\"\n").await;
            assert_refused_before_anything_started(&error, ran, "an invalid [node] id");
            let text = error.to_string();
            assert!(
                text.contains("invalid [node] section, key id"),
                "boot must be refused for an invalid [node] id, naming the section and key: {text}"
            );
        }

        /// AC-3 (Sad): a malformed `[dataplane]` section refuses boot naming `[dataplane]`.
        /// CONTRACT_SHAPE: unbounded-preservation.
        #[tokio::test]
        async fn sad_an_incomplete_dataplane_section_refuses_boot_naming_the_section() {
            let (error, ran, _tmp, _file) =
                refused_by_node_file("[dataplane]\nclient_iface = \"eth0\"\n").await;
            assert_refused_before_anything_started(
                &error,
                ran,
                "a [dataplane] section without backend_iface",
            );
            assert!(
                error.to_string().contains("invalid [dataplane] section"),
                "boot must be refused for a [dataplane] section without backend_iface, naming it: {error}"
            );
        }

        /// AC-3 (Sad): a named file that does not exist refuses boot and the
        /// error names the path, as "cannot be read" (not as a section fault).
        /// CONTRACT_SHAPE: unbounded-preservation.
        #[tokio::test]
        async fn sad_a_missing_node_file_refuses_boot_naming_the_path() {
            let tmp = TempDir::new().expect("tempdir");
            let missing = tmp.path().join("missing.toml");
            let (error, ran, _tmp, _file) = refused_by_named_file(tmp, missing.clone()).await;
            assert_refused_before_anything_started(&error, ran, "a named file that does not exist");
            let text = error.to_string();
            assert!(
                text.contains(&format!("node configuration {}: cannot be read", missing.display())),
                "boot must be refused for a named file that does not exist, naming the path: {text}"
            );
        }
    }
}
