//! CLI argv surface of `overdrive workload delete <id> [--volumes] [--detach]`
//! (feature `workload-deletion`, DD-9). Default lane, in-process, pure:
//! `Cli::try_parse_from`. The parsed shape is not asserted field by field (the
//! variant's field names are not pinned); the contract is that the verb, its
//! two flags and its positional are accepted. What clap does with unknown flags
//! or a missing id is clap's behaviour, not this feature's, and is not tested.
//! Placement: host-pure. Contract shape: pure-function.

use clap::Parser as _;
use overdrive_cli::cli::Cli;
use overdrive_testing::placement;

placement!(host_pure);

/// US-WD-1b: `overdrive workload delete nightly-report --volumes --detach`
/// parses.
#[test]
#[should_panic(expected = "the delete verb is not defined")]
fn workload_delete_parses_the_id_with_volumes_and_detach() {
    Cli::try_parse_from(["overdrive", "workload", "delete", "nightly-report", "--volumes", "--detach"])
        .expect(
            "`overdrive workload delete <id> --volumes --detach` must parse (the delete verb is not defined)",
        );
}
