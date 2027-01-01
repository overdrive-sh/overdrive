//! The concrete adapter of the five stop-intent ports over the intent store (feature
//! `restart-history-across-replacement`, ADR-0440, ADR-0446; feature-delta sections 3.4d, 3.4g and
//! 3.7.1).
//!
//! SCAFFOLD (restart-history-across-replacement): the name, the home, the constructor and the five
//! trait impls are the pinned shapes. Every operation is inert and semantically wrong on purpose:
//! nothing is written or read, so an acceptance test fails for the semantic reason (a missing key, a
//! standing intent that is not read) until DELIVER implements the contracts of the section 3.4d and
//! 3.4g port table over `IntentKey::for_workload_stopping`, `StopIntentV1::archive_for_store` and
//! `StopIntentV1::from_store_bytes`.

#![allow(
    clippy::unused_async,
    clippy::unused_self,
    clippy::missing_const_for_fn,
    reason = "SCAFFOLD: the inert bodies read no state and await nothing"
)]

use std::sync::Arc;

use async_trait::async_trait;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::stop_intent::{
    IntendedEnd, IntentState, ProbeKill, StopIntentClear, StopIntentCommit, StopIntentError,
    StopIntentFact, StopIntentRecord, StopIntentV1, StopIntentView, StopIntentWithdraw,
    WithdrawOutcome, WithdrawRefusal,
};
use overdrive_core::transition_reason::{StopReason, TerminalCondition};
use overdrive_core::wall_clock::UnixInstant;

/// The one adapter of the five stop-intent ports. It holds no `Clock`: each operation takes its
/// time from the `now` argument.
pub struct PersistentStopIntents {
    #[allow(dead_code, reason = "SCAFFOLD: the inert operations do not touch the store")]
    store: Arc<dyn IntentStore>,
}

impl PersistentStopIntents {
    /// Build the adapter over the node's intent store.
    #[must_use]
    pub fn new(store: Arc<dyn IntentStore>) -> Self {
        Self { store }
    }
}

#[async_trait]
impl StopIntentView for PersistentStopIntents {
    async fn standing(
        &self,
        _workload: &WorkloadId,
        _alloc: &AllocationId,
    ) -> Result<Option<StopIntentFact>, StopIntentError> {
        Ok(None)
    }
}

#[async_trait]
impl StopIntentRecord for PersistentStopIntents {
    async fn record(
        &self,
        _workload: &WorkloadId,
        alloc: &AllocationId,
        by: ProbeKill,
        now: UnixInstant,
    ) -> Result<StopIntentFact, StopIntentError> {
        let stopper = by.stopped_by();
        Ok(StopIntentV1 {
            allocation: alloc.clone(),
            recorded_at: now,
            end: IntendedEnd::Stopped {
                reason: StopReason::Stopped { by: stopper },
                terminal: Some(TerminalCondition::Stopped { by: stopper }),
                decider: by.into(),
            },
            state: IntentState::Recorded,
        })
    }
}

#[async_trait]
impl StopIntentCommit for PersistentStopIntents {
    async fn commit(
        &self,
        _workload: &WorkloadId,
        alloc: &AllocationId,
        own: IntendedEnd,
        now: UnixInstant,
    ) -> Result<StopIntentFact, StopIntentError> {
        Ok(StopIntentV1 {
            allocation: alloc.clone(),
            recorded_at: now,
            end: own,
            state: IntentState::Committed,
        })
    }
}

#[async_trait]
impl StopIntentWithdraw for PersistentStopIntents {
    async fn withdraw(
        &self,
        _workload: &WorkloadId,
        _alloc: &AllocationId,
        _by: ProbeKill,
    ) -> Result<WithdrawOutcome, StopIntentError> {
        Ok(WithdrawOutcome::NotWithdrawn(WithdrawRefusal::Absent))
    }
}

#[async_trait]
impl StopIntentClear for PersistentStopIntents {
    async fn clear(
        &self,
        _workload: &WorkloadId,
        _alloc: &AllocationId,
    ) -> Result<(), StopIntentError> {
        Ok(())
    }
}
