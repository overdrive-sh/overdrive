//! A `[vm]` spec deploys through the same verb as any other workload: no VM-specific handler and no new
//! CLI subcommand (S-VM-04, GH #42).
//!
//! The deploy handler is called directly against a scripted control plane (`crates/overdrive-cli/CLAUDE.md`):
//! no subprocess, no server. The CLI's own fact is the conversion: a `[job]` + `[vm]` TOML becomes a Job
//! submit request whose driver is the VM arm, carrying the operator's command, kernel and rootfs. That a
//! deployed VM runs, and how it ends, is proven through the server's public API in
//! `tests/conformance/tests/vm_walking_skeleton.rs`.
//!
//! CONTRACT_SHAPE: pure-function. Universe: the request the control plane received.

#![allow(clippy::expect_used, clippy::unwrap_used)]
#![allow(clippy::doc_markdown)]

use overdrive_cli::commands::deploy::DeployArgs;
use overdrive_control_plane::api::SubmitWorkloadRequest;
use overdrive_core::aggregate::DriverInput;
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{ScriptedControlPlane, TrustCa, submit_acknowledgement};

placement!(host_pure);

/// S-VM-04 — a `[vm]` spec deploys through the exact same `deploy` handler as any other workload spec.
///
/// ```gherkin
/// Given Ana has a spec declaring [job] and [vm]
/// When she runs the deploy verb on it
/// Then one Job submit request reaches the control plane
/// And its driver is the VM arm with her command, kernel and rootfs
/// ```
#[tokio::test]
async fn vm_workload_deploys_through_the_same_verb_as_a_process_workload() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads", submit_acknowledgement("vm-same-verb", &"a".repeat(64)));

    let spec_path = tmp.path().join("vm-same-verb.toml");
    std::fs::write(
        &spec_path,
        "[job]\nid = \"vm-same-verb\"\n\n[vm]\ncommand = \"/sbin/exit0\"\nargs = []\n\
         kernel = \"/staged/kernel\"\nrootfs = \"/staged/rootfs.ext4\"\n\n[resources]\n\
         cpu = '500m'\nmemory = '128MiB'\n",
    )
    .expect("write the [vm] spec");

    // The SAME `deploy()` fn every other workload spec uses: no VM-specific handler.
    overdrive_cli::commands::deploy::deploy(DeployArgs {
        spec: spec_path,
        config_path: plane.config_path(),
    })
    .await
    .expect("deploy the [vm] spec through the existing workload verb");

    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "exactly one request reaches the control plane: {requests:?}");
    assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/v1/workloads"));
    let request: SubmitWorkloadRequest =
        serde_json::from_slice(&requests[0].body).expect("the body is a SubmitWorkloadRequest");
    let SubmitSpecInput::Job(job) = &request.spec else {
        panic!("a [job] + [vm] spec must be sent as SubmitSpecInput::Job, got {:?}", request.spec);
    };
    assert_eq!(job.id, "vm-same-verb");
    // `DriverInput` has the one VM arm: a job's driver is the VM driver.
    let DriverInput::Vm(vm) = &job.driver;
    assert_eq!(vm.command, "/sbin/exit0");
    assert_eq!(vm.kernel, "/staged/kernel");
    assert_eq!(vm.rootfs, "/staged/rootfs.ext4");
}
