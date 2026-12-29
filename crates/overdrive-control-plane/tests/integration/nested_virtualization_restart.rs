//! US-NV-3 / G-2 — the nested launch gate (AC-10; ADR-0371, ND-8): a node restarted with its
//! declaration withdrawn launches no guest of an already-admitted opted-in workload, and leaves
//! plain workloads unaffected.
//!
//! Driving path (composed system, production boot twice over one data directory): the node file
//! (declares nesting) -> `run_server` -> `POST /v1/workloads` of the opted-in `nested-probe` ->
//! node shut down -> the operator removes the declaration from the file -> `run_server` again over
//! the same stores. The only replaced ports are the VMM (a `SimVmm` that counts `create` calls, a
//! decorator at the `Vmm` port), its beacon, the dataplane and the KEK, replaced in one place:
//! `node_adapters::node_adapters_with_vm`. The workload arrives through the API; nothing is seeded.
//!
//! The boot helpers (`Node`, `boot`, `deploy_job`, `recording_vmm`, `vm_job`) are in `node`.
//!
//! Fault stimulus: the withdrawn declaration (the reachable "does not offer" state). Outcome oracle:
//! the failed allocation row of the opted-in workload and the VMM double's `create` count for each
//! workload. Evidence tier: layer 2/3 in-process composition with `SimVmm` (control-plane logic, no
//! kernel effect), gated like every VM-fixture test.

#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]
#![cfg(feature = "kvm-tests")]

use std::time::Duration;

use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse};
use overdrive_core::TransitionReason;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::VmFixture;
use serial_test::serial;

use super::node::{Node, boot, deploy_job, recording_vmm, vm_job};

/// The contract this test pins; every failure that stands for it starts with this text.
const CONTRACT: &str =
    "a withdrawn nested declaration must stop an admitted opted-in workload launching";
const NESTED_ADMITTED: &str =
    "the opted-in workload must be admitted while the node declares nested virtualization";

async fn describe_until(
    node: &Node,
    id: &str,
    wanted: impl Fn(&AllocStatusResponse) -> bool,
) -> AllocStatusResponse {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let out = node.describe(id).await;
        if wanted(&out) {
            return out;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting on {id}: {out:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Whether `out` holds an allocation created by the restarted node (its id is none of
/// `earlier_ids`, the ids of the first start) that is `Failed` with the typed cause "the node does
/// not declare the nested virtualization the workload opted into". The row's typed reason is the
/// oracle, not its rendered wording.
fn failed_for_the_withdrawn_declaration(out: &AllocStatusResponse, earlier_ids: &[String]) -> bool {
    out.rows.iter().any(|row| {
        !earlier_ids.contains(&row.alloc_id)
            && row.state == AllocStateWire::Failed
            && matches!(row.reason, Some(TransitionReason::VmNestedNotOffered))
    })
}

/// AC-10, G-2, boundary 5 (restart): `nested-probe` was admitted and launched while the file
/// declared nesting; after the declaration is withdrawn and the node restarted, no guest of it is
/// launched, its allocation fails, and `plain-probe` on the same node is launched.
/// CONTRACT_SHAPE: bounded-change (the opted-in workload's allocation row; no VMM `create` for it).
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_restart_that_withdraws_the_declaration_stops_admitted_opted_in_workloads_launching() {
    let fixture = VmFixture::provision(&overdrive_testing::vm_fixture::default_staging_root())
        .expect("fixture");
    let tmp = tempfile::Builder::new()
        .prefix("nested-restart-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the staging root");
    for dir in ["data", "conf"] {
        std::fs::create_dir_all(tmp.path().join(dir)).expect("dir");
    }
    let node_file = tmp.path().join("node.toml");

    // First start: the file declares nesting; the opted-in workload is admitted and launched.
    std::fs::write(&node_file, "[node]\nnested_virtualization = true\n").expect("node file");
    let (vmm1, beacon1, created1) = recording_vmm(false);
    let first = boot(tmp.path(), &node_file, vmm1, beacon1).await;
    deploy_job(&first, "nested-probe", vm_job("nested-probe", true, &fixture), NESTED_ADMITTED)
        .await;
    let launched = tokio::time::Instant::now() + Duration::from_secs(60);
    while created1.lock().expect("lock").is_empty() {
        assert!(
            tokio::time::Instant::now() < launched,
            "the admitted opted-in workload must launch while the node declares nesting"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Every allocation id the opted-in workload has had on the first start.
    let before_restart = describe_until(&first, "nested-probe", |out| !out.rows.is_empty()).await;
    let mut nested_ids: Vec<String> =
        before_restart.rows.iter().map(|row| row.alloc_id.clone()).collect();
    first.shutdown().await.expect("clean shutdown");

    // The operator withdraws the declaration and restarts the node.
    std::fs::write(&node_file, "[node]\nregion = \"eu-west-1\"\n")
        .expect("withdraw the declaration");
    let (vmm2, beacon2, created2) = recording_vmm(true);
    let second = boot(tmp.path(), &node_file, vmm2, beacon2).await;
    deploy_job(
        &second,
        "plain-probe",
        vm_job("plain-probe", false, &fixture),
        "a plain workload must be admitted on the restarted node",
    )
    .await;

    // The opted-in workload either ends in a failed allocation the restarted node created for the
    // withdrawn declaration (the gate) or is created by the VMM (no gate); either settles the wait.
    // Anything else (no such allocation settles) is the contract unmet too.
    let settle = tokio::time::Instant::now() + Duration::from_secs(60);
    let failed = loop {
        let out = second.describe("nested-probe").await;
        let created = created2.lock().expect("lock").clone();
        let created_nested = out.rows.iter().any(|row| created.contains(&row.alloc_id));
        if created_nested || failed_for_the_withdrawn_declaration(&out, &nested_ids) {
            break out;
        }
        assert!(
            tokio::time::Instant::now() < settle,
            "{CONTRACT}: nested-probe never reached an allocation of the restarted node that \
             failed for the withdrawn declaration: {out:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(
        failed_for_the_withdrawn_declaration(&failed, &nested_ids),
        "{CONTRACT}: the restarted node must fail nested-probe's allocation for the withdrawn \
         declaration (VmNestedNotOffered), not launch it or fail it for another cause: {failed:?}"
    );
    let created_for_nested: Vec<String> = {
        let created = created2.lock().expect("lock");
        failed.rows.iter().map(|r| r.alloc_id.clone()).filter(|id| created.contains(id)).collect()
    };
    assert!(
        created_for_nested.is_empty(),
        "{CONTRACT}: the VMM created guests for the opted-in workload on the restarted node: \
         {created_for_nested:?}"
    );
    let plain_launched = tokio::time::Instant::now() + Duration::from_secs(60);
    while created2.lock().expect("lock").is_empty() {
        assert!(tokio::time::Instant::now() < plain_launched, "plain-probe must still launch");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    nested_ids.extend(failed.rows.iter().map(|row| row.alloc_id.clone()));
    // `plain-probe` is launched and reaches a started state (not `Failed`), and the restarted
    // node's `create` calls name its allocation and none of the opted-in workload's.
    let plain = describe_until(&second, "plain-probe", |out| {
        out.rows
            .iter()
            .any(|row| matches!(row.state, AllocStateWire::Running | AllocStateWire::Terminated))
    })
    .await;
    assert!(
        plain.rows.iter().all(|row| row.state != AllocStateWire::Failed),
        "plain-probe is unaffected by the withdrawn declaration: {plain:?}"
    );
    let plain_ids: Vec<String> = plain.rows.iter().map(|row| row.alloc_id.clone()).collect();
    let created = created2.lock().expect("lock").clone();
    assert!(
        plain_ids.iter().any(|id| created.contains(id)),
        "the restarted node created a guest for plain-probe ({plain_ids:?}); created: {created:?}"
    );
    assert!(
        nested_ids.iter().all(|id| !created.contains(id)),
        "the restarted node created no guest for nested-probe ({nested_ids:?}); created: {created:?}"
    );
    second.shutdown().await.expect("clean shutdown");
}
