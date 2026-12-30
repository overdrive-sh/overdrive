//! The production server booted inside a disposable guest of a Metal run.
//!
//! One [`GuestWorld`] is `run_server(config, NodeAdapters::host(..))` over the
//! real cgroupfs, the real dataplane and the real Cloud Hypervisor adapters.
//! Only the production KEK is replaced by the hermetic `SimKek`, as every
//! in-process `serve` fixture of this repository does. The boot asserts the KVM
//! substrate and the forwarder module first, so a test moved onto this world
//! cannot pass without a guest. The world keeps its data and config directories
//! across `GuestWorld::kill` and [`GuestWorld::shutdown`], so
//! [`GuestWorld::reboot`] starts a replacement server over the same persisted
//! state.
//!
//! A world must run on a multi-thread test runtime
//! (`#[tokio::test(flavor = "multi_thread")]`): its `Drop` shuts the server
//! down on a helper thread while the test thread waits, and the server's tasks
//! live on the test runtime, so a current-thread runtime cannot make progress
//! there. `boot_with` refuses a current-thread runtime.

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use overdrive_control_plane::{
    NodeAdapters, ServerConfig, ServerHandle, load_node_config, run_server,
};
use overdrive_core::guest_transport::NodeVsockPortConfig;
use overdrive_core::vm::config::{clone_index_dir, clone_staging_dir};
use overdrive_host::RealCgroupFs;
use overdrive_sim::adapters::SimKek;
use overdrive_testing::vm_fixture::default_staging_root;

/// A scratch directory on the reflink-capable staging root (never tmpfs: cloud-hypervisor disk I/O
/// needs `O_DIRECT`, which tmpfs cannot support).
///
/// # Panics
///
/// Panics when the staging root cannot hold a directory.
#[must_use]
pub fn staging_tempdir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(default_staging_root())
        .expect("tempdir on the shared reflink-capable staging root")
}

use crate::{CleanupObservation, PublicApi, assert_kvm_substrate, wait_until};

/// The shutdown deadline of one graceful stop of the server.
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(5);

/// The cgroup directory every workload allocation scope lives under.
pub const WORKLOAD_SCOPES: &str = "/sys/fs/cgroup/overdrive.slice/workloads.slice";

/// The directory the driver creates each allocation's run directory under.
pub const VM_RUN_ROOT: &str = "/run/overdrive/vm";

/// The descriptor budget the host bundle opens its flow adapter with.
const NOFILE_SOFT: u64 = 1_048_576;

/// Assert that `alloc_id`'s VM outlived the loss of its server.
///
/// The allocation scope and run directory are still on disk and the `cloud-hypervisor` process is
/// alive. A restart test calls this
/// between the loss and the reboot, so the reboot's reclamation is proven to have had a surviving VM
/// to reclaim. Assumes exactly one VM is booted, as in a guest of its own with one allocation.
pub fn assert_vm_survived_server_loss(alloc_id: &str) {
    assert!(
        Path::new(WORKLOAD_SCOPES).join(format!("{alloc_id}.scope")).exists(),
        "the scope of {alloc_id} must survive the loss of the server"
    );
    assert!(
        Path::new(VM_RUN_ROOT).join(alloc_id).exists(),
        "the run directory of {alloc_id} must survive the loss of the server"
    );
    let vmm_pid = overdrive_testing::vmm_process::find_cloud_hypervisor_pid();
    assert!(
        overdrive_testing::vmm_process::process_alive(vmm_pid),
        "the VMM of {alloc_id} (pid {vmm_pid}) must be alive after the loss of the server"
    );
}

/// What a boot is given beyond the production defaults.
#[derive(Default)]
pub struct BootOptions {
    /// Node configuration file body written to `<root>/node.toml` and applied
    /// through `load_node_config` (`None` = none).
    pub node_file: Option<String>,
    /// Receives the host adapters; may replace `vm.vmm` / `vm.beacon`. The
    /// world keeps it and applies it again on every [`GuestWorld::reboot`], so
    /// a replacement server is composed over the same driven ports.
    pub adapters: Option<AdapterAdjust>,
}

/// A seeding of the data directory before the first boot of one world.
pub type DataDirSeed =
    Arc<dyn Fn(PathBuf) -> futures::future::BoxFuture<'static, ()> + Send + Sync>;

/// An adjustment applied to the host adapters at every boot of one world.
pub type AdapterAdjust = Arc<dyn Fn(NodeAdapters) -> NodeAdapters + Send + Sync>;

/// One production composition inside a guest, with its retained directories.
pub struct GuestWorld {
    root: tempfile::TempDir,
    handle: Option<ServerHandle>,
    config_dir: PathBuf,
    data_dir: PathBuf,
    node_file: Option<PathBuf>,
    adjust: Option<AdapterAdjust>,
    api: PublicApi,
    cleanup: CleanupObservation,
}

impl GuestWorld {
    /// Compose the production server over the real adapters.
    ///
    /// Calls `assert_kvm_substrate()` and `expect_forwarder_module()` first.
    pub async fn boot() -> Self {
        Self::boot_with(BootOptions::default()).await
    }

    /// As [`Self::boot`], with `options` applied to the node file and the
    /// adapters.
    pub async fn boot_with(options: BootOptions) -> Self {
        Self::boot_seeded(options, None).await
    }

    /// As [`Self::boot_with`], with `seed` run once over the fresh data directory before the first
    /// server start (a reboot does not run it again). A fixture that must seed persisted state the
    /// production server then adopts (an external identity under the persisted CA) uses it.
    pub async fn boot_seeded(options: BootOptions, seed: Option<DataDirSeed>) -> Self {
        assert!(
            tokio::runtime::Handle::current().runtime_flavor()
                != tokio::runtime::RuntimeFlavor::CurrentThread,
            "a GuestWorld needs a multi-thread test runtime: its Drop shuts the server down \
             while the test thread waits",
        );
        assert_kvm_substrate();
        overdrive_testing::forwarder_module::expect_forwarder_module();
        // The Metal runner's umask (0027) would create the server's `data/vm`
        // chain `0750 root:root`, closed to the confined VMM gid; the
        // production process runs under the conventional 022.
        nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o022));
        // The serve data directory lives on the reflink-capable staging
        // filesystem: each per-launch rootfs clone is intra-filesystem.
        let root = tempfile::Builder::new()
            .prefix("guest-world-conformance-")
            .tempdir_in(default_staging_root())
            .expect("conformance directory on the staging filesystem");
        // The uid-dropped VMM (gid 4200) reaches its rootfs clone beneath this
        // directory, so it carries the traverse grant its staging root has.
        std::os::unix::fs::chown(root.path(), Some(0), Some(4200))
            .expect("grant the confined gid the conformance directory");
        tokio::fs::set_permissions(root.path(), Permissions::from_mode(0o710))
            .await
            .expect("traverse mode on the conformance directory");
        let data_dir = root.path().join("data");
        let config_dir = root.path().join("conf");
        tokio::fs::create_dir_all(&data_dir).await.expect("create the data dir");
        tokio::fs::create_dir_all(&config_dir).await.expect("create the operator config dir");
        let node_file = match options.node_file {
            Some(body) => {
                let path = root.path().join("node.toml");
                tokio::fs::write(&path, body).await.expect("write the node configuration file");
                Some(path)
            }
            None => None,
        };
        // Everything a launch may create on the host, captured before the
        // server starts: none of it may outlive the last launch.
        let cleanup = CleanupObservation::capture(&[
            Path::new(WORKLOAD_SCOPES),
            Path::new(VM_RUN_ROOT),
            &clone_staging_dir(&data_dir),
            &clone_index_dir(&data_dir),
        ]);
        if let Some(seed) = seed {
            seed(data_dir.clone()).await;
        }
        let adjust = options.adapters;
        let handle =
            start_server(&data_dir, &config_dir, node_file.as_deref(), adjust.clone()).await;
        let api = PublicApi::from_trust_config(&config_dir.join(".overdrive/config"))
            .expect("load the server trust triple");
        Self { root, handle: Some(handle), config_dir, data_dir, node_file, adjust, api, cleanup }
    }

    /// The public API of the running server.
    #[must_use]
    pub const fn public_api(&self) -> &PublicApi {
        &self.api
    }

    /// The path of the operator trust config the running server wrote.
    #[must_use]
    pub fn trust_config_path(&self) -> PathBuf {
        self.config_dir.join(".overdrive/config")
    }

    /// The production data directory.
    #[must_use]
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The world's root directory, on the staging filesystem.
    pub(crate) fn root(&self) -> &Path {
        self.root.path()
    }

    /// `ServerHandle::kill_for_test` on the running handle; the retained
    /// directories are untouched. Returns the residue report `kill_for_test`
    /// gives (never discarded). `kill_for_test` exists only under the control
    /// plane's `integration-tests` feature, so this does too.
    #[cfg(feature = "integration-tests")]
    pub async fn kill(&mut self) -> overdrive_control_plane::AbruptServerResidue {
        let handle = self.handle.take().expect("a running server to kill");
        handle.kill_for_test().await
    }

    /// `run_server` again over the retained data and config directories (after
    /// `Self::kill` or [`Self::shutdown`]). The replacement server writes a
    /// fresh trust triple, so the public API is rebuilt from it.
    pub async fn reboot(&mut self) {
        assert!(self.handle.is_none(), "reboot follows kill or shutdown");
        let handle = start_server(
            &self.data_dir,
            &self.config_dir,
            self.node_file.as_deref(),
            self.adjust.clone(),
        )
        .await;
        self.api = PublicApi::from_trust_config(&self.config_dir.join(".overdrive/config"))
            .expect("load the replacement server trust triple");
        self.handle = Some(handle);
    }

    /// Graceful `ServerHandle::shutdown(deadline)`; the typed result as text.
    pub async fn shutdown(&mut self) -> Result<(), String> {
        let handle = self.handle.take().expect("a running server to shut down");
        handle.shutdown(SHUTDOWN_DEADLINE).await.map_err(|error| error.to_string())
    }

    /// `shutdown` if running, then wait until the host's links, namespaces,
    /// cgroup scopes, run directories and clone staging are as they were
    /// before the boot. Returns the shutdown's typed result.
    pub async fn tear_down(mut self) -> Result<(), String> {
        let result = if self.handle.is_some() { self.shutdown().await } else { Ok(()) };
        let cleanup = self.cleanup.clone();
        tokio::task::spawn_blocking(move || {
            wait_until(
                Duration::from_secs(15),
                "host links, namespaces, scopes, run directories and clone staging restored",
                || cleanup.is_restored(),
            );
        })
        .await
        .expect("the cleanup observation completes");
        result
    }
}

impl Drop for GuestWorld {
    fn drop(&mut self) {
        // `ServerHandle` does not stop the server on drop, and a serve-booting
        // body that panics before `tear_down` leaves the DNS responder's
        // blocking thread alive, so the test runtime's teardown never returns
        // (GH #350). A world still holding its handle shuts the server down
        // here, on a dedicated thread with its own runtime: the test runtime's
        // workers keep running the server's tasks while this thread waits.
        let Some(handle) = self.handle.take() else { return };
        let shut = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("cleanup runtime");
            runtime
                .block_on(handle.shutdown(SHUTDOWN_DEADLINE))
                .map_err(|error| format!("{error:?}"))
        })
        .join();
        match shut {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("unwind cleanup: server shutdown failed: {error}"),
            Err(_) => eprintln!("unwind cleanup: server shutdown panicked"),
        }
    }
}

/// The one boot both the first start and a reboot run: the production
/// `run_server` over the host bundle for `data_dir` and `config_dir`.
async fn start_server(
    data_dir: &Path,
    config_dir: &Path,
    node_file: Option<&Path>,
    adapters: Option<AdapterAdjust>,
) -> ServerHandle {
    let base = ServerConfig {
        bind: "127.0.0.1:0".parse().expect("loopback bind"),
        data_dir: data_dir.to_path_buf(),
        operator_config_dir: config_dir.to_path_buf(),
        vsock_ports: NodeVsockPortConfig::kernel_assigned(),
        ..ServerConfig::new()
    };
    let config = load_node_config(node_file, base).await.expect("apply the node configuration");
    let mut node_adapters = NodeAdapters::host(
        &config,
        Arc::new(RealCgroupFs::new()),
        Arc::new(SimKek::for_boot()),
        NOFILE_SOFT,
    )
    .expect("the host bundle opens the stores");
    if let Some(adjust) = adapters {
        node_adapters = adjust(node_adapters);
    }
    run_server(config, node_adapters).await.expect("start the production server")
}
