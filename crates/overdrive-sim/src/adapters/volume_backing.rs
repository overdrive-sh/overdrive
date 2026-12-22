//! `SimVolumeBacking` — the simulation twin of the volume pool port.
//!
//! GH #348. It models the observable behaviour of `LvmVolumeBacking`: an idempotent `ensure` that
//! runs report, create and activate (a scripted fault fails whichever of the three it reaches
//! first), a `claim_state` that reports `NotFound` for an absent or inactive volume, and the same
//! device-node name. A created volume starts inactive until its `ensure` activates it (a
//! documented conservative refinement, feature-delta). A parked `ensure` is the sim's in-flight
//! state. It holds no timer and does not model the `ensure` deadline (B-1): the adapter owns that
//! bound, and the sim returns by itself. The inspection and
//! fault-injection methods are test-support surface (`.claude/rules/design.md` scope note). A
//! backing has no "pool absent" route: it exists only after a probe found a pool; a node without
//! one composes `SimVolumePoolProbe::absent()` and the driver holds no backing.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::volume_backing::{
    ClaimState, VolumeBacking, VolumeBackingError, VolumeFacts, VolumePoolProbe, VolumePresence,
    VolumeProbeDetail, VolumeProbeError,
};
use overdrive_core::volume::{ByteCount, VolumeOperation, VolumeSize};
use parking_lot::Mutex;
use sha2::{Digest, Sha256};

/// Who holds a volume's exclusive claim.
#[derive(Clone, Default)]
enum Holder {
    /// Nobody has the device open.
    #[default]
    None,
    /// A holder whose claim lasts while `live()` is true.
    WhileLive(Arc<dyn Fn() -> bool + Send + Sync>),
}

impl fmt::Debug for Holder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::WhileLive(_) => f.write_str("WhileLive"),
        }
    }
}

/// One logical volume: created once, active while it has a device node.
#[derive(Debug, Default)]
struct Volume {
    /// The extents the volume holds, returned to the pool's free space on removal.
    size: u64,
    active: bool,
    holder: Holder,
}

/// Where a workload's scripted `ensure` pause stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PauseState {
    /// The next `ensure` parks after its create.
    Armed,
    /// An `ensure` is parked after its create.
    Parked,
}

/// The phase a stepped `reclaim` has completed and is parked after.
///
/// The conformance driver's `ReclaimBegin`, `ReclaimClaim`, `ReclaimZero` and `ReclaimRelease`
/// steps. The removal is the last phase and has no park: it ends the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReclaimPhase {
    /// `reclaim` was called and the volume is active (a present but inactive volume was
    /// activated first); it has taken no claim yet (the planner emitted it).
    Begun,
    /// The reclaimer holds the exclusive claim.
    Claimed,
    /// The device was zeroed under the claim.
    Zeroed,
    /// The claim is released; the removal has not run.
    Released,
}

/// Where a workload's stepped `reclaim` stands (test support; no entry means no gate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReclaimGate {
    /// `reclaim` parks after each phase until released.
    Armed,
    /// `reclaim` is parked after this phase.
    Parked(ReclaimPhase),
}

/// The modelled pool.
#[derive(Debug)]
struct Pool {
    free: u64,
    volumes: BTreeMap<WorkloadId, Volume>,
    volumes_created: usize,
    /// Per-workload pause: armed for the next `ensure`, or parked before activation.
    pauses: BTreeMap<WorkloadId, PauseState>,
    /// Per-workload step gate on `reclaim`; absent by default (production-shaped: no pause).
    reclaim_gates: BTreeMap<WorkloadId, ReclaimGate>,
    fail_next_command: bool,
    fail_next_claim_state: bool,
}

/// In-memory volume pool with scripted faults. Cheap to clone; clones share state.
#[derive(Clone, Debug)]
pub struct SimVolumeBacking {
    pool: Arc<Mutex<Pool>>,
    support: Arc<CallSupport>,
    ensure_resume: Arc<tokio::sync::Notify>,
    reclaim_resume: Arc<tokio::sync::Notify>,
}

/// Test support (launch supersession acceptance tests): counts the port calls the driver makes,
/// and parks one `claim_state` call in flight until the test releases it.
#[derive(Debug, Default)]
struct CallSupport {
    ensure_calls: AtomicUsize,
    claim_state_calls: AtomicUsize,
    park_claim_state: AtomicBool,
    claim_state_parked: AtomicBool,
    claim_state_release: tokio::sync::Notify,
    claim_state_released: AtomicBool,
}

/// The device-mapper node of the workload's volume: `/dev/mapper/overdrive-ovd--<hex>`, the dm
/// name `<vg>-<lv>` with the `-` of the `ovd-` prefix doubled (the hex has none).
fn device_node(workload: &WorkloadId) -> PathBuf {
    let digest = Sha256::digest(workload.as_str().as_bytes());
    PathBuf::from(format!("/dev/mapper/overdrive-ovd--{}", hex::encode(&digest[..16])))
}

fn command_failure(operation: VolumeOperation) -> VolumeBackingError {
    VolumeBackingError::PoolCommand {
        operation,
        source: std::io::Error::other("scripted lvm command failure"),
    }
}

impl SimVolumeBacking {
    /// A composed pool with `capacity` of free extents.
    #[must_use]
    pub fn with_capacity(capacity: VolumeSize) -> Self {
        let pool = Pool {
            free: capacity.bytes(),
            volumes: BTreeMap::new(),
            volumes_created: 0,
            pauses: BTreeMap::new(),
            reclaim_gates: BTreeMap::new(),
            fail_next_command: false,
            fail_next_claim_state: false,
        };
        Self {
            pool: Arc::new(Mutex::new(pool)),
            support: Arc::new(CallSupport::default()),
            ensure_resume: Arc::new(tokio::sync::Notify::new()),
            reclaim_resume: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Test support: how many times the driver called `ensure` (every call counts, whatever its
    /// result).
    #[must_use]
    pub fn ensure_calls(&self) -> usize {
        self.support.ensure_calls.load(Ordering::SeqCst)
    }

    /// Test support: how many times the driver called `claim_state` (every call counts,
    /// including one still parked by `park_next_claim_state`).
    #[must_use]
    pub fn claim_state_calls(&self) -> usize {
        self.support.claim_state_calls.load(Ordering::SeqCst)
    }

    /// Test support: the next `claim_state` call parks in flight (after it is counted) until
    /// `release_claim_state`, then answers as `claim_state` normally does.
    pub fn park_next_claim_state(&self) {
        self.support.claim_state_released.store(false, Ordering::SeqCst);
        self.support.park_claim_state.store(true, Ordering::SeqCst);
    }

    /// Test support: a `claim_state` call is parked in flight (set by `park_next_claim_state`).
    #[must_use]
    pub fn claim_state_parked(&self) -> bool {
        self.support.claim_state_parked.load(Ordering::SeqCst)
    }

    /// Test support: release the parked `claim_state` call.
    pub fn release_claim_state(&self) {
        self.support.claim_state_released.store(true, Ordering::SeqCst);
        self.support.claim_state_release.notify_waiters();
    }

    /// Volumes created so far (a repeat `ensure` does not add one).
    #[must_use]
    pub fn volumes_created(&self) -> usize {
        self.pool.lock().volumes_created
    }

    /// A VMM opens the workload's device exclusively (the claim becomes `Held`). A volume with no
    /// device node (absent or inactive) cannot be opened: the call changes nothing.
    ///
    /// # Panics
    /// If the claim is already held: a real second `O_EXCL` open fails `EBUSY`.
    pub fn hold_claim(&self, workload: &WorkloadId) {
        self.set_holder(workload, Holder::WhileLive(Arc::new(|| true)));
    }

    /// A VMM process opens the workload's device and holds its claim for as long as that process
    /// is live: the claim reads `Held` while `live()` is true and `Free` once it is false (the
    /// process's death closes its open and its in-flight I/O has drained). A test links the claim
    /// to a `SimVmm` process with `move || vmm.is_live(pid)`. Models a VMM whose lifetime owns the
    /// claim, such as the orphan a crashed control plane leaves behind; `hold_claim` plus `drain`
    /// models a claim that outlives its holder. Test support: no port method carries it.
    ///
    /// # Panics
    /// If the claim is already held: a real second `O_EXCL` open fails `EBUSY`.
    pub fn hold_claim_while_live(
        &self,
        workload: &WorkloadId,
        live: impl Fn() -> bool + Send + Sync + 'static,
    ) {
        self.set_holder(workload, Holder::WhileLive(Arc::new(live)));
    }

    /// The holder's in-flight I/O drained: the claim is released.
    pub fn drain(&self, workload: &WorkloadId) {
        if let Some(volume) = self.pool.lock().volumes.get_mut(workload) {
            volume.holder = Holder::None;
        }
    }

    /// The next `ensure` for the workload completes only its create effect and parks before
    /// activation (the conformance driver steps `LaunchEnsureCreate` / `LaunchEnsureActivate`).
    pub fn pause_ensure_after_create(&self, workload: &WorkloadId) {
        self.pool.lock().pauses.insert(workload.clone(), PauseState::Armed);
    }

    /// Release a parked `ensure` so it activates the volume. A pause armed but not yet reached is
    /// disarmed.
    pub fn resume_ensure(&self, workload: &WorkloadId) {
        self.pool.lock().pauses.remove(workload);
        self.ensure_resume.notify_waiters();
    }

    /// The pool has no free extent (the model's `PoolFull`).
    pub fn exhaust_space(&self) {
        self.pool.lock().free = 0;
    }

    /// The next `lvm` command fails (the model's `LaunchCmdFail`).
    pub fn fail_next_command(&self) {
        self.pool.lock().fail_next_command = true;
    }

    /// The next `claim_state` fails with `PoolCommand { operation: Claim }`, an `open(2)` failure
    /// other than `EBUSY` and `ENOENT` (one-shot: the call after it answers normally).
    pub fn fail_next_claim_state(&self) {
        self.pool.lock().fail_next_claim_state = true;
    }

    /// Node reboot: every volume is inactive (no device node) and every claim released.
    pub fn node_reboot(&self) {
        for volume in self.pool.lock().volumes.values_mut() {
            volume.active = false;
            volume.holder = Holder::None;
        }
    }

    /// A launch's `ensure` for `workload` is parked after its create effect
    /// (set by `pause_ensure_after_create`, cleared by `resume_ensure`). The
    /// conformance driver waits on it to step `LaunchEnsureCreate`.
    #[must_use]
    pub fn ensure_parked(&self, workload: &WorkloadId) -> bool {
        self.pool.lock().pauses.get(workload) == Some(&PauseState::Parked)
    }

    /// Test support (user-approved 2026-12-07, H1 option a): arm the step gate on `reclaim` for
    /// `workload`. Every `reclaim` of the workload then parks after each phase (`Begun`,
    /// `Claimed`, `Zeroed`, `Released`) until `release_reclaim_phase`, and the removal runs when
    /// the `Released` park is released. The gate stays armed across calls until
    /// `ungate_reclaim`. The default is no gate: an unarmed workload's `reclaim` runs straight
    /// through. No port method and no production type carries it (the conformance driver steps
    /// the spec's `ReclaimBegin` .. `ReclaimRemove` and `LvKill` one phase at a time).
    pub fn step_reclaim(&self, workload: &WorkloadId) {
        self.pool.lock().reclaim_gates.insert(workload.clone(), ReclaimGate::Armed);
    }

    /// Test support: the phase a stepped `reclaim` of `workload` has completed and is parked
    /// after; `None` when no `reclaim` is parked (no gate, none in flight, or the call ended).
    #[must_use]
    pub fn reclaim_parked_at(&self, workload: &WorkloadId) -> Option<ReclaimPhase> {
        match self.pool.lock().reclaim_gates.get(workload) {
            Some(ReclaimGate::Parked(phase)) => Some(*phase),
            _ => None,
        }
    }

    /// Test support: release the parked `reclaim` so it runs exactly the next phase, then parks
    /// again (or, from `Released`, runs the removal and returns). A no-op when none is parked.
    pub fn release_reclaim_phase(&self, workload: &WorkloadId) {
        if let Some(gate @ ReclaimGate::Parked(_)) =
            self.pool.lock().reclaim_gates.get_mut(workload)
        {
            *gate = ReclaimGate::Armed;
        }
        self.reclaim_resume.notify_waiters();
    }

    /// Test support: remove the step gate; a parked `reclaim` runs on to its end.
    pub fn ungate_reclaim(&self, workload: &WorkloadId) {
        self.pool.lock().reclaim_gates.remove(workload);
        self.reclaim_resume.notify_waiters();
    }

    fn set_holder(&self, workload: &WorkloadId, holder: Holder) {
        if let Some(volume) = self.pool.lock().volumes.get_mut(workload).filter(|v| v.active) {
            let held = match &volume.holder {
                Holder::None => false,
                Holder::WhileLive(live) => live(),
            };
            assert!(
                !held,
                "the claim on {workload} is already held: a second O_EXCL open is EBUSY"
            );
            volume.holder = holder;
        }
    }

    /// The report and create steps of `ensure`; the volume exists (inactive or active) on `Ok`.
    fn report_and_create(
        &self,
        workload: &WorkloadId,
        size: VolumeSize,
    ) -> Result<(), VolumeBackingError> {
        let mut pool = self.pool.lock();
        // An armed fault lands on the next command the ensure reaches. A scripted pause means the
        // test places the fault inside the parked window, so it lands on the activate.
        if !pool.pauses.contains_key(workload) && std::mem::take(&mut pool.fail_next_command) {
            return Err(command_failure(VolumeOperation::Report));
        }
        if pool.volumes.contains_key(workload) {
            return Ok(());
        }
        if size.bytes() > pool.free {
            return Err(VolumeBackingError::InsufficientSpace {
                needed: size,
                free: ByteCount::new(pool.free),
            });
        }
        pool.free -= size.bytes();
        pool.volumes.insert(workload.clone(), Volume { size: size.bytes(), ..Volume::default() });
        pool.volumes_created += 1;
        drop(pool);
        Ok(())
    }

    /// Park before activation when a pause is armed for `workload`, until `resume_ensure`.
    async fn park_if_armed(&self, workload: &WorkloadId) {
        {
            let mut pool = self.pool.lock();
            match pool.pauses.get_mut(workload) {
                Some(state @ PauseState::Armed) => *state = PauseState::Parked,
                _ => return,
            }
        }
        let _unpark = UnparkOnDrop { pool: &self.pool, workload };
        loop {
            let resumed = self.ensure_resume.notified();
            tokio::pin!(resumed);
            resumed.as_mut().enable();
            if !self.ensure_parked(workload) {
                return;
            }
            resumed.await;
        }
    }

    /// The activate step of `ensure`: an armed fault fails it, else the volume becomes active.
    fn activate(&self, workload: &WorkloadId) -> Result<(), VolumeBackingError> {
        let mut pool = self.pool.lock();
        if std::mem::take(&mut pool.fail_next_command) {
            return Err(command_failure(VolumeOperation::Activate));
        }
        if let Some(volume) = pool.volumes.get_mut(workload) {
            volume.active = true;
        }
        drop(pool);
        Ok(())
    }

    /// The activate step of `reclaim`: a present but inactive volume is activated first. An armed
    /// fault fails it. An absent volume has nothing to activate.
    fn activate_for_reclaim(&self, workload: &WorkloadId) -> Result<(), VolumeBackingError> {
        let mut pool = self.pool.lock();
        if pool.volumes.get(workload).is_none_or(|volume| volume.active) {
            return Ok(());
        }
        if std::mem::take(&mut pool.fail_next_command) {
            return Err(command_failure(VolumeOperation::Activate));
        }
        if let Some(volume) = pool.volumes.get_mut(workload) {
            volume.active = true;
        }
        drop(pool);
        Ok(())
    }

    /// The exclusive open of `reclaim`: refused `Held` while another opener's claim is live, else
    /// the claim is held until the returned guard drops (the guard also drops with a cancelled
    /// call, as a dead process closes its open).
    fn take_claim<'a>(
        &'a self,
        workload: &'a WorkloadId,
    ) -> Result<ReclaimClaim<'a>, VolumeBackingError> {
        let mut pool = self.pool.lock();
        let Some(volume) = pool.volumes.get_mut(workload) else {
            return Err(VolumeBackingError::NotFound { workload: workload.clone() });
        };
        let held = match &volume.holder {
            Holder::None => false,
            Holder::WhileLive(live) => live(),
        };
        if held {
            return Err(VolumeBackingError::Held { workload: workload.clone() });
        }
        volume.holder = Holder::WhileLive(Arc::new(|| true));
        drop(pool);
        Ok(ReclaimClaim { pool: &self.pool, workload })
    }

    /// The zero step of `reclaim`, under the claim: an armed fault fails it.
    fn zero(&self) -> Result<(), VolumeBackingError> {
        if std::mem::take(&mut self.pool.lock().fail_next_command) {
            return Err(command_failure(VolumeOperation::Zero));
        }
        Ok(())
    }

    /// The removal step of `reclaim`: the extents return to the pool. An armed fault kills it,
    /// leaving the volume present and inactive (no device node).
    fn remove(&self, workload: &WorkloadId) -> Result<(), VolumeBackingError> {
        let mut pool = self.pool.lock();
        if std::mem::take(&mut pool.fail_next_command) {
            if let Some(volume) = pool.volumes.get_mut(workload) {
                volume.active = false;
            }
            return Err(command_failure(VolumeOperation::Remove));
        }
        if let Some(volume) = pool.volumes.remove(workload) {
            pool.free += volume.size;
        }
        drop(pool);
        Ok(())
    }

    /// A failed `ensure` leaves no pause armed for the workload.
    fn disarm(&self, workload: &WorkloadId) {
        self.pool.lock().pauses.remove(workload);
    }

    /// Called by `reclaim` after each phase. When a step gate is armed for `workload` it parks
    /// after `phase` until released; with no gate it returns at once, so an ungated `reclaim` is
    /// unchanged.
    async fn park_after(&self, workload: &WorkloadId, phase: ReclaimPhase) {
        {
            let mut pool = self.pool.lock();
            match pool.reclaim_gates.get_mut(workload) {
                Some(gate @ ReclaimGate::Armed) => *gate = ReclaimGate::Parked(phase),
                _ => return,
            }
        }
        let _unpark = UnparkReclaimOnDrop { pool: &self.pool, workload };
        loop {
            let resumed = self.reclaim_resume.notified();
            tokio::pin!(resumed);
            resumed.as_mut().enable();
            if self.reclaim_parked_at(workload).is_none() {
                return;
            }
            resumed.await;
        }
    }
}

/// Clears a parked entry when the parked `ensure` future is dropped, so a dropped `ensure` reads
/// as not parked.
struct UnparkOnDrop<'a> {
    pool: &'a Mutex<Pool>,
    workload: &'a WorkloadId,
}

impl Drop for UnparkOnDrop<'_> {
    fn drop(&mut self) {
        let mut pool = self.pool.lock();
        if pool.pauses.get(self.workload) == Some(&PauseState::Parked) {
            pool.pauses.remove(self.workload);
        }
    }
}

/// The exclusive claim a `reclaim` holds on the device; dropping it releases the claim.
struct ReclaimClaim<'a> {
    pool: &'a Mutex<Pool>,
    workload: &'a WorkloadId,
}

impl Drop for ReclaimClaim<'_> {
    fn drop(&mut self) {
        if let Some(volume) = self.pool.lock().volumes.get_mut(self.workload) {
            volume.holder = Holder::None;
        }
    }
}

/// Re-arms a parked reclaim gate when the parked `reclaim` future is dropped (the control plane
/// crashed mid-reclaim), so the dropped call reads as not parked and the next call parks afresh.
struct UnparkReclaimOnDrop<'a> {
    pool: &'a Mutex<Pool>,
    workload: &'a WorkloadId,
}

impl Drop for UnparkReclaimOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(gate @ ReclaimGate::Parked(_)) =
            self.pool.lock().reclaim_gates.get_mut(self.workload)
        {
            *gate = ReclaimGate::Armed;
        }
    }
}

#[async_trait]
impl VolumeFacts for SimVolumeBacking {
    async fn presence(&self, workload: &WorkloadId) -> Result<VolumePresence, VolumeBackingError> {
        let mut pool = self.pool.lock();
        if std::mem::take(&mut pool.fail_next_command) {
            return Err(command_failure(VolumeOperation::Report));
        }
        let listed = pool.volumes.contains_key(workload);
        drop(pool);
        Ok(if listed { VolumePresence::Present } else { VolumePresence::Absent })
    }
}

#[async_trait]
impl VolumeBacking for SimVolumeBacking {
    async fn ensure(
        &self,
        workload: &WorkloadId,
        size: VolumeSize,
    ) -> Result<PathBuf, VolumeBackingError> {
        self.support.ensure_calls.fetch_add(1, Ordering::SeqCst);
        if let Err(error) = self.report_and_create(workload, size) {
            self.disarm(workload);
            return Err(error);
        }
        self.park_if_armed(workload).await;
        self.activate(workload)?;
        Ok(device_node(workload))
    }

    async fn claim_state(&self, workload: &WorkloadId) -> Result<ClaimState, VolumeBackingError> {
        self.support.claim_state_calls.fetch_add(1, Ordering::SeqCst);
        if self.support.park_claim_state.swap(false, Ordering::SeqCst) {
            self.support.claim_state_parked.store(true, Ordering::SeqCst);
            loop {
                let released = self.support.claim_state_release.notified();
                tokio::pin!(released);
                released.as_mut().enable();
                if self.support.claim_state_released.load(Ordering::SeqCst) {
                    break;
                }
                released.await;
            }
            self.support.claim_state_parked.store(false, Ordering::SeqCst);
        }
        let holder = {
            let mut pool = self.pool.lock();
            if std::mem::take(&mut pool.fail_next_claim_state) {
                return Err(command_failure(VolumeOperation::Claim));
            }
            match pool.volumes.get(workload) {
                Some(volume) if volume.active => volume.holder.clone(),
                _ => return Err(VolumeBackingError::NotFound { workload: workload.clone() }),
            }
        };
        let held = match holder {
            Holder::None => false,
            Holder::WhileLive(live) => live(),
        };
        Ok(if held { ClaimState::Held } else { ClaimState::Free })
    }

    // Activate (before the `Begun` park), claim, zero, release, remove, parking after `Begun`, `Claimed`, `Zeroed` and
    // `Released` when a step gate is armed. A scripted command failure on the removal (the model's
    // `LvKill`) leaves the volume present and inactive. A failed or cancelled call restarts from
    // the beginning on the next call: no progress is kept.
    async fn reclaim(&self, workload: &WorkloadId) -> Result<(), VolumeBackingError> {
        self.activate_for_reclaim(workload)?;
        self.park_after(workload, ReclaimPhase::Begun).await;
        if !self.pool.lock().volumes.contains_key(workload) {
            return Ok(());
        }
        let claim = self.take_claim(workload)?;
        self.park_after(workload, ReclaimPhase::Claimed).await;
        self.zero()?;
        self.park_after(workload, ReclaimPhase::Zeroed).await;
        drop(claim);
        self.park_after(workload, ReclaimPhase::Released).await;
        self.remove(workload)
    }
}

/// The probe twin of [`SimVolumeBacking`]: what the composition root receives
/// from `VmAdapters.volume_pool` in a simulated node.
#[derive(Debug)]
pub struct SimVolumePoolProbe {
    outcome: ProbeOutcome,
}

#[derive(Debug)]
enum ProbeOutcome {
    Composed(SimVolumeBacking),
    Absent,
    Failing(VolumeProbeError),
}

impl SimVolumePoolProbe {
    /// A node whose pool passed its probe: `probe()` yields `Some` backing over `backing`.
    #[must_use]
    pub const fn composed(backing: SimVolumeBacking) -> Self {
        Self { outcome: ProbeOutcome::Composed(backing) }
    }

    /// A node with no labelled partition: `probe()` yields `None`.
    #[must_use]
    pub const fn absent() -> Self {
        Self { outcome: ProbeOutcome::Absent }
    }

    /// A node whose present pool is broken: `probe()` yields `error`.
    #[must_use]
    pub const fn failing(error: VolumeProbeError) -> Self {
        Self { outcome: ProbeOutcome::Failing(error) }
    }
}

#[async_trait]
impl VolumePoolProbe for SimVolumePoolProbe {
    async fn probe(&self) -> Result<Option<Arc<dyn VolumeBacking>>, VolumeProbeError> {
        match &self.outcome {
            ProbeOutcome::Composed(backing) => {
                Ok(Some(Arc::new(backing.clone()) as Arc<dyn VolumeBacking>))
            }
            ProbeOutcome::Absent => Ok(None),
            ProbeOutcome::Failing(error) => {
                Err(VolumeProbeError { scenario: error.scenario, detail: replay(&error.detail) })
            }
        }
    }
}

/// The probe may be called again, and an `io::Error` is not `Clone`: the scripted detail is
/// replayed field for field (an `Io` keeps its kind and text). A variant added to the
/// `#[non_exhaustive]` detail later is replayed as an `Io` carrying its rendered text.
fn replay(detail: &VolumeProbeDetail) -> VolumeProbeDetail {
    match detail {
        VolumeProbeDetail::Io(error) => {
            VolumeProbeDetail::Io(std::io::Error::new(error.kind(), error.to_string()))
        }
        VolumeProbeDetail::CommandFailed { exit_status, stderr } => {
            VolumeProbeDetail::CommandFailed { exit_status: *exit_status, stderr: stderr.clone() }
        }
        VolumeProbeDetail::AmbiguousLabel { nodes } => {
            VolumeProbeDetail::AmbiguousLabel { nodes: nodes.clone() }
        }
        VolumeProbeDetail::NodeMissing { path } => {
            VolumeProbeDetail::NodeMissing { path: path.clone() }
        }
        other => VolumeProbeDetail::Io(std::io::Error::other(other.to_string())),
    }
}
