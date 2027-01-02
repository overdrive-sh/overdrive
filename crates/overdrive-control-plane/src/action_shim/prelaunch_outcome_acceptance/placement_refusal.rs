//! A placement refused at guest-network admission is counted and shown, through the production
//! start path (restart-history-across-replacement D6, ADR-0436; feature-delta section 3.3 and
//! Gate G-2's "a launch refused at admission" boundary scenario).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the workload's refusal tally as `alloc_status` answers
//! it (`placement_refusals.count` and `.last`), its allocation rows, its restart budget and its
//! termination count. The delta of one refused placement is `count` + 1 with the refusal's node,
//! cause and time as `last`; nothing else moves. Owner path: the workload is declared through the
//! production `submit_workload` handler, the real `WorkloadLifecycle` evaluation
//! (`run_convergence_tick_with_guest_network_provisioner_for_test`) plans the placement over the
//! production runtime, the shim's `StartAllocation` arm asks the production `GuestAddressPool` for
//! an address, and the answer is read back through the production `alloc_status` handler. No
//! tally is seeded: the refusal is authored by the shim arm's call site.
//!
//! The refusal is the one a production node produces (feature-delta V-9): `AdmissionCapReached`,
//! a lost race at the cap. The pool is the production pool over `GUEST_NODE_PREFIX` and the cap is
//! `MAX_GUEST_NETWORK_ATTACHMENTS`; nothing is resized. The pool is filled to one slot below the cap
//! through its own admission (the leases other targets hold), and the observation store's point
//! read takes the last slot between the reconciler's hydration and the shim's admission (another
//! target's concurrent admission), the same fault the file's admission-refusal guards use, at the
//! driven port. `PoolExhausted` is not staged: production cannot produce it (V-9), and a resized
//! pool would be a state only a test configuration reaches.
//!
//! Why this file is source-local and not in `tests/integration`: the cap is reached through the
//! pool's crate-private `assign`, and the composed `Node` builds its pool inside `run_server`.
//!
//! No test names `PlacementRefusalBody`, `AllocStatusResponse.placement_refusals`, the incarnation
//! of the issuing action or the refusal cause type: the handler's answer is read as JSON by field
//! name, so every test compiles at HEAD and stays valid after the behaviour lands.
//!
//! STATUS at HEAD. The shim's refusal is a log line only and the handler answers no
//! `placement_refusals` block, so each test fails at the assertion that names the missing block and
//! carries `#[should_panic(expected = ...)]` with that text. The DELIVER step that records the
//! refusal removes the markers.
//!
//! Not covered here, with the reason: the count surviving a control-plane restart is the store
//! contract's (`LocalObservationStore` cases RH-27 to RH-31, host_pure), because this rig's
//! observation store is the in-memory sim; a refused workload's history starting from zero after
//! deletion and redeclaration is asserted below over the same rig.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use serde_json::{Value, json};

use super::*;
use crate::api::SubmitWorkloadRequest;
use crate::handlers::{AllocStatusQuery, alloc_status, submit_workload};

placement!(host_pure);

/// The assertion text: the handler answers no refusal block.
const NO_BLOCK: &str = "alloc_status carries no placement_refusals block";

// ---------------------------------------------------------------------------
// The driving ports and the oracle.
// ---------------------------------------------------------------------------

/// The Service wire spec of the rig's workload.
fn service_submission() -> SubmitWorkloadRequest {
    SubmitWorkloadRequest {
        spec: overdrive_core::api::submit::SubmitSpecInput::Service(ServiceSpecInput {
            id: WORKLOAD.to_owned(),
            replicas: 1,
            resources: ResourcesInput {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            driver: DriverInput::Vm(VmInput {
                volume: None,
                command: "/bin/serve".to_owned(),
                args: Vec::new(),
                kernel: "/kernel".to_owned(),
                rootfs: "/rootfs".to_owned(),
                nested_virtualization: false,
            }),
            listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
            startup_probes: Vec::new(),
            readiness_probes: Vec::new(),
            liveness_probes: Vec::new(),
        }),
    }
}

impl Rig {
    /// Declare the workload through the production deploy handler.
    async fn deploy(&self) {
        let response = submit_workload(
            State(self.state.clone()),
            HeaderMap::new(),
            Json(service_submission()),
        )
        .await
        .expect("the handler admits a valid VM service");
        assert!(response.status().is_success(), "the deploy is accepted: {}", response.status());
    }

    /// The whole `alloc_status` answer, as the wire spells it.
    async fn described(&self) -> Value {
        let response = alloc_status(
            State(self.state.clone()),
            Query(AllocStatusQuery { job: Some(WORKLOAD.to_owned()) }),
        )
        .await
        .expect("alloc_status answers for a declared workload");
        serde_json::to_value(&response.0).expect("the answer serialises")
    }

    /// The `placement_refusals` block of the answer.
    async fn refusals(&self) -> Value {
        self.described().await.get("placement_refusals").cloned().expect(NO_BLOCK)
    }

    /// Another target takes the pool's last slot between this workload's hydration and its
    /// admission.
    fn race_for_the_last_slot(&self, name: &'static str) {
        let pool = Arc::clone(&self.pool);
        *self.obs.point_read_hook.lock() = Some(Box::new(move || {
            pool.assign(
                alloc(name),
                &[],
                crate::shared_network_test_ports::test_owner_flow_ports(),
            )
            .expect("another target admits into the last slot");
        }));
    }

    /// The instant the injected clock reads now, as the wire spells a time.
    fn wire_now(&self) -> Value {
        serde_json::to_value(UnixInstant::from_clock(&*self.state.clock))
            .expect("a time serialises")
    }
}

/// The cause the pool's refusal at the cap carries, spelled as the wire does (feature-delta 3.7.4).
fn cap_reached() -> Value {
    json!({
        "kind": "admission_cap_reached",
        "data": {
            "held": MAX_GUEST_NETWORK_ATTACHMENTS,
            "retiring": 0,
            "cap": MAX_GUEST_NETWORK_ATTACHMENTS,
        }
    })
}

/// What a refused placement must leave exactly as it was: the allocation rows, the restart
/// budget, the reconciler's restart counts and the termination count.
#[derive(Debug, PartialEq, Eq)]
struct Untouched {
    rows: Vec<AllocStatusRow>,
    restart_budget: Option<Value>,
    restart_counts: BTreeMap<AllocationId, u32>,
    terminations: Option<u64>,
}

async fn untouched(rig: &Rig) -> Untouched {
    let body = rig.described().await;
    Untouched {
        rows: rig.rows().await,
        restart_budget: body.get("restart_budget").cloned(),
        restart_counts: rig.view().restart_counts.into_iter().collect(),
        terminations: body.get("terminations").and_then(|t| t.get("count")).and_then(Value::as_u64),
    }
}

// ---------------------------------------------------------------------------
// The scenarios.
// ---------------------------------------------------------------------------

/// A placement that loses the race for the pool's last slot is counted once and shown with the
/// node, the cause and the time it was refused; no row, no charge, no termination moves.
///
/// Healthy baseline: before the race the workload shows no refusal. Fault: another target takes the
/// last slot between hydration and admission. Recovery: the next evaluations read the pool at the
/// cap and plan nothing, so the count stays at one however many of them run (each refused
/// placement is dispatched once).
///
/// Seed: no randomness; the pool's fill order is by index.
#[tokio::test]
#[should_panic(expected = "alloc_status carries no placement_refusals block")]
async fn a_placement_that_loses_the_race_for_the_last_slot_is_counted_and_shown() {
    let driver = Arc::new(SimDriver::new(DriverType::Vm));
    let rig = Rig::build(Arc::clone(&driver) as Arc<dyn Driver>).await;
    rig.deploy().await;
    rig.fill_pool("held", MAX_GUEST_NETWORK_ATTACHMENTS - 1);

    let baseline = rig.refusals().await;
    assert_eq!(baseline["count"], json!(0), "a workload nothing has refused shows no refusal");
    assert!(
        baseline.get("last").is_none_or(Value::is_null),
        "a workload nothing has refused shows no newest refusal: {baseline}"
    );
    let before = untouched(&rig).await;

    rig.race_for_the_last_slot("raced-last-slot");
    let refused_at = rig.wire_now();
    let first = rig.tick(1).await;

    assert!(is_admission_refusal(&first), "the placement is refused at the cap: {first:?}");
    let shown = rig.refusals().await;
    assert_eq!(shown["count"], json!(1), "the refusal is counted once: {shown}");
    assert_eq!(shown["last"]["node_id"], json!(NODE), "the refusal names the refusing node");
    assert_eq!(shown["last"]["cause"], cap_reached(), "the refusal names the pool's cause");
    assert_eq!(shown["last"]["refused_at"], refused_at, "the refusal carries the time it happened");
    assert_eq!(untouched(&rig).await, before, "a refusal moves no row, charge or termination");

    for tick in 2..6 {
        rig.elapse_backoff();
        let result = rig.tick(tick).await;
        assert!(result.is_ok(), "an evaluation at the cap plans nothing and succeeds: {result:?}");
    }
    assert_eq!(
        rig.refusals().await["count"],
        json!(1),
        "an evaluation that dispatches no placement adds no refusal"
    );
    assert_eq!(untouched(&rig).await, before, "still nothing else moved");
}

/// The count is exact across refusals and the newest refusal replaces the shown one: a lease frees,
/// the workload's placement is planned again, another target wins the slot again, and the tally
/// reads two with the second refusal's time.
///
/// Seed: no randomness; the clock steps by the file's backoff step between the refusals.
#[tokio::test]
#[should_panic(expected = "alloc_status carries no placement_refusals block")]
async fn the_count_is_exact_across_refusals_and_shows_the_newest() {
    let driver = Arc::new(SimDriver::new(DriverType::Vm));
    let rig = Rig::build(Arc::clone(&driver) as Arc<dyn Driver>).await;
    rig.deploy().await;
    rig.fill_pool("held", MAX_GUEST_NETWORK_ATTACHMENTS - 1);

    rig.race_for_the_last_slot("raced-last-slot");
    let first_at = rig.wire_now();
    assert!(is_admission_refusal(&rig.tick(1).await), "the first placement is refused");
    let after_first = rig.refusals().await;
    assert_eq!(after_first["count"], json!(1), "one refusal is counted: {after_first}");
    assert_eq!(after_first["last"]["refused_at"], first_at, "its time is shown");

    assert!(rig.pool.retire(&alloc("raced-last-slot")), "a lease frees");
    rig.pool.release(&alloc("raced-last-slot"));
    rig.elapse_backoff();
    rig.race_for_the_last_slot("raced-again");
    let second_at = rig.wire_now();
    assert_ne!(second_at, first_at, "the clock moved between the refusals");
    assert!(is_admission_refusal(&rig.tick(2).await), "the second placement is refused");

    let shown = rig.refusals().await;
    assert_eq!(shown["count"], json!(2), "two refusals are counted: {shown}");
    assert_eq!(shown["last"]["refused_at"], second_at, "the newest refusal's time is shown");
    assert_eq!(shown["last"]["cause"], cap_reached(), "the newest refusal's cause is shown");
    assert!(rig.rows().await.is_empty(), "no refusal wrote an allocation row");
}

/// A workload that was refused, deleted and declared again starts from no refusals: the refusals of
/// the finished incarnation are not the new one's.
///
/// Seed: no randomness.
#[tokio::test]
#[should_panic(expected = "alloc_status carries no placement_refusals block")]
async fn a_refused_workload_that_is_deleted_and_declared_again_starts_with_no_refusals() {
    let driver = Arc::new(SimDriver::new(DriverType::Vm));
    let rig = Rig::build(Arc::clone(&driver) as Arc<dyn Driver>).await;
    rig.deploy().await;
    rig.fill_pool("held", MAX_GUEST_NETWORK_ATTACHMENTS - 1);
    rig.race_for_the_last_slot("raced-last-slot");
    assert!(is_admission_refusal(&rig.tick(1).await), "the placement is refused");
    assert_eq!(rig.refusals().await["count"], json!(1), "the refusal is counted");

    let deleted = crate::handlers::delete_workload(
        State(rig.state.clone()),
        HeaderMap::new(),
        axum::extract::Path(WORKLOAD.to_owned()),
        Query(crate::api::DeleteWorkloadQuery::default()),
    )
    .await
    .expect("the delete is accepted");
    assert!(deleted.status().is_success(), "the delete is accepted: {}", deleted.status());
    let mut tick = 1;
    loop {
        tick += 1;
        assert!(tick < 40, "the deletion did not complete within the bound");
        rig.elapse_backoff();
        let _ = rig.tick(tick).await;
        let state = rig.described().await["lifecycle"]["state"].clone();
        if state == json!("deleted") {
            break;
        }
    }

    rig.deploy().await;
    let again = rig.refusals().await;
    assert_eq!(again["count"], json!(0), "a redeclared workload starts with no refusals: {again}");
    assert!(
        again.get("last").is_none_or(Value::is_null),
        "a redeclared workload shows no newest refusal: {again}"
    );
}
