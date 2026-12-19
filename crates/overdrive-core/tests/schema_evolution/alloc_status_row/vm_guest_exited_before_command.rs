//! `VmGuestExitedBeforeCommand` archives in the unchanged envelope (feature
//! `guest-network-activation-bound`, ADR-0380 amendment 2026-12-19, C-6 "rkyv consequence").
//!
//! The variant is tail-appended with a payload (4 bytes) smaller than the largest existing
//! variant's, so the enum's archived size and the envelope discriminant offset are unchanged and
//! no envelope version and no new `FIXTURE_V<N>` exist: the existing `FIXTURE_V1` tests and
//! `alloc_status_row_discriminant_offset_triangulation` stay untouched and must keep passing.
//! What this test adds: the new variant round-trips through the current envelope with a nonzero,
//! non-trivial `guest_exit_code`, and its archived row has the same length as a row carrying the
//! largest-payload-neutral `VmNestedNotOffered` (the size argument, asserted). The golden-bytes
//! constant (`CURRENT_LAYOUT_ALLOC_STATUS_V1_VM_GUEST_EXITED_BEFORE_COMMAND`, captured the way
//! `CURRENT_LAYOUT_ALLOC_STATUS_V1_VM_NESTED_NOT_OFFERED` was, from the production archive of
//! `payload_launch_abandoned(VmGuestExitedBeforeCommand { guest_exit_code: 4242 })`) is asserted
//! with `assert_envelope_v_roundtrip` below.
use super::*;

/// CONTRACT_SHAPE: pure-function.
/// Semantic RED: none by assertion: the variant must exist for the module to compile, so this is
/// a compile-activated regression lock on the archived layout, not a behaviour test.
#[test]
fn alloc_status_row_vm_guest_exited_before_command_round_trips_with_unchanged_archived_size() {
    let payload = payload_launch_abandoned(TransitionReason::VmGuestExitedBeforeCommand {
        guest_exit_code: 4242,
    });
    let envelope = AllocStatusRowEnvelope::latest(payload.clone());
    let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&envelope).expect("archive the row");
    let mut aligned = rkyv::util::AlignedVec::<16>::new();
    aligned.extend_from_slice(bytes.as_ref());
    let decoded = rkyv::from_bytes::<AllocStatusRowEnvelope, rkyv::rancor::Error>(&aligned)
        .expect("the archived row decodes through the current envelope")
        .into_latest()
        .expect("the row projects to the latest payload");
    assert_eq!(decoded, payload, "the variant and its code survive the roundtrip");

    let sibling = AllocStatusRowEnvelope::latest(payload_launch_abandoned(
        TransitionReason::VmNestedNotOffered,
    ));
    let sibling_bytes =
        rkyv::to_bytes::<rkyv::rancor::Error>(&sibling).expect("archive the sibling row");
    assert_eq!(
        bytes.len(),
        sibling_bytes.len(),
        "the new variant leaves the archived size unchanged, so no envelope version is minted"
    );
}

/// Golden bytes of the production archive of
/// `payload_launch_abandoned(VmGuestExitedBeforeCommand { guest_exit_code: 4242 })`, captured the
/// way `CURRENT_LAYOUT_ALLOC_STATUS_V1_VM_NESTED_NOT_OFFERED` was.
const CURRENT_LAYOUT_ALLOC_STATUS_V1_VM_GUEST_EXITED_BEFORE_COMMAND: &str = "616c6c6f632d746573742d30317376632d7061796d656e74730000000000000000000000000000008d000000d8ffffff8c000000ddffffff6e6f64652d303031040000000000000001000000000000006e6f64652d303031010000000000000019000000921000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000042ffffff00000000000000000000000000000000000000000000000000000000010a630006000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

/// CONTRACT_SHAPE: pure-function.
#[test]
fn alloc_status_row_vm_guest_exited_before_command_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<AllocStatusRowEnvelope>(
        CURRENT_LAYOUT_ALLOC_STATUS_V1_VM_GUEST_EXITED_BEFORE_COMMAND,
        &payload_launch_abandoned(TransitionReason::VmGuestExitedBeforeCommand {
            guest_exit_code: 4242,
        }),
    );
}
