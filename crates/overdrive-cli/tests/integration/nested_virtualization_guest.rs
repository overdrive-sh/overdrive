//! US-NV-1 (walking skeleton) — an opted-in VM's guest gets a working `/dev/kvm`; a plain VM's guest
//! does not (AC-4 probe half, AC-5; ADR-0364, ADR-0365, ADR-0068 § 8).
//!
//! Driving path (the production composition, nothing hand-installed): the test guest (profile
//! `nested`: one nesting level for `serve`'s own VMM) runs `serve --node-config` whose file declares
//! nested virtualization; `overdrive deploy` submits the opted-in `nested-probe` (the guest program
//! `kvm-probe`, run as the workload's operator command) and a plain `plain-probe` beside it; the
//! outcome is read through `workload describe` (the allocation's state) and the guest console.
//! The VMM's `--cpus ...,nested=on` is the production launcher's, not a test shim.
//!
//! Evidence limit (feature-delta, P-1, O-1): AMD only; one guest level under the test guest; a
//! nested result is iteration signal, never delivery evidence. The inner Cloud Hypervisor boot half
//! of AC-4 is NOT in this file: it needs an inner kernel, rootfs and Cloud Hypervisor binary staged
//! in the workload image, an artifact decision recorded as blocker B-1 in the feature-delta; the
//! native-metal EDD expectation carries the create-VM claim at DELIVER.
//!
//! Evidence tier: layer 4/5 real guest, example-only; the sad contrast is its own named test.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]
#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]

use std::time::Duration;

use overdrive_control_plane::api::AllocStateWire;
use overdrive_testing::guest_app::{CPU_FLAGS_LINE_PREFIX, KVM_PROBE_OK_LINE, subcommand};
use overdrive_testing::overdrive_test;
use serial_test::serial;

use super::vsock_support::{Lane, alloc_of, console_of};

const DECLARED: &str = "[node]\nnested_virtualization = true\n";

/// Every failure of the opted-in half starts with this text, so the pending `should_panic` holds
/// both while the spec is still refused and once it is admitted but launched without nesting.
const CONTRACT: &str =
    "an opted-in guest on a node that declares nested virtualization must create a VM";

async fn end_of(lane: &Lane, workload: &str) -> (AllocStateWire, String) {
    let rows = lane
        .wait_rows(workload, Duration::from_secs(120), "a terminal allocation", |rows| {
            rows.first().is_some_and(|r| {
                matches!(r.state, AllocStateWire::Terminated | AllocStateWire::Failed)
            })
        })
        .await;
    let row = rows.first().expect("one allocation");
    (row.state, console_of(&alloc_of(row)))
}

/// AC-4 (probe half) and AC-5 (contrast), US-NV-1 walking skeleton: on a node that declares nested
/// virtualization, the opted-in guest sees `svm` or `vmx`, opens `/dev/kvm`, reads API version 12 and
/// creates a VM, so its program ends cleanly and `describe` shows `Terminated`; the plain guest on the
/// same node has neither flag and no working `/dev/kvm`, does not end `Terminated`, and does not hang.
/// CONTRACT_SHAPE: bounded-change (each guest's own CPU flags and exit; the other guest's are unchanged).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(
    expected = "an opted-in guest on a node that declares nested virtualization must create a VM"
)]
async fn an_opted_in_guest_creates_a_vm_and_a_plain_guest_on_the_same_node_cannot() {
    let lane = Lane::boot_with_node_file("nv-ws", Some(DECLARED)).await;

    let nested = lane
        .try_deploy_nested_job("nested-probe", &[subcommand::KVM_PROBE])
        .await
        .unwrap_or_else(|e| {
            panic!(
                "{CONTRACT}: the opted-in deploy must be admitted on a node that declares nested \
                 virtualization: {e}"
            )
        });
    let plain = lane.deploy_job("plain-probe", &[subcommand::KVM_PROBE]).await;

    let (nested_state, nested_console) = end_of(&lane, &nested).await;
    assert_eq!(
        nested_state,
        AllocStateWire::Terminated,
        "{CONTRACT}: the program ends cleanly only when /dev/kvm passed the API and create-VM \
         probe; console:\n{nested_console}"
    );
    assert!(nested_console.contains(KVM_PROBE_OK_LINE), "console:\n{nested_console}");
    assert!(
        nested_console.contains(&format!("{CPU_FLAGS_LINE_PREFIX}svm"))
            || nested_console.contains(&format!("{CPU_FLAGS_LINE_PREFIX}vmx")),
        "the opted-in guest's CPU carries the virtualization extension:\n{nested_console}"
    );

    let (plain_state, plain_console) = end_of(&lane, &plain).await;
    assert_ne!(plain_state, AllocStateWire::Terminated, "the plain guest's probe must fail");
    assert!(
        plain_console.contains(&format!("{CPU_FLAGS_LINE_PREFIX}none")),
        "the plain guest's CPU carries neither vmx nor svm:\n{plain_console}"
    );
    assert!(!plain_console.contains(KVM_PROBE_OK_LINE), "console:\n{plain_console}");
    lane.shutdown().await;
}

/// AC-5 (Sad / guardrail), no declaration at all: on a node whose file does not declare nesting a
/// plain guest keeps today's CPU feature set (no `vmx`, no `svm`) and its probe does not end
/// `Terminated`, without hanging. This holds today and must keep holding: GUARD.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn sad_a_plain_guest_on_an_undeclared_node_has_no_virtualization_flag_and_does_not_hang() {
    let lane = Lane::boot("nv-plain").await;
    let plain = lane.deploy_job("plain-probe", &[subcommand::KVM_PROBE]).await;
    let (state, console) = end_of(&lane, &plain).await;
    assert_ne!(
        state,
        AllocStateWire::Terminated,
        "the probe must fail without /dev/kvm: {console}"
    );
    assert!(
        console.contains(&format!("{CPU_FLAGS_LINE_PREFIX}none")),
        "no vmx or svm in a plain guest:\n{console}"
    );
    lane.shutdown().await;
}
