//! The pure oracles of the termination-history scenarios.
//!
//! They read the production schedule
//! (`TEARDOWN_BACKOFF_SCHEDULE`, moved into `overdrive-core` beside `STOP_OVERDUE_AFTER`, feature-delta
//! section 3.4e) and never restate it.

use std::time::Duration;

use overdrive_core::traits::stop_intent::TEARDOWN_BACKOFF_SCHEDULE;

/// The wait the production schedule gives after `emissions` emissions of one cleanup action
/// (1, 2, ...): the entry of the emission just made, the last entry held.
///
/// # Panics
/// Never: the schedule is non-empty.
pub(crate) fn wait_after(emissions: usize) -> Duration {
    let last = TEARDOWN_BACKOFF_SCHEDULE.len() - 1;
    TEARDOWN_BACKOFF_SCHEDULE[emissions.saturating_sub(1).min(last)]
}

/// G-3 and G-4: the instants at which one allocation's cleanup action reached the driver during a
/// persistent failure, relative to the first (so `offsets[0]` is zero), follow the schedule: each gap
/// is at least the wait the schedule gives after the emissions so far (a re-emission inside the
/// window is the defect), and at most that wait plus `slack` (an emission held past its deadline
/// strands the cleanup). `slack` is one owner tick: the first evaluation at or after a deadline is
/// the one that emits.
///
/// # Errors
/// The first gap outside `[wait, wait + slack]`, named with its index.
pub(crate) fn emissions_follow_the_schedule(
    offsets: &[Duration],
    slack: Duration,
) -> Result<(), String> {
    for (index, pair) in offsets.windows(2).enumerate() {
        let gap = pair[1].saturating_sub(pair[0]);
        let wait = wait_after(index + 1);
        if gap < wait {
            return Err(format!(
                "emission {} went out {gap:?} after emission {}, inside its backoff window of {wait:?}",
                index + 2,
                index + 1
            ));
        }
        if gap > wait + slack {
            return Err(format!(
                "emission {} went out {gap:?} after emission {}, held past its deadline of {wait:?}",
                index + 2,
                index + 1
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(100);

    /// The instants the schedule itself gives, starting at zero.
    fn on_schedule(count: usize) -> Vec<Duration> {
        let mut at = Duration::ZERO;
        let mut offsets = vec![at];
        for emissions in 1..count {
            at += wait_after(emissions);
            offsets.push(at);
        }
        offsets
    }

    #[test]
    fn emissions_on_the_schedule_pass_and_an_early_or_a_late_one_fails() {
        let offsets = on_schedule(8);
        assert_eq!(emissions_follow_the_schedule(&offsets, TICK), Ok(()));

        let mut early = offsets.clone();
        early[3] -= TICK;
        assert!(emissions_follow_the_schedule(&early, TICK).is_err_and(|e| e.contains("inside")));

        let mut late = offsets;
        late[2] += TICK * 2;
        assert!(emissions_follow_the_schedule(&late, TICK).is_err_and(|e| e.contains("held past")));
    }

    #[test]
    fn an_every_evaluation_re_emission_is_inside_the_window() {
        let every_tick: Vec<Duration> = (0..20).map(|i| TICK * i).collect();
        assert!(emissions_follow_the_schedule(&every_tick, TICK).is_err());
    }

    #[test]
    fn the_wait_holds_the_last_entry() {
        let last = TEARDOWN_BACKOFF_SCHEDULE[TEARDOWN_BACKOFF_SCHEDULE.len() - 1];
        assert_eq!(wait_after(TEARDOWN_BACKOFF_SCHEDULE.len() + 5), last);
    }
}
