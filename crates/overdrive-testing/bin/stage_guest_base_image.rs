//! Stages the shared guest base image (`kernel`, `rootfs.ext4` and their
//! idempotency markers) under the staging root named on the command line.
//!
//! `overdrive-stage-guest-base-image <STAGING_ROOT>`. Metal provisioning runs
//! it as root (rootfs staging creates device nodes) after building the guest
//! programs it bakes in; rerunning is cheap because the fixture's markers skip
//! work that is already current. Test-support executable only; never shipped by
//! a production crate.

#![cfg(target_os = "linux")]
#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a command-line tool reports its result and failure on the console"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use overdrive_testing::vm_fixture::{VmFixtureError, stage_guest_base_image};

/// Why the base image could not be staged.
#[derive(Debug, thiserror::Error)]
enum StageBaseImageError {
    /// The command line did not name exactly one staging root.
    #[error("usage: overdrive-stage-guest-base-image <STAGING_ROOT>")]
    Usage,
    /// The fixture's kernel or rootfs staging failed.
    #[error("staging the guest base image: {0}")]
    Stage(#[from] VmFixtureError),
    /// A staged file could not be made readable to the build user.
    #[error("making {path} world-readable: {source}")]
    Readable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Preflight reads both files as the build user, and `stage_kernel` copies
/// `/boot/vmlinuz-*` with its (root-only) mode, so open them for reading.
fn make_world_readable(path: &Path) -> Result<(), StageBaseImageError> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o644))
        .map_err(|source| StageBaseImageError::Readable { path: path.to_path_buf(), source })
}

fn run(arguments: &[String]) -> Result<(), StageBaseImageError> {
    let [staging_root] = arguments else {
        return Err(StageBaseImageError::Usage);
    };
    let (kernel, rootfs) = stage_guest_base_image(Path::new(staging_root))?;
    make_world_readable(&kernel)?;
    make_world_readable(&rootfs)?;
    println!("guest kernel: {}", kernel.display());
    println!("guest rootfs: {}", rootfs.display());
    Ok(())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("overdrive-stage-guest-base-image: {error}");
            ExitCode::FAILURE
        }
    }
}
