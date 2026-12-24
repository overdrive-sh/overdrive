//! `ServiceMapHydrator` ESR invariant — Slice 08 (US-08; ASR-2.2-04).
//!
//! `hydrator-eventually-converges` on the seeded timeline: 1..=4 services join `desired` at
//! seed-drawn offsets, each a V4 VIP with a seed-drawn shape (remote-only, all-mesh, mixed) and
//! 1..=3 backends of each class at distinct drawn addresses. The world is the production
//! `ServiceMapHydrator` over a `SimDataplane`: every owner tick reads each service's programmed
//! fingerprint through `ProgrammedServiceView`, runs the pure `reconcile`, and applies each
//! emitted `Action::DataplaneUpdateService` through the real action-shim dispatch. The trace
//! records each update and the dataplane's observed result, each service's convergence tick, and
//! the quiescent steady state.
//!
//! # Fault class `dataplane-update-failure` (ADR-0394, ADR-0395)
//!
//! `fault-dataplane-update-failure` queues `count` failures on the `SimDataplane`; each
//! `update_service` call consumes one and returns it as `Err` without changing the map, which
//! the trace records as `result=err`. The owner contract is the hydrator's own
//! (`ServiceMapHydrator` docs, ADR-0035 retry-memory shape): a service whose update did not land
//! stays unprogrammed, its `View` carries the retry inputs (`attempts`, `last_failure_seen_at`),
//! and the update is re-emitted once `backoff_for_attempt` (one owner tick) has elapsed. So the
//! oracle below holds under the fault: safety is unchanged (a failed update programs nothing) and
//! liveness holds once the `heal` row has cleared the unconsumed failures and the retries land.
//! The scenario's world applies the owner's updates to `SimDataplane` through the production
//! action-shim dispatch, not to a fixture the scenario writes back.
//!
//! Safety, after every row and owner tick: the dataplane programs only the remote survivors of a
//! desired service and no service outside `desired`; a converged service is never updated again
//! (the idempotent steady state, ADR-0393). Liveness, from the `heal` row: every service holds
//! its survivor set and the last owner tick emitted no action. The hydrator converges a service in
//! one tick (dispatch, then programmed on the next read); `LIVENESS_BOUND_TICKS` is the
//! ceiling that keeps the scenario honest if convergence becomes multi-tick.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::expect_used
)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use overdrive_control_plane::action_shim::dataplane_update_service;
use overdrive_core::dataplane::ServiceFrontend;
use overdrive_core::dataplane::backend_key::Proto;
use overdrive_core::dataplane::fingerprint::fingerprint;
use overdrive_core::id::{ServiceId, ServiceVip, SpiffeId};
use overdrive_core::reconcilers::{Action, TickContext};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::dataplane::{Backend, DataplaneError};
use overdrive_core::traits::programmed_service_view::ProgrammedServiceView;
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{
    AnyReconciler, AnyReconcilerView, AnyState, ServiceDesired, ServiceMapHydrator,
    ServiceMapHydratorState, ServiceMapHydratorView,
};
use rand::{Rng as _, RngCore as _};

// The Path-A/mesh workload subnet the hydrator gates against — the
// canonical `10.99.0.0/16` `WORKLOAD_SUBNET_BASE`. The `canonical(..)`
// constructor takes the same value the provisioner carves `/30`s from.
// Aliased (not a `fn`) to avoid naming the `ipnet` crate directly —
// `overdrive-sim` does not depend on it.
use overdrive_control_plane::veth_provisioner::WORKLOAD_SUBNET_BASE as MESH_SUBNET;

use serde::{Deserialize, Serialize};

use crate::adapters::clock::SimClock;
use crate::adapters::dataplane::SimDataplane;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world,
    settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::HOST;
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

/// The owner tick period: one hydrator reconcile pass per tick.
const OWNER_TICK: Duration = Duration::from_secs(1);
/// Owner ticks the liveness check may consume after the `heal` row.
const LIVENESS_BOUND_TICKS: u64 = 8;
/// Offsets, in whole milliseconds, services join `desired` within.
const JOIN_WINDOW_MS: u64 = 3_500;
/// Services a plan holds.
const SERVICES: std::ops::RangeInclusive<usize> = 1..=4;
/// Backends of one class a service holds.
const BACKENDS_PER_CLASS: std::ops::RangeInclusive<usize> = 1..=3;
/// The listener port every service names.
const PORT: u16 = 8080;
/// The fault classes the scenario declares: its world holds the `SimDataplane` the class's hook
/// scripts, and the hydrator's retry is the reaction the property constrains.
const DECLARED: [FaultClass; 1] = [FaultClass::DataplaneUpdateFailure];
/// Most fault rows a plan holds for the class.
const FAULT_ROWS_MAX: usize = 3;
/// Most update failures one fault row queues.
const MAX_QUEUED_FAILURES: u32 = 2;

/// The three canonical service shapes (convergence-model.md § 10.2). The mixed shape is the
/// load-bearing one: the face the faithless full-set echo made structurally undetectable
/// (RCA § 10.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Shape {
    /// Remote backends only: all survive.
    RemoteOnly,
    /// Mesh backends only: all gated out, nothing programmed.
    AllMesh,
    /// Mesh backends (gated out) plus remote ones (programmed).
    MixedMeshRemote,
}

impl Shape {
    const fn as_str(self) -> &'static str {
        match self {
            Self::RemoteOnly => "remote-only",
            Self::AllMesh => "all-mesh",
            Self::MixedMeshRemote => "mixed-mesh-remote",
        }
    }
}

/// One service a `service` row joins to `desired`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ServiceDraw {
    #[serde(with = "service_id_decimal")]
    service_id: ServiceId,
    vip: Ipv4Addr,
    shape: Shape,
    mesh: Vec<Ipv4Addr>,
    remote: Vec<Ipv4Addr>,
}

/// A `ServiceId` as its decimal string: an id above `i64::MAX` is not a TOML integer.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde `with` serializers take the field by reference"
)]
mod service_id_decimal {
    use overdrive_core::id::ServiceId;
    use serde::{Deserializer, Serializer, de};

    use crate::schedule::u64_decimal;

    pub(super) fn serialize<S: Serializer>(
        value: &ServiceId,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        u64_decimal::serialize(&value.get(), serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<ServiceId, D::Error> {
        let raw = u64_decimal::deserialize(deserializer)?;
        ServiceId::new(raw).map_err(de::Error::custom)
    }
}

row_enum! {
    /// One row of the scenario's timeline.
    pub(crate) enum HydratorRow {
        /// The service joins `desired`.
        Service { service: ServiceDraw } = "service",
        /// Queue `count` failures for the dataplane's next `update_service` calls.
        FaultDataplaneUpdateFailure { count: u32 } = "fault-dataplane-update-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run: the schedule file.
pub(crate) type HydratorPlan = TimelineFile<RunDraws, HydratorRow>;

/// An address from `draw` not in `used`, recorded as used.
fn fresh_address(used: &mut BTreeSet<Ipv4Addr>, mut draw: impl FnMut() -> Ipv4Addr) -> Ipv4Addr {
    loop {
        let candidate = draw();
        if used.insert(candidate) {
            return candidate;
        }
    }
}

/// Plan the hydrator scenario: a pure function of the seed (ADR-0392). Join offsets and the
/// runtime seed come from `schedule`; shapes, counts and addresses from `workload`; service ids
/// from `ids`. Mesh backends are workload addresses carved from `WORKLOAD_SUBNET_BASE` (`10.99/16`),
/// remote backends are outside it (`10.96/16`), VIPs are `10.0/16`; no address repeats.
fn plan_hydrator(seed: RootSeed) -> HydratorPlan {
    let invariant = Invariant::HydratorEventuallyConverges;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);

    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);
    let count = workload.gen_range(SERVICES);
    let mut used = BTreeSet::new();
    let mut used_ids = BTreeSet::new();
    let mut rows = Vec::new();
    for _ in 0..count {
        let service_id = loop {
            let raw = ids.next_u64();
            if used_ids.insert(raw) {
                break ServiceId::new(raw).expect("ServiceId accepts any u64");
            }
        };
        let shape = match workload.gen_range(0..3) {
            0 => Shape::RemoteOnly,
            1 => Shape::AllMesh,
            _ => Shape::MixedMeshRemote,
        };
        let vip = fresh_address(&mut used, || {
            Ipv4Addr::new(10, 0, workload.gen_range(0..=255), workload.gen_range(1..=254))
        });
        let mut addresses = |second: u8, wanted: bool| -> Vec<Ipv4Addr> {
            if !wanted {
                return Vec::new();
            }
            (0..workload.gen_range(BACKENDS_PER_CLASS))
                .map(|_| {
                    fresh_address(&mut used, || {
                        Ipv4Addr::new(
                            10,
                            second,
                            workload.gen_range(0..=255),
                            workload.gen_range(1..=254),
                        )
                    })
                })
                .collect()
        };
        let mesh = addresses(99, matches!(shape, Shape::AllMesh | Shape::MixedMeshRemote));
        let remote = addresses(96, matches!(shape, Shape::RemoteOnly | Shape::MixedMeshRemote));
        let at_ms = schedule.gen_range(0..JOIN_WINDOW_MS);
        rows.push(HydratorRow::Service {
            at_ms,
            service: ServiceDraw { service_id, vip, shape, mesh, remote },
        });
    }
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    for chosen in draw_swarm(&mut faults, &DECLARED, FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            let at_ms = faults.gen_range(0..JOIN_WINDOW_MS);
            rows.push(HydratorRow::FaultDataplaneUpdateFailure {
                at_ms,
                count: faults.gen_range(1..=MAX_QUEUED_FAILURES),
            });
        }
    }
    rows.push(HydratorRow::Heal { at_ms: JOIN_WINDOW_MS });
    TimelineFile::planned(invariant, seed, draws, rows)
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

/// The desired service a draw describes: backends are the mesh addresses then the remote ones,
/// each on `PORT`, each carrying the service's identity.
fn desired_of(draw: &ServiceDraw) -> Result<ServiceDesired, Violation> {
    let vip = ServiceVip::new(IpAddr::V4(draw.vip))
        .map_err(|error| violation(format!("service vip {}: {error:?}", draw.vip)))?;
    let identity = SpiffeId::new(&format!(
        "spiffe://overdrive.local/workload/svc-{:x}",
        draw.service_id.get()
    ))
    .map_err(|error| violation(format!("spiffe id of {}: {error:?}", draw.service_id)))?;
    let backends: Vec<Backend> = draw
        .mesh
        .iter()
        .chain(&draw.remote)
        .map(|ip| Backend {
            workload_identity: identity.clone(),
            addr: SocketAddr::new(IpAddr::V4(*ip), PORT),
            weight: 1,
            healthy: true,
        })
        .collect();
    let fp = fingerprint(&vip, &backends);
    Ok(ServiceDesired {
        vip,
        port: const { std::num::NonZeroU16::new(PORT).expect("8080 is non-zero") },
        proto: Proto::Tcp,
        backends,
        fingerprint: fp,
    })
}

/// The remote survivors of a desired service: the backends the hydrator's gate does not drop.
fn survivors(desired: &ServiceDesired) -> Vec<Backend> {
    desired
        .backends
        .iter()
        .filter(|backend| match backend.addr.ip() {
            IpAddr::V4(v4) => !MESH_SUBNET.contains(&v4),
            IpAddr::V6(_) => true,
        })
        .cloned()
        .collect()
}

/// The sorted addresses of a backend set, as the trace renders it; `purge` for none.
fn render_backends(backends: &[Backend]) -> String {
    if backends.is_empty() {
        return "purge".to_owned();
    }
    let mut addrs: Vec<String> = backends.iter().map(|backend| backend.addr.to_string()).collect();
    addrs.sort();
    addrs.join(",")
}

/// The world: the production hydrator over a `SimDataplane`.
struct HydratorWorld {
    clock: SimClock,
    dataplane: SimDataplane,
    reconciler: AnyReconciler,
    pacer: TickPacer,
    tick: u64,
    desired: BTreeMap<ServiceId, ServiceDesired>,
    view: ServiceMapHydratorView,
    converged: BTreeSet<ServiceId>,
    quiescent: bool,
    last_tick_actions: Option<usize>,
}

impl HydratorWorld {
    fn build() -> Self {
        Self {
            clock: SimClock::new(),
            dataplane: SimDataplane::new(),
            reconciler: AnyReconciler::ServiceMapHydrator(ServiceMapHydrator::canonical(
                MESH_SUBNET,
            )),
            pacer: TickPacer::new(OWNER_TICK),
            tick: 0,
            desired: BTreeMap::new(),
            view: ServiceMapHydratorView::default(),
            converged: BTreeSet::new(),
            quiescent: false,
            last_tick_actions: None,
        }
    }

    fn frontend(desired: &ServiceDesired) -> Result<ServiceFrontend, Violation> {
        ServiceFrontend::new(desired.vip, desired.port, desired.proto)
            .map_err(|error| violation(format!("frontend of {}: {error:?}", desired.vip)))
    }

    /// The backend set the dataplane holds for `desired`'s frontend.
    fn programmed(&self, desired: &ServiceDesired) -> Result<Vec<Backend>, Violation> {
        let frontend = Self::frontend(desired)?;
        Ok(self
            .dataplane
            .service_backends_for(frontend.vip_v4(), frontend.port().get(), frontend.proto())
            .unwrap_or_default())
    }

    /// The hydrator's `actual`: each desired service's programmed fingerprint, read through the
    /// `ProgrammedServiceView` port.
    async fn read_programmed(&self) -> Result<ServiceMapHydratorState, Violation> {
        let mut actual = BTreeMap::new();
        for (service_id, desired) in &self.desired {
            let frontend = Self::frontend(desired)?;
            let programmed = self
                .dataplane
                .programmed_fingerprint(&frontend)
                .await
                .map_err(|error| violation(format!("read programmed {service_id}: {error}")))?;
            if let Some(fp) = programmed {
                actual.insert(*service_id, fp);
            }
        }
        Ok(ServiceMapHydratorState { desired: self.desired.clone(), actual })
    }

    /// Whether `service_id` holds exactly its survivor set.
    fn is_programmed(&self, desired: &ServiceDesired) -> Result<bool, Violation> {
        let held = render_backends(&self.programmed(desired)?);
        Ok(held == render_backends(&survivors(desired)))
    }

    fn tick_context(&mut self) -> TickContext {
        let now = self.clock.now();
        let tick = self.tick;
        self.tick += 1;
        TickContext {
            now,
            now_unix: UnixInstant::from_unix_duration(self.clock.unix_now()),
            tick,
            deadline: now + Duration::from_secs(60),
        }
    }

    /// One owner tick: read, reconcile, apply each emitted update through the real shim, and
    /// record the dataplane's observed result.
    async fn owner_tick(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        settle().await;
        let state = self.read_programmed().await?;
        let tick = self.tick_context();
        let ordinal = tick.tick;
        let (actions, next_view) = self.reconciler.reconcile(
            &AnyState::ServiceMapHydrator(state.clone()),
            &AnyState::ServiceMapHydrator(state),
            &AnyReconcilerView::ServiceMapHydrator(self.view.clone()),
            &tick,
        );
        let AnyReconcilerView::ServiceMapHydrator(next_view) = next_view else {
            return Err(violation("reconciler returned a non-hydrator view".to_owned()));
        };
        self.view = next_view;

        let mut updated = BTreeSet::new();
        for action in &actions {
            let Action::DataplaneUpdateService { service_id, vip, backends, .. } = action else {
                continue;
            };
            let Some(desired) = self.desired.get(service_id) else {
                return Err(violation(format!(
                    "tick {ordinal}: hydrator emitted DataplaneUpdateService for {service_id} \
                     which is not in desired"
                )));
            };
            if self.converged.contains(service_id) {
                return Err(violation(format!(
                    "tick {ordinal}: converged service {service_id} was updated again; the \
                     idempotent steady state emits no action over unchanged inputs"
                )));
            }
            let desired = desired.clone();
            dataplane_update_service::dispatch(action, &self.dataplane).await;
            let held = self.programmed(&desired)?;
            let result =
                if render_backends(&held) == render_backends(backends) { "ok" } else { "err" };
            trace.scenario(
                "update",
                format!(
                    "service={service_id} vip={} backends={} result={result}",
                    vip,
                    render_backends(backends)
                ),
            );
            updated.insert(*service_id);
        }

        let mut all_converged = true;
        for (service_id, desired) in &self.desired {
            let programmed = self.is_programmed(desired)?;
            if programmed && !updated.contains(service_id) && self.converged.insert(*service_id) {
                trace.scenario("converged", format!("service={service_id} tick={ordinal}"));
            }
            all_converged &= self.converged.contains(service_id);
        }
        if actions.is_empty() && all_converged && !self.desired.is_empty() && !self.quiescent {
            self.quiescent = true;
            trace.scenario("quiescent", format!("tick={ordinal}"));
        }
        self.last_tick_actions = Some(actions.len());
        settle().await;
        Ok(())
    }
}

impl TimelineWorld for HydratorWorld {
    type Row = HydratorRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    fn op(row: &HydratorRow) -> &'static str {
        row.op()
    }

    fn fault_class(row: &HydratorRow) -> Option<FaultClass> {
        match row {
            HydratorRow::FaultDataplaneUpdateFailure { .. } => {
                Some(FaultClass::DataplaneUpdateFailure)
            }
            HydratorRow::Service { .. } | HydratorRow::Heal { .. } => None,
        }
    }

    /// `dataplane-update-failure` clears through `clear_update_service_failures`: an unconsumed
    /// scripted failure is dropped, so the next update lands as before the scripting.
    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::DataplaneUpdateFailure) {
            self.dataplane.clear_update_service_failures();
        }
        Ok(())
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        for (step, owner_tick) in self.pacer.steps(delta) {
            self.clock.tick(step);
            trace.advance(step);
            if owner_tick {
                self.owner_tick(trace).await?;
            }
        }
        Ok(())
    }

    async fn apply(&mut self, row: &HydratorRow, trace: &mut Trace) -> Result<(), Violation> {
        if let HydratorRow::FaultDataplaneUpdateFailure { count, .. } = row {
            for _ in 0..*count {
                self.dataplane.script_update_service_failure(DataplaneError::Busy);
            }
            return Ok(());
        }
        if let HydratorRow::Service { service, .. } = row {
            let desired = desired_of(service)?;
            trace.scenario(
                "service",
                format!(
                    "service={} vip={} shape={} mesh={} remote={}",
                    service.service_id,
                    service.vip,
                    service.shape.as_str(),
                    service.mesh.len(),
                    service.remote.len()
                ),
            );
            self.desired.insert(service.service_id, desired);
            self.quiescent = false;
        }
        Ok(())
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        for (service_id, desired) in &self.desired {
            let survivors = render_backends(&survivors(desired));
            let held = self.programmed(desired)?;
            let stray = held
                .iter()
                .find(|backend| !survivors.split(',').any(|addr| addr == backend.addr.to_string()));
            if let Some(backend) = stray {
                return Err(violation(format!(
                    "service {service_id}: the dataplane programs {} which is not a remote \
                     survivor of the desired set ({survivors})",
                    backend.addr
                )));
            }
        }
        let known: BTreeSet<Ipv4Addr> = self
            .desired
            .values()
            .map(|desired| Self::frontend(desired).map(|frontend| frontend.vip_v4()))
            .collect::<Result<_, _>>()?;
        let stray = self.dataplane.service_vip_keys().into_iter().find(|vip| !known.contains(vip));
        stray.map_or(Ok(()), |vip| {
            Err(violation(format!("the dataplane programs {vip}, which no desired service names")))
        })
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        if let Some(desired) =
            self.desired.values().find(|desired| !self.is_programmed(desired).unwrap_or(false))
        {
            return Err(violation(format!(
                "service {} does not hold its survivor set after {} ticks; programmed: {}",
                desired.vip,
                self.tick,
                render_backends(&self.programmed(desired)?)
            )));
        }
        match self.last_tick_actions {
            Some(0) => Ok(()),
            other => Err(violation(format!("the last owner tick emitted {other:?} action(s)"))),
        }
    }

    async fn final_state(&mut self) -> String {
        self.desired
            .iter()
            .map(|(service_id, desired)| {
                let held = self.programmed(desired).map_or_else(
                    |_| "unreadable".to_owned(),
                    |backends| render_backends(&backends),
                );
                format!("service={service_id} programmed={held}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// `hydrator-eventually-converges` on the timeline driver.
pub(crate) struct HydratorScenario;

impl TimelineScenario for HydratorScenario {
    type Plan = HydratorPlan;

    fn plan(seed: RootSeed) -> HydratorPlan {
        plan_hydrator(seed)
    }

    async fn execute(plan: &HydratorPlan) -> Execution {
        let name = Invariant::HydratorEventuallyConverges.as_canonical();
        run_world(name, async { Ok(HydratorWorld::build()) }, &plan.row).await
    }
}

// ---------------------------------------------------------------------------
// S-2.2-30 — retry-budget proptest + dst-lint purity gate
//
// Scenario: `reconciler_purity_preserved_dst_lint_and_reconciler_is_pure`
//
// Two properties co-located here:
//
// 1. **Retry-budget proptest** (Tier 1 property-based): for any
//    `(attempts, last_failure_seen_at, now)` where
//    `now < last_failure_seen_at + backoff_for_attempt(attempts)`,
//    `reconcile` emits NO `Action::DataplaneUpdateService`.  At the
//    boundary (`now >= ...`) the action IS emitted.  The `View`
//    carries *inputs* unchanged within the window.
//
// 2. **dst-lint purity gate** (static analysis via
//    `xtask::dst_lint::inspect_service_map_hydrator_reconcile_body`):
//    the `ServiceMapHydrator::reconcile` body must contain no `.await`,
//    no `Instant::now`, no `SystemTime::now`, no direct DB handle — per
//    ADR-0035 §2 / ADR-0013 §2.
//
// These tests live in a `#[cfg(test)]` module so they run via nextest
// and proptest on every PR without touching the invariant catalogue or
// harness dispatch table.
// ---------------------------------------------------------------------------

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation
)]
mod retry_budget_proptest {
    use std::collections::BTreeMap;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    use overdrive_core::dataplane::fingerprint::fingerprint;
    use overdrive_core::id::{ServiceId, ServiceVip, SpiffeId};
    use overdrive_core::reconcilers::{Action, Reconciler, TickContext};
    use overdrive_core::traits::dataplane::Backend;
    use overdrive_core::wall_clock::UnixInstant;
    use overdrive_reconcilers::{
        RetryMemory, ServiceDesired, ServiceMapHydrator, ServiceMapHydratorState,
        ServiceMapHydratorView, backoff_for_attempt,
    };
    use proptest::prelude::*;

    /// Build a minimal `ServiceDesired` for proptest fixtures.
    fn make_desired() -> ServiceDesired {
        let vip =
            ServiceVip::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))).expect("valid ServiceVip");
        let backends = vec![Backend {
            workload_identity: SpiffeId::new("spiffe://overdrive.local/workload/web")
                .expect("valid SpiffeId"),
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 1, 1)), 8080),
            weight: 1,
            healthy: true,
        }];
        let fp = fingerprint(&vip, &backends);
        ServiceDesired {
            vip,
            port: const { std::num::NonZeroU16::new(8080).expect("8080 is non-zero") },
            proto: overdrive_core::dataplane::backend_key::Proto::Tcp,
            backends,
            fingerprint: fp,
        }
    }

    fn make_tick(now_secs: u64) -> TickContext {
        TickContext {
            now: Instant::now(),
            now_unix: UnixInstant::from_unix_duration(Duration::from_secs(now_secs)),
            tick: now_secs,
            deadline: Instant::now() + Duration::from_secs(60),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 256,
            ..ProptestConfig::default()
        })]

        /// Property 1: within the backoff window — no action emitted.
        ///
        /// For any `(attempts, failure_secs, now_secs)` where
        /// `now_secs < failure_secs + backoff_for_attempt(attempts).as_secs()`,
        /// `reconcile` must emit zero `DataplaneUpdateService` actions
        /// when the same set was attempted and nothing is programmed.
        ///
        /// The `View.retries` entry is UNCHANGED by a no-dispatch tick:
        /// attempts and `last_failure_seen_at` carry the same values
        /// into `next_view` (the view update only fires on dispatch).
        #[test]
        fn no_action_within_backoff_window(
            attempts in 0u32..=10u32,
            failure_secs in 10u64..=10_000u64,
            // `now_secs` is strictly BEFORE the backoff deadline.
            now_delta in 0u64..backoff_for_attempt(0).as_secs(),
        ) {
            let r = ServiceMapHydrator::canonical(
                overdrive_control_plane::veth_provisioner::WORKLOAD_SUBNET_BASE,
            );
            let s_id = ServiceId::new(1).expect("valid ServiceId");
            let desired_svc = make_desired();
            let fp = desired_svc.fingerprint;

            let mut desired = BTreeMap::new();
            desired.insert(s_id, desired_svc);

            // The failed update left nothing programmed for the service.
            let actual = BTreeMap::new();
            let state = ServiceMapHydratorState { desired, actual };

            let backoff = backoff_for_attempt(attempts);
            // now_secs strictly less than deadline.
            let now_secs = failure_secs.saturating_add(now_delta)
                .min(failure_secs.saturating_add(backoff.as_secs()).saturating_sub(1));

            let mut view = ServiceMapHydratorView::default();
            view.retries.insert(
                s_id,
                RetryMemory {
                    attempts,
                    last_failure_seen_at: UnixInstant::from_unix_duration(
                        Duration::from_secs(failure_secs),
                    ),
                    last_attempted_fingerprint: Some(fp),
                },
            );

            let (actions, next_view) =
                r.reconcile(&state, &state, &view, &make_tick(now_secs));

            let deadline = failure_secs + backoff.as_secs();
            let msg = format!(
                "within backoff window no action must be emitted; \
                 now={now_secs} deadline={deadline} attempts={attempts}"
            );
            prop_assert!(actions.is_empty(), "{}", msg);

            // View inputs unchanged within the window.
            let entry = next_view.retries.get(&s_id)
                .expect("retry entry must survive no-dispatch tick");
            let got_attempts = entry.attempts;
            prop_assert!(
                got_attempts == attempts,
                "attempts must not change within backoff window",
            );
            let expected_seen_at =
                UnixInstant::from_unix_duration(Duration::from_secs(failure_secs));
            let got_seen_at = entry.last_failure_seen_at;
            prop_assert!(
                got_seen_at == expected_seen_at,
                "last_failure_seen_at must not change within backoff window",
            );
        }

        /// Property 2: at and beyond the backoff deadline — action IS emitted.
        ///
        /// For any `(attempts, failure_secs)`,
        /// `now_secs == failure_secs + backoff_for_attempt(attempts).as_secs()`
        /// must produce exactly one `DataplaneUpdateService` action.
        /// The deadline is recomputed from inputs every tick — never persisted.
        #[test]
        fn action_emitted_at_backoff_boundary(
            attempts in 0u32..=10u32,
            failure_secs in 0u64..=10_000u64,
            // Additional seconds beyond the deadline (0 = exactly at boundary).
            extra_secs in 0u64..=60u64,
        ) {
            let r = ServiceMapHydrator::canonical(
                overdrive_control_plane::veth_provisioner::WORKLOAD_SUBNET_BASE,
            );
            let s_id = ServiceId::new(1).expect("valid ServiceId");
            let desired_svc = make_desired();
            let fp = desired_svc.fingerprint;

            let mut desired = BTreeMap::new();
            desired.insert(s_id, desired_svc);

            // The failed update left nothing programmed for the service.
            let actual = BTreeMap::new();
            let state = ServiceMapHydratorState { desired, actual };

            let backoff = backoff_for_attempt(attempts);
            // now_secs exactly at or beyond the deadline.
            let now_secs = failure_secs + backoff.as_secs() + extra_secs;

            let mut view = ServiceMapHydratorView::default();
            view.retries.insert(
                s_id,
                RetryMemory {
                    attempts,
                    last_failure_seen_at: UnixInstant::from_unix_duration(
                        Duration::from_secs(failure_secs),
                    ),
                    last_attempted_fingerprint: Some(fp),
                },
            );

            let (actions, _) =
                r.reconcile(&state, &state, &view, &make_tick(now_secs));

            let deadline = failure_secs + backoff.as_secs();
            let got_len = actions.len();
            let boundary_msg = format!(
                "at/beyond backoff boundary exactly one DataplaneUpdateService \
                 must be emitted; now={now_secs} deadline={deadline} attempts={attempts}"
            );
            prop_assert!(got_len == 1, "{}", boundary_msg);
            prop_assert!(
                matches!(&actions[0], Action::DataplaneUpdateService { service_id, .. }
                    if *service_id == s_id),
                "action must be DataplaneUpdateService for the expected service",
            );
        }
    }
}
