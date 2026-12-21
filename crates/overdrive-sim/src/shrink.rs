//! Greedy row-removal shrink (ADR-0399).
//!
//! SCAFFOLD: true — DISTILL for `dst-seed-exploration`. `shrink_rows` is a crate-private shape
//! chosen by DISTILL for the shrink contract (ADR-0399); its tests live in this file.

/// Shrink `rows` by greedy removal: for each row in order try the list without it; keep the
/// removal if `still_fails` says the failure remains; repeat until a full pass removes
/// nothing. A row for which `removable` is false (the `heal` row) is never tried.
#[allow(dead_code, reason = "RED scaffold for ADR-0399; its caller lands with the shrink step")]
pub fn shrink_rows<R: Clone>(
    rows: &[R],
    removable: impl Fn(&R) -> bool,
    still_fails: impl FnMut(&[R]) -> bool,
) -> Vec<R> {
    let _ = (rows, removable, still_fails);
    panic!("RED scaffold: shrink_rows is not implemented (ADR-0399)")
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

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
    #[should_panic(expected = "RED scaffold: shrink_rows is not implemented")]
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
        #[should_panic(expected = "RED scaffold: shrink_rows is not implemented")]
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
        #[should_panic(expected = "RED scaffold: shrink_rows is not implemented")]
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
}
