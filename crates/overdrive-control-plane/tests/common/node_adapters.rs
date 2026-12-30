//! The driven-adapter bundles this crate's `serve` fixtures boot over
//! (GH #295: NO-OVERRIDE-SEAMS full scope, STORES-IN, PORTS-CONFIG,
//! FWD-PREREQ; feature-delta § *Composition*, "Driven adapters of
//! `run_server`", and its replacement table).
//!
//! `run_server(config, adapters)` and the supplied-owner path
//! `run_server_with_obs_and_driver(s)(config, boot, ..)` construct no driven
//! adapter; `ServerConfig` carries configuration only. So every fixture
//! starts from the one list of host adapters, `NodeAdapters::host(&config,
//! fs, kek)` — the composition `overdrive serve` runs, opened over the
//! fixture's own `data_dir` (the stores, the observation store and the CA
//! from STORES-IN) — and replaces by name only the fields it simulates. The
//! two helpers here are the replacements every non-VM fixture made before
//! the seams were removed, in one place so the fixtures cannot drift:
//!
//! - `boot.kek` — a hermetic `SimKek` (C1-AMEND: the kernel keyring refuses
//!   a cold boot);
//! - `boot.dataplane` — a `SimDataplaneComposer` over a `SimDataplane` with
//!   `host_ipv4` `127.0.0.1` (the former `dataplane_override:
//!   Some(SimDataplane)`; the replacement table's first row);
//! - `boot.mtls.intercept` / `boot.guest_dns` — `SimMtlsIntercept` /
//!   `SimGuestDnsFactory` (the adapters the fixtures passed to the former
//!   `ServerConfig::new(kek, intercept, dns)`).
//!
//! Everything else stays the host adapter: the clock is `SystemClock` (the
//! former `ServerConfig::new` default), the guest-flow seam is
//! `GuestFlowAdapter::host()` (the real flow and control listeners and the
//! real forwarder probe), the VM ports are the host pair with `Optional`
//! capability. A fixture that needs another clock, a scripted adapter or a
//! fault replaces that field itself after calling a helper.
//!
//! **Ports.** [`test_config`] sets `NodeVsockPortConfig::kernel_assigned()`,
//! so the real listeners bind kernel-assigned vsock ports; a fixture reads
//! them back (`ServerHandle::vsock_ports`), never assumes a number.
//!
//! **Lane prerequisite.** [`node_adapters`] (the composed path, which runs
//! the real phase-1 forwarder probe) first checks the loaded `ovd_fwd` is
//! this workspace's build (`overdrive_testing::forwarder_module`), so a
//! missing or foreign module fails as a lane prerequisite naming its step,
//! never as a boot regression. [`boot_adapters`] (the supplied-owner path,
//! whose supplied owner is a simulation that runs no forwarder probe) does
//! not.
//!
//! **Restart.** A fixture that boots twice over one `data_dir` shuts the
//! first server down and calls a helper again: `NodeAdapters::host` then
//! reopens the stores from disk, as a new process would (their
//! boot-validation walks run again), with a fresh `CaAdapters`. No fixture
//! carries a `StoreAdapters` clone across boots.
//!
//! `#[path]`-included into both test-binary roots (each `tests/*.rs` file is
//! its own crate root).

#![allow(dead_code, reason = "each test binary uses the subset it needs")]

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use overdrive_control_plane::{
    BootAdapters, GatewayAdapters, NodeAdapters, ServerConfig, ServerHandle, VmCapability,
    load_node_config,
};
use overdrive_core::ca::kek::KEK_LEN;
use overdrive_core::ca::root_key_envelope::KekId;
use overdrive_core::guest_transport::NodeVsockPortConfig;
use overdrive_core::traits::vmm::Vmm;
use overdrive_core::vm::beacon::BeaconIo;
use overdrive_gateway::ports::{GatewayClientMtlsFactory, GatewayRelay};
use overdrive_host::RealCgroupFs;
use overdrive_host::ca::PublicCertifiedKeyAeadCodec;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::vm_host_state::SimVmHostState;
use overdrive_sim::adapters::{SimDataplaneComposer, SimGuestDnsFactory, SimKek, SimMtlsIntercept};

/// The configuration every in-process fixture boots: `127.0.0.1:0`, the two
/// directories, kernel-assigned vsock listener ports, the `lo` / `lo`
/// dataplane interfaces (no veth pair is provisioned for them) and every
/// other field at `ServerConfig::new()`'s default.
#[must_use]
pub fn test_config(data_dir: PathBuf, operator_config_dir: PathBuf) -> ServerConfig {
    ServerConfig {
        bind: "127.0.0.1:0".parse::<SocketAddr>().expect("parse bind addr"),
        data_dir,
        operator_config_dir,
        dataplane: Some(super::dataplane_lo::lo_dataplane_config()),
        vsock_ports: NodeVsockPortConfig::kernel_assigned(),
        ..ServerConfig::new()
    }
}

/// The host bundle over `config` with the non-VM fixtures' simulations
/// (module docs), after the FWD-PREREQ check. For `run_server`.
///
/// # Panics
///
/// When the lane prerequisite does not hold, or the host bundle cannot open
/// its stores under `config.data_dir`.
#[must_use]
pub fn node_adapters(config: &ServerConfig) -> NodeAdapters {
    overdrive_testing::forwarder_module::expect_forwarder_module();
    let mut adapters = host_bundle(config);
    simulate_boot_edges(&mut adapters.boot);
    adapters
}

/// The same bundle as [`node_adapters`] but keeping the production
/// `HostDataplaneComposer` (the real `EbpfDataplane` and its veth pair) —
/// the former `dataplane_override: None` fixtures.
///
/// # Panics
///
/// As [`node_adapters`].
#[must_use]
pub fn node_adapters_with_host_dataplane(config: &ServerConfig) -> NodeAdapters {
    overdrive_testing::forwarder_module::expect_forwarder_module();
    let mut adapters = host_bundle(config);
    adapters.boot.mtls.intercept = Arc::new(SimMtlsIntercept::new());
    adapters.boot.guest_dns = Arc::new(SimGuestDnsFactory::default());
    adapters
}

/// The boot-wide group for the supplied-owner path
/// (`run_server_with_obs_and_driver(s)`): the host bundle's `boot` over
/// `config` with the non-VM fixtures' simulations and a `SimVmHostState`
/// (every supplied-owner fixture's boot reclamation read). A fixture that wires its
/// own observation store replaces `observation` (and must not have opened
/// the bundle's file itself: the bundle already opened it — use
/// `boot.observation` instead of wiring a second handle); the supplied
/// path's drivers and exec wiring are built over `boot.clock`.
///
/// # Panics
///
/// When the host bundle cannot open its stores under `config.data_dir`.
#[must_use]
pub fn boot_adapters(config: &ServerConfig) -> BootAdapters {
    let mut boot = host_bundle(config).boot;
    simulate_boot_edges(&mut boot);
    boot.vm_host_state = Arc::new(SimVmHostState::new());
    boot
}

fn host_bundle(config: &ServerConfig) -> NodeAdapters {
    NodeAdapters::host(
        config,
        Arc::new(RealCgroupFs::new()),
        Arc::new(SimKek::for_boot()),
        1_048_576,
    )
    .expect("the host bundle opens its stores under the fixture's data_dir")
}

fn simulate_boot_edges(boot: &mut BootAdapters) {
    boot.dataplane =
        Arc::new(SimDataplaneComposer::new(Arc::new(SimDataplane::new()), Ipv4Addr::LOCALHOST));
    boot.mtls.intercept = Arc::new(SimMtlsIntercept::new());
    boot.guest_dns = Arc::new(SimGuestDnsFactory::default());
}

/// The enabled gateway's driven adapters: the custody codec over a hermetic `SimKek` (the key
/// `overdrive-public-certified-key`), with the caller's client-mTLS factory and relay. The one
/// copy every control-plane fixture that enables the gateway composes.
#[must_use]
pub fn gateway_adapters(
    client_mtls: Arc<dyn GatewayClientMtlsFactory>,
    relay: Arc<dyn GatewayRelay>,
) -> GatewayAdapters {
    GatewayAdapters {
        certified_key_codec: Arc::new(PublicCertifiedKeyAeadCodec::new(Arc::new(
            SimKek::new().with(
                &KekId::new("overdrive-public-certified-key").expect("custody KEK id"),
                [0x5a; KEK_LEN],
            ),
        ))),
        client_mtls,
        relay,
    }
}

/// The operator-provided public key material the production serve flags name, written under
/// `dir`: a leaf for `hostname`, leaf-first chain at `api-origin-chain.pem`, PKCS#8 key at
/// `api-origin-key.pem` with mode 0600. Returns `(chain, key)`.
///
/// # Panics
///
/// When the files cannot be generated or written.
#[must_use]
pub fn write_public_key_files(dir: &Path, hostname: &str) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;
    let chain_path = dir.join("api-origin-chain.pem");
    let key_path = dir.join("api-origin-key.pem");
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("test key");
    let mut params =
        rcgen::CertificateParams::new(vec![hostname.to_owned()]).expect("certificate params");
    params.is_ca = rcgen::IsCa::NoCa;
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2100, 1, 1);
    let cert = params.self_signed(&key).expect("test certificate");
    std::fs::write(&chain_path, cert.pem()).expect("write certificate");
    std::fs::write(&key_path, key.serialize_pem()).expect("write private key");
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600))
        .expect("private-key mode");
    (chain_path, key_path)
}

/// `run_server(config, node_adapters(&config))`: the composed boot of a
/// non-VM fixture.
///
/// # Errors
///
/// What `run_server` returns.
///
/// # Panics
///
/// As [`node_adapters`].
pub async fn boot(
    config: ServerConfig,
) -> Result<overdrive_control_plane::ServerHandle, overdrive_control_plane::error::ControlPlaneError>
{
    let adapters = node_adapters(&config);
    overdrive_control_plane::run_server(config, adapters).await
}

/// The VM driver's driven ports a fixture supplies in place of the host pair.
/// The VMM and its beacon travel together (DG-4): a simulated VMM comes with the
/// simulated beacon coupled to it (or, for a boot that only needs the beacon
/// listener bound, the host beacon).
pub struct VmPorts {
    /// Replaces `vm.vmm`.
    pub vmm: Arc<dyn Vmm>,
    /// Replaces `vm.beacon`.
    pub beacon: Arc<dyn BeaconIo + Send + Sync>,
}

/// [`node_adapters`] with the VM driver's driven ports replaced by `ports`
/// (the one place in this test tree that replaces `vm.vmm` / `vm.beacon`).
/// A boot whose VMM is a double it constructed requires VM capability, as
/// `overdrive serve` does not: a failed VMM probe refuses the boot
/// (`vmm.probe`) instead of composing no `Vm` driver.
///
/// # Panics
///
/// As [`node_adapters`].
#[must_use]
pub fn node_adapters_with_vm(config: &ServerConfig, ports: VmPorts) -> NodeAdapters {
    let mut adapters = node_adapters(config);
    adapters.vm.vmm = ports.vmm;
    adapters.vm.beacon = ports.beacon;
    adapters.vm.capability = VmCapability::Required;
    adapters
}

/// Writes `body` as the node configuration file under a fresh tempdir, applies
/// it through the pub `load_node_config` over [`test_config`] (the test base
/// configuration, not the production `ServerConfig` default), then boots
/// `run_server` over [`node_adapters`]. Returns the running server with the
/// tempdir (`data` and `conf` beneath it).
///
/// # Panics
///
/// When the tempdir or the file cannot be written, when the file is refused
/// by the loader (a boot-fact test supplies a valid file), when the boot is
/// refused, or as [`node_adapters`].
pub async fn boot_with_node_file(body: &str) -> (ServerHandle, tempfile::TempDir) {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let node_file = tmp.path().join("node.toml");
    std::fs::write(&node_file, body).expect("write the node configuration file");
    let data_dir = tmp.path().join("data");
    let operator_config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create the data dir");
    std::fs::create_dir_all(&operator_config_dir).expect("create the operator config dir");
    let config = load_node_config(Some(&node_file), test_config(data_dir, operator_config_dir))
        .await
        .expect("the node configuration file loads");
    let adapters = node_adapters(&config);
    let handle = overdrive_control_plane::run_server(config, adapters)
        .await
        .expect("a valid node file boots");
    (handle, tmp)
}

/// The client builder trusting the CA the control plane wrote into the trust
/// triple's `local` context under `operator_config_dir`.
fn trust_triple_client_builder(operator_config_dir: &std::path::Path) -> reqwest::ClientBuilder {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    let text = std::fs::read_to_string(operator_config_dir.join(".overdrive").join("config"))
        .expect("read the trust triple");
    let doc: toml::Value = toml::from_str(&text).expect("parse the trust triple");
    let ca_b64 = doc
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|contexts| {
            contexts.iter().find(|c| c.get("name").and_then(toml::Value::as_str) == Some("local"))
        })
        .and_then(|context| context.get("ca"))
        .and_then(toml::Value::as_str)
        .expect("the local context carries a ca");
    let ca_pem = BASE64.decode(ca_b64).expect("base64 decode the ca");
    let cert = reqwest::Certificate::from_pem(&ca_pem).expect("parse the CA PEM");
    reqwest::Client::builder().add_root_certificate(cert).https_only(true).use_rustls_tls()
}

/// The client the operator config would build: HTTPS, trusting the CA the
/// control plane wrote into the trust triple under `operator_config_dir`.
/// It negotiates HTTP/2 where the server offers it.
pub fn client_trusting_the_trust_triple(operator_config_dir: &std::path::Path) -> reqwest::Client {
    trust_triple_client_builder(operator_config_dir).build().expect("build the client")
}

/// [`client_trusting_the_trust_triple`] restricted to HTTP/1.1: the operator-tunnel
/// route answers an upgrade only to HTTP/1.1.
pub fn http1_client_trusting_the_trust_triple(
    operator_config_dir: &std::path::Path,
) -> reqwest::Client {
    trust_triple_client_builder(operator_config_dir).http1_only().build().expect("build the client")
}
