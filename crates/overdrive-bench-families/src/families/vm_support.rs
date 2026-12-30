//! Helpers the VM-launching families share (`vm-lifecycle`, `vsock-density`): the guest kit's
//! workload image, the node directory a replicate's `serve` runs over, the `serve` arguments,
//! the umask guard and the bounded poll. A family's own instruments (stamps, trace layers,
//! adapter decorators) stay in the family.

use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use overdrive_bench::ReplicateFailure;
use overdrive_cli::commands::serve::ServeArgs;
use overdrive_testing::guest_kit::{GuestImage, GuestImageSpec, GuestKit};
use overdrive_testing::vm_fixture::default_staging_root;

const POLL: Duration = Duration::from_millis(20);

pub fn fail(message: &str) -> ReplicateFailure {
    ReplicateFailure::fixture(message)
}

pub struct Fixture {
    pub kit: GuestKit,
    pub image: GuestImage,
}

/// The guest kit's workload image, built once per process under the staging root (the
/// image directory is reused across runs and replaced when rebuilt).
pub fn image() -> Result<&'static Fixture, ReplicateFailure> {
    static IMAGE: OnceLock<Result<Fixture, String>> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let staging = default_staging_root();
            let kit = GuestKit::provision(&staging).map_err(|error| {
                format!(
                    "the guest kit is not ready ({error}); run `cargo xtask kmod-build` and `cargo xtask guest-kit-prepare`"
                )
            })?;
            let directory = staging.join("nbp-vm-workload");
            std::fs::create_dir_all(&directory)
                .map_err(|error| format!("creating {}: {error}", directory.display()))?;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755))
                .map_err(|error| format!("opening {}: {error}", directory.display()))?;
            let image = kit
                .image(&directory, "workload", &GuestImageSpec::workload())
                .map_err(|error| format!("building the workload image: {error}"))?;
            Ok(Fixture { kit, image })
        })
        .as_ref()
        .map_err(|message| fail(message))
}

/// Restores the process umask on drop. The Metal runner's umask is 027 and `serve` runs under
/// 022; the confined VMM identity traverses every directory it must cross by name.
pub struct UmaskGuard(libc::mode_t);

impl UmaskGuard {
    pub fn set(mask: libc::mode_t) -> Self {
        // SAFETY: `umask` has no preconditions and cannot fail.
        Self(unsafe { libc::umask(mask) })
    }
}

impl Drop for UmaskGuard {
    fn drop(&mut self) {
        // SAFETY: `umask` has no preconditions and cannot fail.
        unsafe { libc::umask(self.0) };
    }
}

fn open_to_the_vmm_identity(path: &Path) -> Result<(), ReplicateFailure> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|error| fail(&format!("opening {}: {error}", path.display())))
}

/// The node's directories of one replicate, written before the runtime starts so no blocking
/// file call runs inside an async context.
pub struct NodeBase {
    /// Held so the directory is removed when the replicate ends.
    pub directory: tempfile::TempDir,
    data_dir: PathBuf,
    config_dir: PathBuf,
    /// The node configuration file `serve` loads: kernel-assigned vsock ports, so no replicate
    /// collides with another `serve` on the host.
    node_config: PathBuf,
}

impl NodeBase {
    pub fn prepare(prefix: &str) -> Result<Self, ReplicateFailure> {
        let directory = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(default_staging_root())
            .map_err(|error| fail(&format!("the node directory could not be created: {error}")))?;
        open_to_the_vmm_identity(directory.path())?;
        let data_dir = directory.path().join("data");
        let config_dir = directory.path().join("conf");
        for path in [&data_dir, &config_dir] {
            std::fs::create_dir_all(path)
                .map_err(|error| fail(&format!("creating {}: {error}", path.display())))?;
            open_to_the_vmm_identity(path)?;
        }
        let node_config = directory.path().join("node.toml");
        std::fs::write(
            &node_config,
            "[vsock]\nbeacon_port = 0\nflow_stream_port = 0\nflow_control_port = 0\n",
        )
        .map_err(|error| fail(&format!("writing {}: {error}", node_config.display())))?;
        Ok(Self { directory, data_dir, config_dir, node_config })
    }

    /// The operator config the CLI calls read, as `serve` writes it under its config directory.
    pub fn config_path(&self) -> PathBuf {
        self.config_dir.join(".overdrive").join("config")
    }

    pub fn serve_args(&self) -> ServeArgs {
        ServeArgs {
            bind: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            data_dir: self.data_dir.clone(),
            config_dir: self.config_dir.clone(),
            node_config: Some(self.node_config.clone()),
            gateway_address: None,
            gateway_certified_key_id: None,
            gateway_certificate_chain: None,
            gateway_private_key: None,
        }
    }
}

/// Reads the guest image and the guest kernel through, so a replicate that
/// follows starts with them in the page cache (`benchmarks/methodology.md` "Cold and warm
/// handling").
pub fn warm_page_cache(fixture: &Fixture) -> Result<(), ReplicateFailure> {
    for path in [&fixture.image.rootfs, &fixture.kit.kernel_path] {
        let mut file = std::fs::File::open(path)
            .map_err(|error| fail(&format!("opening {} failed: {error}", path.display())))?;
        std::io::copy(&mut file, &mut std::io::sink()).map(drop).map_err(|error| {
            fail(&format!("reading {} through failed: {error}", path.display()))
        })?;
    }
    Ok(())
}

pub async fn wait_until(bound: Duration, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + bound;
    while !done() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
    }
}
