//! The operator-facing text of `overdrive workload delete` (feature
//! `workload-deletion`, DD-9 "CLI output" table): the streaming `accepted`
//! event with and without volumes, the `--detach` acceptance with and without
//! volumes, and the line pair printed when the stream ends before the
//! workload is deleted. Pure functions over typed values; no I/O.
//! Placement: host-pure. Contract shape: pure-function.

use overdrive_cli::commands::workload::DeleteOutput;
use overdrive_cli::render::{
    workload_delete_accepted, workload_delete_event, workload_delete_still_deleting,
};
use overdrive_control_plane::api::{DeleteEvent, DeleteOutcome};
use overdrive_core::aggregate::lineage::TeardownStage;
use overdrive_testing::placement;
use url::Url;

placement!(host_pure);

fn accepted_event(volumes: bool, routes: &[&str]) -> DeleteEvent {
    DeleteEvent::Accepted {
        workload_id: "nightly-report".to_owned(),
        volumes,
        routes: routes.iter().map(|r| (*r).to_owned()).collect(),
    }
}

fn detached(outcome: DeleteOutcome, volumes: bool) -> DeleteOutput {
    DeleteOutput {
        workload_id: "nightly-report".to_owned(),
        outcome,
        volumes,
        routes: Vec::new(),
        endpoint: Url::parse("https://127.0.0.1:7001").expect("a valid endpoint"),
    }
}

#[test]
fn a_streaming_delete_without_volumes_says_the_workload_is_being_deleted() {
    assert_eq!(
        workload_delete_event(&accepted_event(false, &[])),
        "Deleting workload 'nightly-report'.\n"
    );
}

#[test]
fn a_streaming_delete_with_volumes_says_its_volumes_are_being_erased() {
    assert_eq!(
        workload_delete_event(&accepted_event(true, &[])),
        "Deleting workload 'nightly-report' and erasing its volumes.\n"
    );
}

#[test]
fn a_streaming_delete_names_the_routes_that_stay_declared_on_the_next_line() {
    assert_eq!(
        workload_delete_event(&accepted_event(false, &["route-a", "route-b"])),
        "Deleting workload 'nightly-report'.\nRoutes still declared (not withdrawn): route-a, route-b\n"
    );
}

/// An accepted delete says nothing about Routes: a delete naming a Route is
/// refused by the control plane, so the accepted event never lists any. The
/// event is read from its wire form, carrying a `routes` member as the
/// pre-change control plane sent it, so the body holds whatever shape the
/// event type has afterwards.
#[test]
#[should_panic(expected = "an accepted delete must not render a Routes still declared line")]
fn an_accepted_delete_renders_no_routes_still_declared_line() {
    let event: DeleteEvent = serde_json::from_str(
        r#"{"event":"accepted","workload_id":"nightly-report","volumes":false,"routes":["route-a"]}"#,
    )
    .expect("the accepted event parses");
    let rendered = workload_delete_event(&event);
    assert!(
        !rendered.contains("Routes still declared"),
        "an accepted delete must not render a Routes still declared line, got:\n{rendered}"
    );
}

#[test]
fn progress_lists_the_remaining_stages_and_none_when_only_completion_is_left() {
    let some = DeleteEvent::Progress {
        remaining: vec![TeardownStage::PurgingService, TeardownStage::ErasingVolume],
    };
    assert_eq!(workload_delete_event(&some), "Remaining  purging_service, erasing_volume\n");
    let none = DeleteEvent::Progress { remaining: Vec::new() };
    assert_eq!(workload_delete_event(&none), "Remaining  none\n");
}

#[test]
fn the_terminal_event_says_the_workload_is_deleted() {
    let event = DeleteEvent::Deleted { workload_id: "nightly-report".to_owned() };
    assert_eq!(workload_delete_event(&event), "Deleted workload 'nightly-report'.\n");
}

#[test]
fn a_detached_delete_without_volumes_says_the_deletion_was_accepted() {
    assert_eq!(
        workload_delete_accepted(&detached(DeleteOutcome::Accepted, false)),
        "Accepted the deletion of workload 'nightly-report'.\nEndpoint: https://127.0.0.1:7001/\nNext: overdrive workload describe nightly-report\n"
    );
}

#[test]
fn a_detached_delete_with_volumes_says_the_erasure_of_its_volumes_was_accepted() {
    assert_eq!(
        workload_delete_accepted(&detached(DeleteOutcome::Accepted, true)),
        "Accepted the deletion of workload 'nightly-report' and the erasure of its volumes.\nEndpoint: https://127.0.0.1:7001/\nNext: overdrive workload describe nightly-report\n"
    );
}

#[test]
fn a_detached_repeat_delete_says_it_is_already_being_deleted_or_was_already_deleted() {
    let deleting = workload_delete_accepted(&detached(DeleteOutcome::AlreadyDeleting, false));
    assert!(
        deleting.starts_with("Workload 'nightly-report' is already being deleted.\n"),
        "got:\n{deleting}"
    );
    let deleted = workload_delete_accepted(&detached(DeleteOutcome::AlreadyDeleted, true));
    assert!(
        deleted.starts_with("Workload 'nightly-report' was already deleted.\n"),
        "got:\n{deleted}"
    );
}

#[test]
fn a_stream_that_ends_before_the_delete_finishes_says_the_delete_continues() {
    assert_eq!(
        workload_delete_still_deleting("nightly-report"),
        "Workload 'nightly-report' is still being deleted. The delete continues on the control plane.\nNext: overdrive workload describe nightly-report\n"
    );
}
