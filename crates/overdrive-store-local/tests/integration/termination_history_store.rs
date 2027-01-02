//! The termination history of the observation store (restart-history-across-replacement: ADR-0427,
//! ADR-0430, ADR-0431, ADR-0436, ADR-0437; feature-delta sections 3.1 and 3.5).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the workload's record set, the writer node's tally
//! cells and the observation event stream. The oracle is the read surface the production consumers
//! use (`workload_terminations`, `workload_placement_refusals`, `subscribe_all_events`). Both adapters
//! run every case through `run_on_both!`, so the trait contract is the specification and the two
//! adapters are compared case by case.
//!
//! Evidence tier: Tier 1 (sim adapter) and Tier 2 (single redb transaction on the local adapter).
//!
//! The one row constructor, `row`, is in HEAD's row shape (`row`, `node`, `workload`, `write` and
//! `run_on_both!` are `pub(super)` for the identity cases); the cases that need
//! the row's own incarnation stamp and end time (`AllocStatusRow.incarnation`, `.ended_at`) are in
//! `pending_owner_api/termination_history_identity.rs`, and `row` is the one function DELIVER edits
//! when the row layout changes in place.

#![allow(clippy::doc_markdown, clippy::expect_used)]

use std::str::FromStr;
use std::time::Duration;

use futures::StreamExt;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::id::{AllocationId, AllocationOrdinal, IncarnationId, NodeId, WorkloadId};
use overdrive_core::termination_history::{
    PlacementRefusalCause, TERMINATION_RECORDS_PER_WORKLOAD,
};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
};
use overdrive_core::transition_reason::{StoppedBy, TransitionReason};

pub(super) fn node(name: &str) -> NodeId {
    NodeId::from_str(name).expect("node id")
}

pub(super) fn workload(name: &str) -> WorkloadId {
    WorkloadId::from_str(name).expect("workload id")
}

fn alloc(name: &str) -> AllocationId {
    AllocationId::new(name).expect("alloc id")
}

fn incarnation(n: u64) -> IncarnationId {
    n.to_string().parse().expect("incarnation id")
}

const fn at(secs: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000 + secs))
}

/// A row of `workload_name`'s allocation `ord` in `state`, written at logical time `counter`, in
/// HEAD's row shape. The one line DELIVER edits when the row gains `ended_at` and `incarnation`.
pub(super) fn row(
    workload_name: &str,
    ord: u32,
    state: AllocState,
    counter: u64,
    reason: Option<TransitionReason>,
) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc(&format!("{workload_name}-a{ord}")),
        workload_id: workload(workload_name),
        node_id: node("node-a"),
        state,
        updated_at: LogicalTimestamp { counter, writer: node("node-a") },
        reason,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(at(ord.into())),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: ord.to_string().parse::<AllocationOrdinal>().expect("ordinal"),
    }
}

pub(super) async fn write(store: &impl ObservationStore, row: AllocStatusRow) {
    store.write_alloc_lifecycle(row, TransitionSource::Reconciler).await.expect("write");
}

/// An allocation that ran and then ended `state` with `reason`.
async fn run_then_end(
    store: &impl ObservationStore,
    workload_name: &str,
    ord: u32,
    state: AllocState,
    reason: Option<TransitionReason>,
) {
    let base = u64::from(ord) * 10;
    write(store, row(workload_name, ord, AllocState::Running, base + 1, None)).await;
    write(store, row(workload_name, ord, state, base + 2, reason)).await;
}

fn crash() -> TransitionReason {
    TransitionReason::WorkloadCrashedImmediately {
        exit_code: Some(1),
        signal: None,
        stderr_tail: Some("boom".to_owned()),
    }
}

/// Expands to one `sim_store` and one `local_store` test per case.
macro_rules! run_on_both {
    ($($(#[$meta:meta])* $case:ident),+ $(,)?) => {
        $(
            mod $case {
                use super::*;
                $(#[$meta])*
                #[tokio::test]
                async fn sim_store() {
                    let store = overdrive_sim::adapters::observation_store::SimObservationStore::single_peer(
                        node("node-a"),
                    );
                    super::$case(&store).await;
                }
                $(#[$meta])*
                #[tokio::test]
                async fn local_store() {
                    let dir = tempfile::TempDir::new().expect("tempdir");
                    let store = overdrive_store_local::LocalObservationStore::open(
                        dir.path().join("obs.redb"),
                    )
                    .expect("open");
                    super::$case(&store).await;
                }
            }
        )+
    };
}

#[allow(unused_imports, reason = "used by the identity cases once their file is declared")]
pub(super) use run_on_both;

// -----------------------------------------------------------------------------
// The termination record family (ADR-0427, ADR-0430)
// -----------------------------------------------------------------------------

/// Every distinct writer path that ends an allocation for the first time appends exactly one record
/// carrying the row's state and typed cause.
///
/// Given an allocation that ended by each path below
/// When the history of the incarnation is read
/// Then it holds one record for it, with the ended row's state and reason.
async fn every_first_terminal_write_appends_one_record(store: &impl ObservationStore) {
    type Path = (&'static str, bool, AllocState, Option<TransitionReason>);
    let paths: [Path; 6] = [
        (
            "driver-rejected-start",
            true,
            AllocState::Failed,
            Some(TransitionReason::DriverInternalError { detail: "no kernel".to_owned() }),
        ),
        ("crash-seen-by-the-exit-observer", true, AllocState::Failed, Some(crash())),
        (
            "operator-stop",
            true,
            AllocState::Terminated,
            Some(TransitionReason::Stopped { by: StoppedBy::Operator }),
        ),
        (
            "launch-superseded",
            true,
            AllocState::Terminated,
            Some(TransitionReason::LaunchSuperseded),
        ),
        (
            "launch-lost-with-the-control-plane",
            true,
            AllocState::Terminated,
            Some(TransitionReason::LaunchLostWithControlPlane),
        ),
        // A lease-less launch writes a terminal first row with no superseded row at all.
        ("first-row-is-terminal", false, AllocState::Failed, Some(crash())),
    ];
    for (index, (path, has_predecessor, state, reason)) in paths.into_iter().enumerate() {
        let workload_name = format!("path-{index}");
        if has_predecessor {
            run_then_end(store, &workload_name, 1, state, reason.clone()).await;
        } else {
            write(store, row(&workload_name, 1, state, 2, reason.clone())).await;
        }
        let records = store
            .workload_terminations(&workload(&workload_name), IncarnationId::first())
            .await
            .expect("read history");
        assert_eq!(
            records.len(),
            1,
            "termination record missing after the allocation ended by {path}: the history holds {} records",
            records.len()
        );
        let record = records.first().expect("one record");
        assert_eq!(record.state, state, "{path}: the record carries the row's state");
        assert_eq!(record.reason, reason, "{path}: the record carries the row's typed cause");
        assert_eq!(
            record.alloc_id,
            alloc(&format!("{workload_name}-a1")),
            "{path}: the ended allocation"
        );
    }
}

/// Given a workload that crashed and was replaced more than the window times
/// When the history is read
/// Then the newest TERMINATION_RECORDS_PER_WORKLOAD records show, oldest first, ordered by ordinal
/// numerically across the digit-width boundary (9 before 10).
async fn a_crash_loop_keeps_the_newest_records_in_ordinal_order(store: &impl ObservationStore) {
    let total = u32::try_from(TERMINATION_RECORDS_PER_WORKLOAD).expect("small") + 3;
    for ord in 1..=total {
        run_then_end(store, "loop", ord, AllocState::Failed, Some(crash())).await;
    }
    let records =
        store.workload_terminations(&workload("loop"), IncarnationId::first()).await.expect("read");
    let ordinals: Vec<String> = records.iter().map(|r| r.ordinal.to_string()).collect();
    let expected: Vec<String> = (4..=total).map(|n| n.to_string()).collect();
    assert_eq!(
        ordinals, expected,
        "termination history does not keep the newest {TERMINATION_RECORDS_PER_WORKLOAD} records in ordinal order"
    );
}

/// Given an allocation that ended Failed
/// When a later write re-stamps the terminal row (terminal to terminal, dominating or not)
/// Then the record set is unchanged: one record, the first end's.
async fn a_terminal_to_terminal_write_adds_no_record(store: &impl ObservationStore) {
    run_then_end(store, "restamp", 1, AllocState::Failed, Some(crash())).await;
    write(
        store,
        row(
            "restamp",
            1,
            AllocState::Terminated,
            50,
            Some(TransitionReason::Stopped { by: StoppedBy::Reconciler }),
        ),
    )
    .await;
    write(store, row("restamp", 1, AllocState::Failed, 3, Some(crash()))).await;
    let records = store
        .workload_terminations(&workload("restamp"), IncarnationId::first())
        .await
        .expect("read");
    assert_eq!(
        records.len(),
        1,
        "termination record missing after the allocation ended: the history holds {} records after the re-stamps",
        records.len()
    );
    assert_eq!(
        records.first().map(|r| r.state),
        Some(AllocState::Failed),
        "a re-stamp replaced the first end's record"
    );
}

/// Given an allocation still Pending or Running
/// When non-terminal rows are written
/// Then no record exists.
async fn a_non_terminal_write_adds_no_record(store: &impl ObservationStore) {
    write(store, row("alive", 1, AllocState::Pending, 1, None)).await;
    write(store, row("alive", 1, AllocState::Running, 2, None)).await;
    let records = store
        .workload_terminations(&workload("alive"), IncarnationId::first())
        .await
        .expect("read");
    assert!(records.is_empty(), "a non-terminal write appended a record");
}

/// Given two terminal writers racing to end one allocation
/// When both writes are accepted or rejected in either order
/// Then exactly one record exists for the allocation.
async fn two_writers_racing_one_allocation_leave_one_record(store: &impl ObservationStore) {
    write(store, row("race", 1, AllocState::Running, 1, None)).await;
    let observer = store.write_alloc_lifecycle(
        row("race", 1, AllocState::Failed, 7, Some(crash())),
        TransitionSource::Reconciler,
    );
    let stop = store.write_alloc_lifecycle(
        row(
            "race",
            1,
            AllocState::Terminated,
            8,
            Some(TransitionReason::Stopped { by: StoppedBy::Operator }),
        ),
        TransitionSource::Reconciler,
    );
    let (a, b) = tokio::join!(observer, stop);
    a.expect("observer write");
    b.expect("stop write");
    let records =
        store.workload_terminations(&workload("race"), IncarnationId::first()).await.expect("read");
    assert_eq!(
        records.len(),
        1,
        "termination record missing after two writers raced one allocation: the history holds {} records",
        records.len()
    );
}

/// Given a workload whose id is a prefix of another's
/// When the history of each is read
/// Then neither shows a record of the other (the key components are prefix-free).
async fn a_workload_id_that_prefixes_another_sees_none_of_its_records(
    store: &impl ObservationStore,
) {
    run_then_end(store, "pay", 1, AllocState::Failed, Some(crash())).await;
    run_then_end(store, "pay-api", 1, AllocState::Failed, Some(crash())).await;
    run_then_end(store, "pay-api", 2, AllocState::Failed, Some(crash())).await;
    let short =
        store.workload_terminations(&workload("pay"), IncarnationId::first()).await.expect("read");
    let long = store
        .workload_terminations(&workload("pay-api"), IncarnationId::first())
        .await
        .expect("read");
    assert_eq!(
        (short.len(), long.len()),
        (1, 2),
        "termination record missing or leaked between workloads whose ids share a prefix"
    );
}

/// Given records at the first incarnation
/// When the history of another incarnation is read
/// Then it is empty (a record of any other incarnation is never returned).
async fn another_incarnation_sees_no_record(store: &impl ObservationStore) {
    run_then_end(store, "inc", 1, AllocState::Failed, Some(crash())).await;
    let first =
        store.workload_terminations(&workload("inc"), IncarnationId::first()).await.expect("read");
    let second = store.workload_terminations(&workload("inc"), incarnation(2)).await.expect("read");
    assert_eq!(first.len(), 1, "termination record missing after the allocation ended");
    assert!(second.is_empty(), "a record of incarnation 1 showed in incarnation 2");
}

run_on_both!(
    #[should_panic(expected = "termination record missing after the allocation ended by")]
    every_first_terminal_write_appends_one_record,
    #[should_panic(expected = "does not keep the newest 10 records in ordinal order")]
    a_crash_loop_keeps_the_newest_records_in_ordinal_order,
    #[should_panic(
        expected = "termination record missing after the allocation ended: the history holds 0 records after the re-stamps"
    )]
    a_terminal_to_terminal_write_adds_no_record,
    a_non_terminal_write_adds_no_record,
    #[should_panic(expected = "termination record missing after two writers raced one allocation")]
    two_writers_racing_one_allocation_leave_one_record,
    #[should_panic(
        expected = "termination record missing or leaked between workloads whose ids share a prefix"
    )]
    a_workload_id_that_prefixes_another_sees_none_of_its_records,
    #[should_panic(expected = "termination record missing after the allocation ended")]
    another_incarnation_sees_no_record,
);

// -----------------------------------------------------------------------------
// The placement-refusal tally (ADR-0436)
// -----------------------------------------------------------------------------

const CAP: PlacementRefusalCause =
    PlacementRefusalCause::AdmissionCapReached { held: 3, retiring: 1, cap: 4 };

const CAP_LATER: PlacementRefusalCause =
    PlacementRefusalCause::AdmissionCapReached { held: 4, retiring: 0, cap: 4 };

/// Given a node that refuses three placements of one incarnation
/// When the refusals are read
/// Then the cell was created at 1 and incremented, the count is exactly 3 and the newest cause and
/// time show.
async fn refusals_are_counted_exactly_with_the_newest_cause(store: &impl ObservationStore) {
    let w = workload("refused");
    for (n, cause) in [
        CAP,
        PlacementRefusalCause::AdmissionCapReached { held: 4, retiring: 0, cap: 4 },
        PlacementRefusalCause::AdmissionCapReached { held: 2, retiring: 2, cap: 4 },
    ]
    .into_iter()
    .enumerate()
    {
        store
            .record_placement_refusal(
                &w,
                IncarnationId::first(),
                &node("node-a"),
                cause,
                at(n as u64 + 1),
            )
            .await
            .expect("record");
        let seen =
            store.workload_placement_refusals(&w, IncarnationId::first()).await.expect("read");
        assert_eq!(seen.count, n as u64 + 1, "refusal count is not exact after {} refusals", n + 1);
    }
    let seen = store.workload_placement_refusals(&w, IncarnationId::first()).await.expect("read");
    let last = seen.last.expect("a count above zero names the newest refusal");
    assert_eq!(
        last.cause,
        PlacementRefusalCause::AdmissionCapReached { held: 2, retiring: 2, cap: 4 },
        "the newest refusal's cause shows"
    );
    assert_eq!(last.refused_at, at(3), "the newest refusal's time shows");
    assert_eq!(last.node_id, node("node-a"));
}

/// Given refusals recorded by two nodes
/// When they are read
/// Then the count is the sum over nodes and the newest refusal is the one with the newest time.
async fn the_count_sums_the_cells_of_every_node(store: &impl ObservationStore) {
    let w = workload("two-nodes");
    let inc = IncarnationId::first();
    store.record_placement_refusal(&w, inc, &node("node-b"), CAP, at(9)).await.expect("record");
    store
        .record_placement_refusal(&w, inc, &node("node-a"), CAP_LATER, at(4))
        .await
        .expect("record");
    store
        .record_placement_refusal(&w, inc, &node("node-a"), CAP_LATER, at(5))
        .await
        .expect("record");
    let seen = store.workload_placement_refusals(&w, inc).await.expect("read");
    assert_eq!(seen.count, 3, "refusal count is not the sum over nodes");
    let last = seen.last.expect("newest refusal");
    assert_eq!((last.node_id, last.refused_at, last.cause), (node("node-b"), at(9), CAP));
}

/// Given refusals in two incarnations of one workload and in a workload whose id has the first as
/// prefix
/// When each is read
/// Then every read shows only its own cells and no cell is ever reset.
async fn a_refusal_cell_belongs_to_its_incarnation_and_workload(store: &impl ObservationStore) {
    let (w, longer) = (workload("tally"), workload("tally-api"));
    store
        .record_placement_refusal(&w, incarnation(1), &node("node-a"), CAP, at(1))
        .await
        .expect("record");
    store
        .record_placement_refusal(&w, incarnation(1), &node("node-a"), CAP, at(2))
        .await
        .expect("record");
    store
        .record_placement_refusal(&w, incarnation(2), &node("node-a"), CAP, at(3))
        .await
        .expect("record");
    store
        .record_placement_refusal(&longer, incarnation(1), &node("node-a"), CAP, at(4))
        .await
        .expect("record");
    let counts = [
        store.workload_placement_refusals(&w, incarnation(1)).await.expect("read").count,
        store.workload_placement_refusals(&w, incarnation(2)).await.expect("read").count,
        store.workload_placement_refusals(&w, incarnation(3)).await.expect("read").count,
        store.workload_placement_refusals(&longer, incarnation(1)).await.expect("read").count,
    ];
    assert_eq!(counts, [2, 1, 0, 1], "refusal cells leaked between incarnations or workloads");
}

/// Given refusals recorded and history reclaimed
/// When the subscription stream is watched
/// Then neither the refusal nor the reclamation emits an event.
async fn refusals_and_reclamation_emit_no_subscription_event(store: &impl ObservationStore) {
    let w = workload("quiet");
    let mut events = store.subscribe_all_events().await.expect("subscribe");
    store
        .record_placement_refusal(&w, incarnation(1), &node("node-a"), CAP, at(1))
        .await
        .expect("record");
    let seen = store.workload_placement_refusals(&w, incarnation(1)).await.expect("read");
    assert_eq!(seen.count, 1, "refusal count is not exact: the recorded refusal is missing");
    store.retire_workload_history(&w, incarnation(2)).await.expect("retire");
    let next = tokio::time::timeout(Duration::from_millis(200), events.next()).await;
    assert!(next.is_err(), "a refusal or a reclamation emitted a subscription event");
}

/// Given a workload whose incarnation 1 holds refusals and whose incarnation 2 holds refusals
/// When history below incarnation 2 is retired, twice
/// Then incarnation 1's cells are gone, incarnation 2's and another workload's stay, and the second
/// call changes nothing.
async fn retiring_history_removes_only_the_named_workloads_earlier_incarnations(
    store: &impl ObservationStore,
) {
    let (w, other) = (workload("retire"), workload("retire-other"));
    for inc in [1, 2] {
        store
            .record_placement_refusal(&w, incarnation(inc), &node("node-a"), CAP, at(inc))
            .await
            .expect("record");
    }
    store
        .record_placement_refusal(&other, incarnation(1), &node("node-a"), CAP, at(5))
        .await
        .expect("record");
    assert_eq!(
        store.workload_placement_refusals(&w, incarnation(1)).await.expect("read").count,
        1,
        "refusal count is not exact: the recorded refusal is missing"
    );
    for _ in 0..2 {
        store.retire_workload_history(&w, incarnation(2)).await.expect("retire");
        let held = [
            store.workload_placement_refusals(&w, incarnation(1)).await.expect("read").count,
            store.workload_placement_refusals(&w, incarnation(2)).await.expect("read").count,
            store.workload_placement_refusals(&other, incarnation(1)).await.expect("read").count,
        ];
        assert_eq!(held, [0, 1, 1], "retirement removed the wrong cells");
    }
}

run_on_both!(
    #[should_panic(expected = "refusal count is not exact after 1 refusals")]
    refusals_are_counted_exactly_with_the_newest_cause,
    #[should_panic(expected = "refusal count is not the sum over nodes")]
    the_count_sums_the_cells_of_every_node,
    #[should_panic(expected = "refusal cells leaked between incarnations or workloads")]
    a_refusal_cell_belongs_to_its_incarnation_and_workload,
    #[should_panic(expected = "refusal count is not exact: the recorded refusal is missing")]
    refusals_and_reclamation_emit_no_subscription_event,
    #[should_panic(expected = "refusal count is not exact: the recorded refusal is missing")]
    retiring_history_removes_only_the_named_workloads_earlier_incarnations,
);

/// Adapter equivalence: one writer sequence through both adapters reads the same history and the
/// same tally.
///
/// Given the same sequence of ended allocations and refusals on the sim and the local adapter
/// When each is read
/// Then the two reads are equal.
#[tokio::test]
#[should_panic(expected = "termination record missing after the allocation ended by")]
async fn both_adapters_read_the_same_history_for_one_writer_sequence() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let local = overdrive_store_local::LocalObservationStore::open(dir.path().join("obs.redb"))
        .expect("open");
    let sim = overdrive_sim::adapters::observation_store::SimObservationStore::single_peer(node(
        "node-a",
    ));
    every_first_terminal_write_appends_one_record(&local).await;
    every_first_terminal_write_appends_one_record(&sim).await;
    for index in 0..6 {
        let w = workload(&format!("path-{index}"));
        assert_eq!(
            local.workload_terminations(&w, IncarnationId::first()).await.expect("local"),
            sim.workload_terminations(&w, IncarnationId::first()).await.expect("sim"),
            "the adapters read different histories for {w}"
        );
    }
}
