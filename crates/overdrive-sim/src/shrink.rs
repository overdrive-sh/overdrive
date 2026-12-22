//! Greedy row-removal shrink (ADR-0399).
//!
//! A failing schedule is shrunk by removing rows while the same invariant still fails; the shrunk
//! schedule keeps the original seed, draws and git sha, and its `heal` row.

use serde::Serialize;

use crate::ScheduleFile;
use crate::schedule::{Body, Row, TimelineFile};

/// The op name of the row that ends the fault phase; it is never removed.
const HEAL_OP: &str = "heal";

/// Shrink `schedule` by greedy row removal.
///
/// `still_fails` replays a candidate and says whether the same invariant still fails by any
/// cause. The result is `schedule` less every row the failure does not need; the `heal` row
/// stays.
pub fn shrink_schedule(
    schedule: &ScheduleFile,
    mut still_fails: impl FnMut(&ScheduleFile) -> bool,
) -> ScheduleFile {
    schedule.body().shrunk(&mut still_fails)
}

/// Shrink one scenario's file, offering each candidate to `still_fails` as a whole schedule.
pub(crate) fn shrink_file<D, R>(
    file: &TimelineFile<D, R>,
    still_fails: &mut dyn FnMut(&ScheduleFile) -> bool,
) -> TimelineFile<D, R>
where
    D: Clone,
    R: Row + Serialize + Clone,
    TimelineFile<D, R>: Into<Body>,
{
    let row = shrink_rows(
        &file.row,
        |row| !is_heal(row),
        |rows| {
            let candidate = TimelineFile {
                invariant: file.invariant,
                seed: file.seed,
                git_sha: file.git_sha.clone(),
                draws: file.draws.clone(),
                row: rows.to_vec(),
            };
            still_fails(&ScheduleFile::of(candidate))
        },
    );
    TimelineFile {
        invariant: file.invariant,
        seed: file.seed,
        git_sha: file.git_sha.clone(),
        draws: file.draws.clone(),
        row,
    }
}

/// Whether `row` is the `heal` row: every scenario's row enum is internally tagged on `op`.
fn is_heal<R: Serialize>(row: &R) -> bool {
    toml::Value::try_from(row)
        .ok()
        .and_then(|value| value.get("op").and_then(toml::Value::as_str).map(|op| op == HEAL_OP))
        // A row that does not serialise is kept: removing it is never safe to assume.
        .unwrap_or(true)
}

/// Shrink `rows` by greedy removal: for each row in order try the list without it; keep the
/// removal if `still_fails` says the failure remains; repeat until a full pass removes
/// nothing. A row for which `removable` is false (the `heal` row) is never tried.
fn shrink_rows<R: Clone>(
    rows: &[R],
    removable: impl Fn(&R) -> bool,
    mut still_fails: impl FnMut(&[R]) -> bool,
) -> Vec<R> {
    let mut kept = rows.to_vec();
    loop {
        let mut removed_any = false;
        let mut index = 0;
        while index < kept.len() {
            if !removable(&kept[index]) {
                index += 1;
                continue;
            }
            let mut candidate = kept.clone();
            candidate.remove(index);
            if still_fails(&candidate) {
                kept = candidate;
                removed_any = true;
            } else {
                index += 1;
            }
        }
        if !removed_any {
            return kept;
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{Harness, Invariant, RootSeed};

    /// A schedule row for the shrink tests: a numbered workload or fault row, or `heal`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Row {
        Op(u32),
        Heal,
    }

    fn is_op(row: &Row) -> bool {
        matches!(row, Row::Op(_))
    }

    fn schedule(ops: u32) -> Vec<Row> {
        (0..ops).map(Row::Op).chain(std::iter::once(Row::Heal)).collect()
    }

    /// Contract: when no removal keeps the failure, the schedule comes back unchanged. Oracle:
    /// the returned rows under an oracle that fails only for the full schedule. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_schedule_no_row_can_be_removed_from_is_returned_unchanged() {
        let full = schedule(5);
        let expected_len = full.len();

        let shrunk = shrink_rows(&full, is_op, |rows| rows.len() == expected_len);

        assert_eq!(shrunk, full);
    }

    proptest! {
        /// Contract: for any set of rows the failure needs, the shrink returns exactly those
        /// rows plus `heal`, in schedule order. Oracle: the returned rows against the needed
        /// set. Tier 1. `CONTRACT_SHAPE`: pure-function.
        #[test]
        fn shrinking_returns_exactly_the_needed_rows_in_schedule_order(
            needed in proptest::collection::btree_set(0_u32..16, 0..6)
        ) {
            let shrunk = shrink_rows(&schedule(16), is_op, |rows| {
                needed.iter().all(|n| rows.contains(&Row::Op(*n)))
            });

            let mut expected: Vec<Row> = needed.iter().copied().map(Row::Op).collect();
            expected.push(Row::Heal);
            prop_assert_eq!(shrunk, expected);
        }

        /// Contract: shrinking terminates within rows × passes oracle calls, and `heal` is never
        /// removed, so no candidate offered to the oracle lacks it. A pass offers at most one
        /// candidate per removable row, and every pass but the last removes at least one row,
        /// so passes ≤ removals + 1. Oracle: the counted calls and the candidates the oracle
        /// saw. Tier 1. `CONTRACT_SHAPE`: pure-function.
        #[test]
        fn shrinking_stays_within_rows_times_passes_oracle_calls_and_never_offers_a_schedule_without_heal(
            needed in proptest::collection::btree_set(0_u32..16, 0..6)
        ) {
            let full = schedule(16);
            let removable_rows = full.iter().filter(|row| is_op(row)).count();
            let mut calls = 0_usize;
            let mut offered_without_heal = 0_usize;

            let shrunk = shrink_rows(&full, is_op, |rows| {
                calls += 1;
                if !rows.contains(&Row::Heal) {
                    offered_without_heal += 1;
                }
                needed.iter().all(|n| rows.contains(&Row::Op(*n)))
            });

            let removed = full.len() - shrunk.len();
            let passes = removed + 1;
            prop_assert!(
                calls <= removable_rows * passes,
                "oracle called {calls} times, bound is {removable_rows} rows x {passes} passes"
            );
            prop_assert_eq!(offered_without_heal, 0);
        }
    }

    /// The `op` of every row of `schedule`, in schedule order, read from its stored form.
    fn ops_of(schedule: &ScheduleFile) -> Vec<String> {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("plan.toml");
        schedule.write(&path).expect("a plan writes");
        let table: toml::Table =
            std::fs::read_to_string(&path).expect("read the plan").parse().expect("a plan is toml");
        table["row"]
            .as_array()
            .expect("a plan has rows")
            .iter()
            .map(|row| row["op"].as_str().expect("every row names its op").to_owned())
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]

        /// Contract: for every scenario's real plan, heal detection is true for the plan's heal
        /// row and false for every other row, so an oracle that always says "still fails"
        /// removes every row but the heal row(s). Covers all nineteen row enums, the cluster's
        /// newtype-variant row included. Oracle: the stored `op` of each row before and after.
        /// Tier 1. `CONTRACT_SHAPE`: pure-function.
        #[test]
        fn shrinking_any_scenarios_real_plan_keeps_exactly_its_heal_rows(seed in any::<u64>()) {
            for scenario in Invariant::ALL {
                let plan = Harness::plan(RootSeed::new(seed), *scenario);
                let ops = ops_of(&plan);
                let heals = ops.iter().filter(|op| op.as_str() == HEAL_OP).count();
                prop_assert!(heals >= 1, "{scenario:?} plans no heal row: {ops:?}");
                prop_assert!(ops.len() > heals, "{scenario:?} plans only heal rows: {ops:?}");

                let shrunk = shrink_schedule(&plan, |_| true);

                prop_assert_eq!(
                    ops_of(&shrunk),
                    vec![HEAL_OP.to_owned(); heals],
                    "{:?}: every non-heal row is removable and the heal row stays",
                    scenario
                );
            }
        }
    }
}
