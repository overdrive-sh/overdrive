//! Gateway application lifecycle scenarios on the seeded timeline driver (ADR-0222, ADR-0390;
//! invariants `GatewayApplicationGenerationLifecycleIsSafe` and
//! `GatewayApplicationShutdownConverges`).
//!
//! Both scenarios drive the production owners only: Route commands through
//! `GatewayRouteCommands::routes`, restart through `UnboundGatewayBuilder` ->
//! `GatewayBuilder::start` over the unchanged durable stores, retained connections through a real
//! loopback connection to the bound public listener served by `SimGatewayRelay`, and shutdown
//! through `GatewayHandle::shutdown`. The one driven-port fault is the Sim connect-probe hold and
//! its release (a fault carrying the real `ServiceFrontend`, parked at an awaited operation the
//! gate owns: the once-per-boot connect dataplane probe for the first candidate of a boot, which
//! the owner cannot cancel, and the identity wait for every later one). The oracles read only the
//! redacted `GatewayApplicationStatusRowV1`, the non-secret shutdown projections and the
//! dataplane's live intent and receipt counts; there is no parallel owner model.
//!
//! # Rows
//!
//! `apply-route`, `withdraw-route`, `retain-connection`, `restart-owner`, `begin-shutdown`, the
//! hold and release faults and `heal`. Every owner tick of the world is its response to a driver
//! advance (feature-delta § "Timeline semantics" rule 6): one per elapsed `OWNER_TICK`, it closes
//! the retained connections whose idle span elapsed and finishes a shutdown the world began. A
//! restart begins the shutdown at its row and composes the successor at the owner tick that finds
//! it finished; the planner leaves `RESTART_QUIET_MS` before the next row that needs the owner,
//! which is longer than the restart's grace, so the successor is up by then.
//!
//! # The Route's Service gate (`gateway-upstream-identity-pinning`)
//!
//! Two more rows extend the lifecycle scenario: `hand-address-to-other-workload`
//! programs the Service's frontend, through the Sim dataplane's own `update_service`, with a
//! backend of another workload (`docs-site`) at the endpoint the gateway froze when it promoted
//! the Route, and the Sim peer now presents that workload's identity; `return-address-to-route-service` programs the Route's own Service there again. The planner draws a hand-over
//! window (the return follows the hand-over) for a share of the seeds; a schedule file that
//! names them is replayed too. The oracle is the other workload's inbound side:
//! while it holds the address, no upstream leg may be armed toward it (an armed leg is a
//! completed handshake with it, after which the request octets flow), whichever order the
//! Route generations, the address changes and the requests came in.
//!
//! The row `withdraw-then-program-endpoint` withdraws the Service and programs its endpoint
//! again. The world learns the backend id the Service selects before the withdraw and reads it
//! after each step: a read that resolves an identity while no committed generation names the id
//! is a violation (an association retires with its id).
//!
//! # The oracle
//!
//! A ledger of the generations the world applied (named `g<n>` in apply order) turns each status
//! read into pure checks (`check_sighting`, `check_shutdown_report`, `check_settled`): Staged never
//! equals Current; a generation superseded or withdrawn before it was Current never becomes
//! Current or Draining; a newly promoted Current is the latest applied generation and is never
//! promoted while the connect probe is held; a retained connection keeps its generation present
//! (Current or Draining) until its idle span elapses; a restart relists only the durable
//! generation. Liveness, from the `heal` row: the hold is released, the retained connections have
//! closed, the owner runs again, the latest applied generation is Current and nothing else remains
//! Staged or Draining (a withdrawn Route leaves neither). A shutdown report carries no task,
//! cleanup or application failure, an empty identity slot and no residual connect state, and
//! forces no connection unless a retained connection outlived the drain.
//!
//! # Real I/O
//!
//! Three things have no sim replacement and stay real: the public listener the owner binds and the
//! client `TcpStream` the world opens to it, the loopback listener at the Service frontend the
//! connector reaches, and the certified-key files (mode 0600, in a `TempDir`). The socket
//! conditions of the feature-delta apply: the world observes a socket only after the I/O-woken
//! task ran (two settles per hop, a bounded poll for the first response), every deadline in the
//! owner is a `Clock` sleep driven by `SimClock::tick`, and no address, port or path reaches the
//! trace.

#![allow(
    clippy::large_futures,
    clippy::too_many_lines,
    clippy::doc_markdown,
    clippy::missing_const_for_fn,
    reason = "owner-driving world; doc comments name pinned identifiers"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::marker::PhantomData;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt as _, StreamExt as _};
use overdrive_core::SpiffeId;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{DriverInput, ResourcesInput, Service, VmInput, WorkloadIntent};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::ca::kek::KEK_LEN;
use overdrive_core::ca::root_key_envelope::KekId;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::dataplane::{Proto, ServiceFrontend};
use overdrive_core::eval_broker::{Evaluation, EvaluationBroker};
use overdrive_core::gateway_identity::{GatewayIdentityDesired, GatewayIdentityEpoch};
use overdrive_core::id::{BackendId, ContentHash, NodeId, ServiceVip, WorkloadId};
use overdrive_core::public_ingress::{
    GatewayApplicationGenerationStatus, GatewayApplicationStatusRowV1, GatewayListenerStatus,
    PublicCertifiedKeyId, PublicHostname, PublicRouteInput, Route, RouteGeneration, RouteId,
    ServiceListenerReferenceInput,
};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::ca::{Ca, SvidRequest};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::dataplane::{Backend, Dataplane};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    LagAwareSubscription, ObservationRow, ObservationStore, SubscriptionEvent,
};
use overdrive_gateway::application::{
    GatewayHandle, GatewayRouteCommands, GatewayRuntimeDependencies, GatewayShutdownReport,
    GatewayStatusReads, UnboundGatewayBuilder,
};
use overdrive_gateway::ports::{
    GatewayConnectCleanup, GatewayConnectDataplane, GatewayConnectDataplaneError,
    GatewayIdentityActionTarget, KtlsArmError,
};
use overdrive_gateway::runtime::GatewayLimits;
use overdrive_gateway::{GatewayConfig, ManualCertifiedKeyConfig};
use overdrive_host::ca::PublicCertifiedKeyAeadCodec;
use overdrive_store_local::LocalIntentStore;
use rand::{Rng as _, RngCore as _};
use tempfile::TempDir;

use crate::adapters::ca::SimCa;
use crate::adapters::clock::SimClock;
use crate::adapters::dataplane::SimDataplane;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::gateway::{
    ConnectOperation, LegRole, LegScript, PublicLegScript, SimConnectHold, SimGatewayClientMtls,
    SimGatewayConnectDataplane, SimGatewayIdentityActionTarget, SimGatewayIdentityLifecycleControl,
    SimGatewayRelay,
};
use crate::adapters::kek::SimKek;
use crate::adapters::observation_store::SimObservationStore;
use crate::adapters::read_ports::SimServiceVipView;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world,
    settle,
};
use crate::invariants::Invariant;
use crate::schedule::{Row, RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::spec::{
    ActionCall, ActionDerivation, Arg, DerivedStep, NotValidated, SpecCoverage, SpecEffect,
    SpecRun, SpecStep,
};
use crate::{FaultClass, RootSeed};

const HOST: &str = "gateway-node";
/// The domain a plan's drawn public hostname sits under.
const HOSTNAME_DOMAIN: &str = "example.com";
const SERVICE_PORT: u16 = 8080;
/// Loopback address slots per scenario kind: 250 x 250.
const SLOTS: u64 = 62_500;
const PUBLIC_PORT: u16 = 443;
/// The retained connection's first response, the marker the world polls for.
const RESPONSE_MARKER: &[u8] = b"HTTP/1.1 200";
/// The gateway's answer to a request whose upstream connect failed, the marker the world polls for
/// when a failure is armed on the connection's path.
const BAD_GATEWAY_MARKER: &[u8] = b"HTTP/1.1 502";
/// Bounded polls of the first response of a retained connection; each is one settle.
const SERVED_POLLS: u32 = 64;
/// The owner tick period: the world's response to a driver advance, once per elapsed period.
const OWNER_TICK: Duration = Duration::from_millis(100);
/// Heal ticks the liveness check may consume: the longest retained span (5 s) and the longest
/// shutdown grace (30 s) both elapse within 40 s, so the rest of the bound is slack.
const LIVENESS_BOUND_TICKS: u64 = 400;
/// The grace a restart's shutdown is given.
const RESTART_GRACE: Duration = Duration::from_secs(5);
/// Quiet time the planner leaves after a `restart-owner` row before the next row that needs the
/// owner: longer than `RESTART_GRACE`, so the shutdown has finished and the successor composed.
const RESTART_QUIET_MS: u64 = 6_000;
/// The tail of a shutdown's grace the owner reserves for its final joins
/// (`GATEWAY_SHUTDOWN_JOIN_RESERVE` in `overdrive-gateway/src/application.rs`, 500 ms): the drain
/// deadline is the grace minus this reserve, so a retained connection that closes before it is
/// drained, not forced.
const DRAIN_RESERVE: Duration = Duration::from_millis(500);
/// Gaps between planned rows, whole milliseconds.
const ROW_GAP_MS: std::ops::RangeInclusive<u64> = 50..=2_500;
/// Retained connection idle spans, whole milliseconds.
const RETAIN_SPAN_MS: std::ops::RangeInclusive<u64> = 500..=5_000;
/// Shutdown graces, whole milliseconds.
const SHUTDOWN_GRACE_MS: std::ops::RangeInclusive<u64> = 1_000..=30_000;
/// Generations of the Route a lifecycle plan applies.
const LIFECYCLE_APPLIES: std::ops::RangeInclusive<usize> = 2..=3;
/// Generations of the Route a shutdown plan applies.
const SHUTDOWN_APPLIES: std::ops::RangeInclusive<usize> = 1..=3;

/// A throwaway P-256 key, minted once; it protects nothing. Each plan's certificate is built over
/// its public half (see [`fixture_chain_pem`]).
const FIXTURE_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgY83Ae6Wzj7SwGAWV\n\
EszPknPMHiPHQiG3seFUvfPklcGhRANCAASQRcvomlQfOFkWpwvBZ0Rvgu6oucbg\n\
Y/HssrNGGTFXShz2cfBBiyl2kb5A5yG44hi3VVnW6Ifbwd7BoBDPtE55\n\
-----END PRIVATE KEY-----\n";

// ---------------------------------------------------------------------------
// The effect vocabulary, its spec binding and its derivation (ADR-0422)
// ---------------------------------------------------------------------------

/// The effects a gateway scenario observes, bound to the trace file `app_trace.qnt`.
///
/// The world records rows and no numbering: [`GatewayRows`] assigns the tokens and generation ids.
#[derive(Clone, Debug, PartialEq, Eq, SpecEffect)]
#[spec(
    file = "specs/quint/public-ingress-gateway/app_trace.qnt",
    owner = "gateway_application",
    trace = "app_trace",
    start = "start_trace",
    projection = "app_projects",
    state = ApplicationStatusRead,
    derivation = GatewayRows,
    bounds("MAXG")
)]
pub enum GatewayEffect {
    /// A Route was declared.
    #[spec(action = "route_declare")]
    RouteDeclared,
    /// A Route was withdrawn.
    #[spec(action = "route_withdraw")]
    RouteWithdrawn,
    /// An accepted `GatewayApplicationStatusRowV1` the owner published, seen through
    /// `ObservationStore::subscribe_all_events()`.
    #[spec(derived)]
    StatusPublished(ApplicationStatusRead),
    /// A connection opened.
    #[spec(action = "open_connection")]
    ConnectionOpened,
    /// A connection closed.
    #[spec(derived)]
    ConnectionClosed {
        /// The generation the connection was retained on, as the owner reports it.
        generation: u64,
    },
    /// The `restart-owner` row began the owner's shutdown: recorded at `begin_shutdown` with
    /// `Purpose::Restart`, after every row published before it. The final shutdown records
    /// nothing.
    #[spec(derived)]
    GatewayShutdownBegan,
    /// The successor owner was composed over the unchanged durable stores: recorded before it is
    /// composed, so the rows it publishes follow.
    #[spec(derived)]
    GatewayRestarted,
}

/// A Gateway Application status row as the owner reports it.
///
/// Generation ids are the owner's, `draining` ascending. Read at the end of a step through
/// `GatewayStatusReads::application_status()` and carried by every accepted status row the owner
/// publishes ([`GatewayEffect::StatusPublished`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplicationStatusRead {
    /// The staged generation.
    pub staged: Option<u64>,
    /// The current generation.
    pub current: Option<u64>,
    /// Draining generations, ascending.
    pub draining: Vec<u64>,
}

impl ApplicationStatusRead {
    /// Nothing staged, current or draining: the owner before its first evaluation and after its
    /// shutdown.
    const EMPTY: Self = Self { staged: None, current: None, draining: Vec::new() };

    fn is_empty(&self) -> bool {
        *self == Self::EMPTY
    }
}

/// The gateway's derivation of a step's spec actions and expectation.
///
/// It is the numbering authority: it assigns the tokens and generation ids from the rows the
/// owner published (feature-delta § "Gateway derivation: `GatewayRows`").
#[derive(Default)]
pub struct GatewayRows {
    /// The status last seen outside an owner-restart window; empty at the start.
    previous: Option<ApplicationStatusRead>,
    /// The spec's generation id of each owner generation id staged since the last restart.
    gids: BTreeMap<u64, u64>,
    /// Stages so far: the token counter and the spec's `next_gid`, continuing across a restart.
    stages: u64,
    /// A `RouteWithdrawn` was recorded since the last stage.
    withdrawn_since_stage: bool,
    /// While an owner-restart window is open: the status last seen in it.
    window: Option<ApplicationStatusRead>,
}

/// The spec's bound on application generation ids (`MAXG`), read from the binding.
fn generation_bound() -> u64 {
    <GatewayEffect as SpecEffect>::BINDING
        .bound("MAXG")
        .unwrap_or_else(|| unreachable!("the binding names `bounds(\"MAXG\")`"))
}

fn action(name: &'static str, args: Vec<Arg>) -> ActionCall {
    ActionCall { name, args, budget: false }
}

impl GatewayRows {
    fn previous(&self) -> ApplicationStatusRead {
        self.previous.clone().unwrap_or(ApplicationStatusRead::EMPTY)
    }

    /// The spec generation id of an owner generation id, if it was staged since the last restart.
    fn gid(&self, generation: u64) -> Result<u64, NotValidated> {
        self.gids.get(&generation).copied().ok_or(NotValidated(
            "a generation the owner reports as current, draining or closed was never staged",
        ))
    }

    /// The generation ids as the spec's gids, ascending.
    fn gid_set(&self, generations: impl Iterator<Item = u64>) -> Result<Vec<u64>, NotValidated> {
        let mut gids = generations.map(|id| self.gid(id)).collect::<Result<Vec<u64>, _>>()?;
        gids.sort_unstable();
        Ok(gids)
    }

    fn refuse_inside_window(&self, reason: &'static str) -> Result<(), NotValidated> {
        if self.window.is_some() { Err(NotValidated(reason)) } else { Ok(()) }
    }

    /// The calls of a variant that declares them: only the variants with an `action` form reach
    /// here.
    fn declared(effect: &GatewayEffect) -> Vec<ActionCall> {
        effect.calls().unwrap_or_else(|| unreachable!("{effect:?} declares its calls"))
    }

    fn effect(
        &mut self,
        effect: &GatewayEffect,
        actions: &mut Vec<ActionCall>,
    ) -> Result<(), NotValidated> {
        match effect {
            GatewayEffect::RouteDeclared => {
                self.refuse_inside_window("a Route was declared inside an owner-restart window")?;
                actions.extend(Self::declared(effect));
            }
            GatewayEffect::RouteWithdrawn => {
                self.refuse_inside_window("a Route was withdrawn inside an owner-restart window")?;
                self.withdrawn_since_stage = true;
                actions.extend(Self::declared(effect));
            }
            GatewayEffect::ConnectionOpened => {
                self.refuse_inside_window("a connection opened inside an owner-restart window")?;
                actions.extend(Self::declared(effect));
            }
            GatewayEffect::StatusPublished(row) => match &mut self.window {
                Some(last) => *last = row.clone(),
                None => self.published(row, actions)?,
            },
            GatewayEffect::ConnectionClosed { generation } => {
                if self.window.is_none() {
                    actions
                        .push(action("close_connection", vec![Arg::Int(self.gid(*generation)?)]));
                }
            }
            GatewayEffect::GatewayShutdownBegan => {
                self.refuse_inside_window(
                    "a second shutdown began inside an owner-restart window",
                )?;
                self.window = Some(self.previous());
            }
            GatewayEffect::GatewayRestarted => self.restarted(actions)?,
        }
        Ok(())
    }

    /// The window closes: the owner is composed again over the durable stores. The numbering
    /// continues; the owner generation ids do not.
    fn restarted(&mut self, actions: &mut Vec<ActionCall>) -> Result<(), NotValidated> {
        let last = self
            .window
            .take()
            .ok_or(NotValidated("the owner restarted with no owner-restart window open"))?;
        if !last.is_empty() {
            return Err(NotValidated(
                "the status at the end of an owner-restart window is not empty",
            ));
        }
        self.previous = None;
        self.gids.clear();
        self.withdrawn_since_stage = false;
        actions.push(action("restart_owner", Vec::new()));
        Ok(())
    }

    /// A status row the owner published outside a restart window: what it changed from the
    /// previous status, as spec actions (a retirement first: the spec lets nothing else run while
    /// a zero-lease draining generation is pending).
    fn published(
        &mut self,
        row: &ApplicationStatusRead,
        actions: &mut Vec<ActionCall>,
    ) -> Result<(), NotValidated> {
        let before = self.previous();
        for retired in before.draining.iter().filter(|id| !row.draining.contains(id)) {
            actions.push(action("retire", vec![Arg::Int(self.gid(*retired)?)]));
        }
        if let Some(candidate) = before.staged.filter(|id| row.staged != Some(*id)) {
            let token = self.gid(candidate)?;
            if row.current == Some(candidate) {
                actions.push(action("probe_result", vec![Arg::Int(token), Arg::Bool(true)]));
            } else if row.staged.is_none() && !self.withdrawn_since_stage {
                actions.push(action("probe_result", vec![Arg::Int(token), Arg::Bool(false)]));
            }
        }
        if let Some(staged) = row.staged.filter(|id| before.staged != Some(*id)) {
            self.stage(staged, actions)?;
        }
        self.gid_set(row.current.into_iter().chain(row.draining.iter().copied()))?;
        self.previous = Some(row.clone());
        Ok(())
    }

    fn stage(
        &mut self,
        generation: u64,
        actions: &mut Vec<ActionCall>,
    ) -> Result<(), NotValidated> {
        self.stages += 1;
        if self.stages > generation_bound() {
            return Err(NotValidated("more stages than the spec's generation bound (MAXG)"));
        }
        if self.gids.insert(generation, self.stages).is_some() {
            return Err(NotValidated("the owner staged a generation id it already staged"));
        }
        self.withdrawn_since_stage = false;
        actions.push(action("stage", Vec::new()));
        Ok(())
    }
}

impl ActionDerivation<GatewayEffect> for GatewayRows {
    const PROJECTION_ARITY: usize = 2;

    fn step(
        &mut self,
        effects: &[GatewayEffect],
        state: &ApplicationStatusRead,
    ) -> Result<DerivedStep, NotValidated> {
        let mut actions = Vec::new();
        for effect in effects {
            self.effect(effect, &mut actions)?;
        }
        // The owner is mid-shutdown inside a window, which the spec has no state for.
        let expect = if self.window.is_some() {
            None
        } else {
            Some(vec![
                Arg::Set(self.gid_set(state.current.into_iter())?),
                Arg::Set(self.gid_set(state.draining.iter().copied())?),
            ])
        };
        Ok(DerivedStep { actions, expect })
    }
}

// ---------------------------------------------------------------------------
// Rows and plans
// ---------------------------------------------------------------------------

/// Which of the two scenarios a world runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Lifecycle,
    Shutdown,
}

impl Kind {
    const fn invariant(self) -> Invariant {
        match self {
            Self::Lifecycle => Invariant::GatewayApplicationGenerationLifecycleIsSafe,
            Self::Shutdown => Invariant::GatewayApplicationShutdownConverges,
        }
    }

    /// The loopback second octet of the public bind address; the Service frontend is two above.
    const fn address_kind(self) -> u8 {
        match self {
            Self::Lifecycle => 120,
            Self::Shutdown => 121,
        }
    }
}

row_enum! {
    /// One row of `gateway-application-generation-lifecycle-is-safe`.
    pub(crate) enum GatewayLifecycleRow {
        /// Declare or replace the one Route. `hostname` is the plan's one public hostname, the
        /// name its certificate covers.
        ApplyRoute { route_id: String, hostname: String, path: String } = "apply-route",
        /// Withdraw the Route.
        WithdrawRoute {} = "withdraw-route",
        /// Open a keep-alive connection on the Current generation that idles `retain_span_ms` of
        /// injected time after its first response, then closes. The close is time-driven.
        RetainConnection { retain_span_ms: u64 } = "retain-connection",
        /// Stop the owner cleanly and compose it again over the unchanged durable stores.
        RestartOwner {} = "restart-owner",
        /// Another workload now holds the Service's address: the dataplane selects its backend
        /// at the endpoint the Route's frozen frontend names.
        HandAddressToOtherWorkload {} = "hand-address-to-other-workload",
        /// The Route's own Service holds its address again (a same-id redeploy).
        ReturnAddressToRouteService {} = "return-address-to-route-service",
        /// The Service is withdrawn and its endpoint programmed again by the holder it has, the
        /// way a redeploy at the same endpoint reaches the dataplane.
        WithdrawThenProgramEndpoint {} = "withdraw-then-program-endpoint",
        /// Begin the final shutdown with `grace_ms` of grace.
        BeginShutdown { grace_ms: u64 } = "begin-shutdown",
        /// Hold the staged gates parked at the connect probe or the identity wait.
        FaultGatewayConnectHold {} = "fault-gateway-connect-hold",
        /// Release the hold.
        FaultGatewayConnectRelease {} = "fault-gateway-connect-release",
        /// Fail the next call of the connect dataplane's `operation` with `error` (FIFO per
        /// operation). `operation` is a `ConnectOperation` variant name and `error` a
        /// `GatewayConnectDataplaneError` variant name from the closed sets the planner draws.
        FaultGatewayConnectFailure { operation: String, error: String } =
            "fault-gateway-connect-failure",
        /// The next public connection's kernel TLS arm is refused.
        FaultGatewayPublicArmFailure {} = "fault-gateway-public-arm-failure",
        /// The next upstream connection's kernel TLS arm is refused.
        FaultGatewayUpstreamArmFailure {} = "fault-gateway-upstream-arm-failure",
        /// The fault phase ends; any hold still open is released.
        Heal {} = "heal",
    }
}

row_enum! {
    /// One row of `gateway-application-shutdown-converges`.
    pub(crate) enum GatewayShutdownRow {
        /// Declare or replace the one Route. `hostname` is the plan's one public hostname, the
        /// name its certificate covers.
        ApplyRoute { route_id: String, hostname: String, path: String } = "apply-route",
        /// Open a keep-alive connection on the Current generation that idles `retain_span_ms` of
        /// injected time after its first response, then closes. The close is time-driven.
        RetainConnection { retain_span_ms: u64 } = "retain-connection",
        /// Begin the shutdown with `grace_ms` of grace.
        BeginShutdown { grace_ms: u64 } = "begin-shutdown",
        /// Hold the staged gates parked at the connect probe or the identity wait.
        FaultGatewayConnectHold {} = "fault-gateway-connect-hold",
        /// Release the hold.
        FaultGatewayConnectRelease {} = "fault-gateway-connect-release",
        /// Fail the next call of the connect dataplane's `operation` with `error` (FIFO per
        /// operation). `operation` is a `ConnectOperation` variant name and `error` a
        /// `GatewayConnectDataplaneError` variant name from the closed sets the planner draws.
        FaultGatewayConnectFailure { operation: String, error: String } =
            "fault-gateway-connect-failure",
        /// The next public connection's kernel TLS arm is refused.
        FaultGatewayPublicArmFailure {} = "fault-gateway-public-arm-failure",
        /// The next upstream connection's kernel TLS arm is refused.
        FaultGatewayUpstreamArmFailure {} = "fault-gateway-upstream-arm-failure",
        /// The fault phase ends; any hold still open is released.
        Heal {} = "heal",
    }
}

/// A scenario's row enum: it applies each of its rows to the world by calling the world's shared
/// helpers.
pub(crate) trait ScenarioRows: Row + Send + Sync + Sized + 'static {
    fn op(&self) -> &'static str;

    /// The public hostname an `apply-route` row names.
    fn hostname(&self) -> Option<&str>;

    fn apply(
        &self,
        world: &mut GatewayWorld<Self>,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
}

impl ScenarioRows for GatewayLifecycleRow {
    fn op(&self) -> &'static str {
        Self::op(self)
    }

    fn hostname(&self) -> Option<&str> {
        match self {
            Self::ApplyRoute { hostname, .. } => Some(hostname),
            _ => None,
        }
    }

    async fn apply(
        &self,
        world: &mut GatewayWorld<Self>,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        match self {
            Self::ApplyRoute { route_id, hostname, path, .. } => {
                world.apply_route((route_id, hostname, path), trace).await
            }
            Self::WithdrawRoute { .. } => world.withdraw_route(trace).await,
            Self::RetainConnection { retain_span_ms, .. } => {
                world.retain_connection(*retain_span_ms, trace).await
            }
            Self::RestartOwner { .. } => world.restart_owner().await,
            Self::HandAddressToOtherWorkload { .. } => world.hand_address_to_other(trace).await,
            Self::ReturnAddressToRouteService { .. } => world.return_address(trace).await,
            Self::WithdrawThenProgramEndpoint { .. } => world.reprogram_endpoint(trace).await,
            Self::BeginShutdown { grace_ms, .. } => world.final_shutdown(*grace_ms).await,
            Self::FaultGatewayConnectHold { .. } => world.hold_connect_probe(trace).await,
            Self::FaultGatewayConnectRelease { .. } => world.release_connect_probe(trace).await,
            Self::FaultGatewayConnectFailure { operation, error, .. } => {
                world.fail_connect(operation, error)
            }
            Self::FaultGatewayPublicArmFailure { .. } => {
                world.fail_public_arm();
                Ok(())
            }
            Self::FaultGatewayUpstreamArmFailure { .. } => {
                world.fail_upstream_arm();
                Ok(())
            }
            Self::Heal { .. } => world.end_fault_phase(trace).await,
        }
    }
}

impl ScenarioRows for GatewayShutdownRow {
    fn op(&self) -> &'static str {
        Self::op(self)
    }

    fn hostname(&self) -> Option<&str> {
        match self {
            Self::ApplyRoute { hostname, .. } => Some(hostname),
            _ => None,
        }
    }

    async fn apply(
        &self,
        world: &mut GatewayWorld<Self>,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        match self {
            Self::ApplyRoute { route_id, hostname, path, .. } => {
                world.apply_route((route_id, hostname, path), trace).await
            }
            Self::RetainConnection { retain_span_ms, .. } => {
                world.retain_connection(*retain_span_ms, trace).await
            }
            Self::BeginShutdown { grace_ms, .. } => world.final_shutdown(*grace_ms).await,
            Self::FaultGatewayConnectHold { .. } => world.hold_connect_probe(trace).await,
            Self::FaultGatewayConnectRelease { .. } => world.release_connect_probe(trace).await,
            Self::FaultGatewayConnectFailure { operation, error, .. } => {
                world.fail_connect(operation, error)
            }
            Self::FaultGatewayPublicArmFailure { .. } => {
                world.fail_public_arm();
                Ok(())
            }
            Self::FaultGatewayUpstreamArmFailure { .. } => {
                world.fail_upstream_arm();
                Ok(())
            }
            Self::Heal { .. } => world.end_fault_phase(trace).await,
        }
    }
}

/// A planned run: the schedule file of scenario row type `R`.
pub(crate) type GatewayPlan<R> = TimelineFile<RunDraws, R>;

/// A row the planner places before it knows its offset; `O` is the scenario's own rows.
enum Token<O> {
    Apply { path: String },
    Retain { span_ms: u64 },
    Hold,
    Release,
    ConnectFailure { operation: ConnectOperation, error: &'static str },
    PublicArm,
    UpstreamArm,
    Own(O),
}

/// Fault rows a gateway plan draws at most (feature-delta § "Planner behaviour" rule 3).
const FAULT_ROWS_MAX: usize = 4;
/// The classes the gateway scenarios declare.
const DECLARED: [FaultClass; 1] = [FaultClass::GatewayFault];
/// Connect-hold windows a lifecycle plan opens at most.
const LIFECYCLE_HOLD_WINDOWS_MAX: usize = 2;
/// Connect-hold windows a shutdown plan opens at most.
const SHUTDOWN_HOLD_WINDOWS_MAX: usize = 1;
/// The operations a retained connection's dial reaches, each of which turns the connection into a
/// bad gateway (or, for the arm forms, a refusal).
const PATH_OPERATIONS: [ConnectOperation; 3] = [
    ConnectOperation::OpenUpstream,
    ConnectOperation::TakeReceipt,
    ConnectOperation::SelectedBackendIdentity,
];
/// The operations only the shutdown's final sweep reads (`GatewayHandle::shutdown`): a failure
/// there is a report that is not clean.
const SWEEP_OPERATIONS: [ConnectOperation; 3] = [
    ConnectOperation::CleanupAllGatewayIntents,
    ConnectOperation::LiveIntentCount,
    ConnectOperation::LiveReceipts,
];
/// The closed set of errors a `fault-gateway-connect-failure` row names (variant names of
/// `GatewayConnectDataplaneError`).
const CONNECT_ERRORS: [&str; 2] = ["Unavailable", "Kernel"];

/// A form one fault-row slot of a gateway plan takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// A connect-hold window, closed by a release row or left for the `heal` row.
    Hold,
    /// A connect dataplane probe failure, placed before the first apply (the probe fires once
    /// per boot, at the first candidate's gate).
    Probe,
    /// A failure on an operation a retained connection's dial reaches, placed before a retained
    /// connection.
    Path,
    PublicArm,
    UpstreamArm,
    /// A failure of one of the final sweep's reads, placed before the shutdown.
    Sweep,
}

/// What a plan's swarm drew, before the rows are placed.
#[derive(Default)]
struct Drawn {
    holds: usize,
    probe: bool,
    path: Vec<(ConnectOperation, &'static str)>,
    public_arms: usize,
    upstream_arms: usize,
    sweep: Vec<(ConnectOperation, &'static str)>,
}

/// Whether a slot of `form` can be placed given what the plan already drew.
fn placeable(form: Form, drawn: &Drawn, hold_max: usize, has_retain: bool) -> bool {
    match form {
        Form::Hold => drawn.holds < hold_max,
        Form::Probe => !drawn.probe,
        Form::Path | Form::PublicArm | Form::UpstreamArm => has_retain,
        Form::Sweep => unused_sweep_operations(drawn).next().is_some(),
    }
}

/// The sweep operations no slot of the plan has drawn.
fn unused_sweep_operations(drawn: &Drawn) -> impl Iterator<Item = ConnectOperation> + '_ {
    SWEEP_OPERATIONS
        .into_iter()
        .filter(|operation| drawn.sweep.iter().all(|(taken, _)| taken != operation))
}

/// Draw the plan's fault slots from the `faults` stream (feature-delta § "Planner behaviour"
/// rules 1 to 3): the one declared class is always chosen and plans `1..=FAULT_ROWS_MAX` slots,
/// each taking one of the `forms` that can still be placed (a hold below `hold_max`, a probe
/// failure not yet drawn, a retained-connection form only with a retained connection, a sweep
/// operation not yet drawn). The first slot of every plan can be placed, because every scenario
/// offers a hold and allows at least one; a later slot with no form left is not planned.
fn draw_forms(
    faults: &mut rand_chacha::ChaCha8Rng,
    forms: &[Form],
    hold_max: usize,
    has_retain: bool,
) -> Drawn {
    let mut drawn = Drawn::default();
    for chosen in draw_swarm(faults, &DECLARED, FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            let open: Vec<Form> = forms
                .iter()
                .copied()
                .filter(|form| placeable(*form, &drawn, hold_max, has_retain))
                .collect();
            if open.is_empty() {
                break;
            }
            let form = open[faults.gen_range(0..open.len())];
            let error = CONNECT_ERRORS[faults.gen_range(0..CONNECT_ERRORS.len())];
            match form {
                Form::Hold => drawn.holds += 1,
                Form::Probe => drawn.probe = true,
                Form::Path => {
                    let operation = PATH_OPERATIONS[faults.gen_range(0..PATH_OPERATIONS.len())];
                    drawn.path.push((operation, error));
                }
                Form::PublicArm => drawn.public_arms += 1,
                Form::UpstreamArm => drawn.upstream_arms += 1,
                Form::Sweep => {
                    let unused: Vec<ConnectOperation> = unused_sweep_operations(&drawn).collect();
                    let operation = unused[faults.gen_range(0..unused.len())];
                    drawn.sweep.push((operation, error));
                }
            }
        }
    }
    drawn
}

/// Insert `token` immediately before the `nth` retained connection of `body`.
fn insert_before_retain<O>(body: &mut Vec<Token<O>>, nth: usize, token: Token<O>) {
    let at = body
        .iter()
        .enumerate()
        .filter(|(_, token)| matches!(token, Token::Retain { .. }))
        .nth(nth)
        .map_or(0, |(index, _)| index);
    body.insert(at, token);
}

/// Place the drawn probe, retained-connection and arm failures into `body`.
fn place_connection_faults<O>(
    body: &mut Vec<Token<O>>,
    drawn: &Drawn,
    faults: &mut rand_chacha::ChaCha8Rng,
) {
    if drawn.probe {
        let error = CONNECT_ERRORS[faults.gen_range(0..CONNECT_ERRORS.len())];
        body.insert(0, Token::ConnectFailure { operation: ConnectOperation::Probe, error });
    }
    let retained = body.iter().filter(|token| matches!(token, Token::Retain { .. })).count();
    let mut before_a_retain = |body: &mut Vec<Token<O>>, token: Token<O>| {
        insert_before_retain(body, faults.gen_range(0..retained.max(1)), token);
    };
    for (operation, error) in &drawn.path {
        before_a_retain(body, Token::ConnectFailure { operation: *operation, error });
    }
    for _ in 0..drawn.public_arms {
        before_a_retain(body, Token::PublicArm);
    }
    for _ in 0..drawn.upstream_arms {
        before_a_retain(body, Token::UpstreamArm);
    }
}

/// The rows only a lifecycle plan holds.
enum LifecycleOwn {
    Withdraw,
    Restart,
    HandAddress,
    ReturnAddress,
    ReprogramEndpoint,
}

/// The rows only a shutdown plan holds.
enum ShutdownOwn {
    Shutdown { grace_ms: u64 },
}

/// A path of one to three segments drawn from `ids`.
fn draw_path(ids: &mut rand_chacha::ChaCha8Rng) -> String {
    use std::fmt::Write as _;

    let segments = ids.gen_range(1..=3);
    let mut path = String::new();
    for _ in 0..segments {
        // Writing to a `String` cannot fail.
        let _ = write!(path, "/s{:04x}", ids.next_u32() & 0xffff);
    }
    path
}

/// Insert `windows` hold and release tokens into `body`: no hold opens after index `limit`, every
/// hold is followed by at most one release, and a hold is never opened while another is open. With
/// `leave_last_open` the last window may be left unreleased (the `heal` row releases it).
fn insert_hold_windows<O>(
    body: &mut Vec<Token<O>>,
    windows: usize,
    limit: usize,
    leave_last_open: bool,
    (schedule, faults): (&mut rand_chacha::ChaCha8Rng, &mut rand_chacha::ChaCha8Rng),
) {
    let mut cuts: Vec<usize> =
        (0..windows * 2).map(|_| schedule.gen_range(0..=body.len())).collect();
    cuts.sort_unstable();
    let mut pairs = Vec::new();
    for window in 0..windows {
        let left_open = leave_last_open && window + 1 == windows && !faults.gen_bool(0.8);
        pairs.push((cuts[window * 2].min(limit), cuts[window * 2 + 1], !left_open));
    }
    for (opens, closes, released) in pairs.into_iter().rev() {
        if released {
            body.insert(closes, Token::Release);
        }
        body.insert(opens, Token::Hold);
    }
}

/// The seed streams of a gateway plan and what every plan draws first: the run-time draws, the
/// Route's id and hostname, and the apply tokens with their drawn paths.
struct Draft {
    schedule: rand_chacha::ChaCha8Rng,
    workload: rand_chacha::ChaCha8Rng,
    faults: rand_chacha::ChaCha8Rng,
    draws: RunDraws,
    route_id: String,
    hostname: String,
    ids: rand_chacha::ChaCha8Rng,
}

impl Draft {
    fn new(seed: RootSeed, invariant: Invariant) -> Self {
        let mut schedule = seed.stream(invariant, StreamKind::Schedule);
        let mut workload = seed.stream(invariant, StreamKind::Workload);
        let mut ids = seed.stream(invariant, StreamKind::Ids);
        let faults = seed.stream(invariant, StreamKind::Faults);
        let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);
        let route_id = format!("rt-{:08x}", ids.next_u32());
        let hostname = format!("h{:08x}.{HOSTNAME_DOMAIN}", ids.next_u32());
        Self { schedule, workload, faults, draws, route_id, hostname, ids }
    }

    /// `applies` apply tokens with pairwise distinct paths, then retain tokens after the first
    /// apply.
    fn applies_and_retains<O>(
        &mut self,
        applies: std::ops::RangeInclusive<usize>,
    ) -> Vec<Token<O>> {
        let applies = self.workload.gen_range(applies);
        let mut taken = BTreeSet::new();
        let mut body = Vec::new();
        while taken.len() < applies {
            let path = draw_path(&mut self.ids);
            if taken.insert(path.clone()) {
                body.push(Token::Apply { path });
            }
        }
        // Owner rows other than applies land after the first apply.
        for _ in 0..self.workload.gen_range(0..=2) {
            let at = self.schedule.gen_range(1..=body.len());
            body.insert(at, Token::Retain { span_ms: self.workload.gen_range(RETAIN_SPAN_MS) });
        }
        body
    }

    /// The gap before the next row.
    fn gap(&mut self) -> u64 {
        self.schedule.gen_range(ROW_GAP_MS)
    }
}

/// Hand the Service's address to another workload and give it back later: a window of rows
/// after the first apply, drawn for a share of the seeds. The return always follows the hand-over,
/// so the Route's own Service holds its address again before the closing shutdown.
fn insert_address_window(
    body: &mut Vec<Token<LifecycleOwn>>,
    faults: &mut rand_chacha::ChaCha8Rng,
) {
    if !faults.gen_bool(0.5) {
        return;
    }
    let hand = faults.gen_range(1..=body.len());
    body.insert(hand, Token::Own(LifecycleOwn::HandAddress));
    let back = faults.gen_range(hand + 1..=body.len());
    body.insert(back, Token::Own(LifecycleOwn::ReturnAddress));
}

/// Withdraw the Service and program its endpoint again: one row after the first apply, drawn for a
/// share of the seeds.
fn insert_reprogram_row(body: &mut Vec<Token<LifecycleOwn>>, faults: &mut rand_chacha::ChaCha8Rng) {
    if !faults.gen_bool(0.5) {
        return;
    }
    let at = faults.gen_range(1..=body.len());
    body.insert(at, Token::Own(LifecycleOwn::ReprogramEndpoint));
}

/// Plan `gateway-application-generation-lifecycle-is-safe`: a pure function of the seed
/// (ADR-0392). Offsets and the runtime seed come from `schedule`; counts, spans and graces from
/// `workload`; the Route's id and paths from `ids`; where the hold windows fall from `faults`.
///
/// Every plan ends with one `begin-shutdown` row, the last workload row: it is placed after every
/// other row and after every retained connection's idle span has elapsed, and every hold window
/// is closed by a planned release before it, so the closing report is clean by construction.
fn plan_lifecycle(seed: RootSeed) -> GatewayPlan<GatewayLifecycleRow> {
    let invariant = Invariant::GatewayApplicationGenerationLifecycleIsSafe;
    let mut draft = Draft::new(seed, invariant);
    let mut body: Vec<Token<LifecycleOwn>> = draft.applies_and_retains(LIFECYCLE_APPLIES);
    // Every apply stages a generation and every restart stages the live Route afresh, and the
    // spec's gid numbering continues across a restart: the plan stays within its `MAXG` stages.
    let applies = body.iter().filter(|token| matches!(token, Token::Apply { .. })).count();
    let restarts_allowed =
        usize::try_from(generation_bound()).unwrap_or(usize::MAX).saturating_sub(applies);
    for nth in 0..draft.workload.gen_range(0..=2) {
        let at = draft.schedule.gen_range(1..=body.len());
        if nth < restarts_allowed {
            body.insert(at, Token::Own(LifecycleOwn::Restart));
        }
    }
    if draft.workload.gen_bool(0.4) {
        body.push(Token::Own(LifecycleOwn::Withdraw));
    }
    let has_retain = body.iter().any(|token| matches!(token, Token::Retain { .. }));
    let drawn = draw_forms(
        &mut draft.faults,
        &[Form::Hold, Form::Probe, Form::Path, Form::PublicArm, Form::UpstreamArm],
        LIFECYCLE_HOLD_WINDOWS_MAX,
        has_retain,
    );
    place_connection_faults(&mut body, &drawn, &mut draft.faults);
    let limit = body.len();
    insert_hold_windows(
        &mut body,
        drawn.holds,
        limit,
        false,
        (&mut draft.schedule, &mut draft.faults),
    );
    insert_address_window(&mut body, &mut draft.faults);
    insert_reprogram_row(&mut body, &mut draft.faults);

    let grace_ms = draft.workload.gen_range(SHUTDOWN_GRACE_MS);
    let (route_id, hostname) = (draft.route_id.clone(), draft.hostname.clone());
    let mut rows = Vec::new();
    let mut at_ms = 0_u64;
    let mut retained_until_ms = 0_u64;
    for token in body {
        let quiet = match token {
            Token::Own(LifecycleOwn::ReprogramEndpoint) => {
                rows.push(GatewayLifecycleRow::WithdrawThenProgramEndpoint { at_ms });
                0
            }
            Token::Own(LifecycleOwn::HandAddress) => {
                rows.push(GatewayLifecycleRow::HandAddressToOtherWorkload { at_ms });
                0
            }
            Token::Own(LifecycleOwn::ReturnAddress) => {
                rows.push(GatewayLifecycleRow::ReturnAddressToRouteService { at_ms });
                0
            }
            Token::Apply { path } => {
                rows.push(GatewayLifecycleRow::ApplyRoute {
                    at_ms,
                    route_id: route_id.clone(),
                    hostname: hostname.clone(),
                    path,
                });
                0
            }
            Token::Retain { span_ms } => {
                retained_until_ms = retained_until_ms.max(at_ms + span_ms);
                rows.push(GatewayLifecycleRow::RetainConnection { at_ms, retain_span_ms: span_ms });
                0
            }
            Token::Hold => {
                rows.push(GatewayLifecycleRow::FaultGatewayConnectHold { at_ms });
                0
            }
            Token::Release => {
                rows.push(GatewayLifecycleRow::FaultGatewayConnectRelease { at_ms });
                0
            }
            Token::ConnectFailure { operation, error } => {
                rows.push(GatewayLifecycleRow::FaultGatewayConnectFailure {
                    at_ms,
                    operation: format!("{operation:?}"),
                    error: error.to_owned(),
                });
                0
            }
            Token::PublicArm => {
                rows.push(GatewayLifecycleRow::FaultGatewayPublicArmFailure { at_ms });
                0
            }
            Token::UpstreamArm => {
                rows.push(GatewayLifecycleRow::FaultGatewayUpstreamArmFailure { at_ms });
                0
            }
            Token::Own(LifecycleOwn::Withdraw) => {
                rows.push(GatewayLifecycleRow::WithdrawRoute { at_ms });
                0
            }
            Token::Own(LifecycleOwn::Restart) => {
                rows.push(GatewayLifecycleRow::RestartOwner { at_ms });
                RESTART_QUIET_MS
            }
        };
        at_ms += quiet + draft.gap();
    }
    let shutdown_at = at_ms.max(retained_until_ms);
    rows.push(GatewayLifecycleRow::BeginShutdown { at_ms: shutdown_at, grace_ms });
    rows.push(GatewayLifecycleRow::Heal { at_ms: shutdown_at + draft.gap() });
    TimelineFile::planned(invariant, seed, draft.draws, rows)
}

/// Plan `gateway-application-shutdown-converges`: a pure function of the seed (ADR-0392). The
/// shutdown is the last workload row; a retained connection may outlive its grace, and a hold
/// window may still be open when it begins.
fn plan_shutdown(seed: RootSeed) -> GatewayPlan<GatewayShutdownRow> {
    let invariant = Invariant::GatewayApplicationShutdownConverges;
    let mut draft = Draft::new(seed, invariant);
    let mut body: Vec<Token<ShutdownOwn>> = draft.applies_and_retains(SHUTDOWN_APPLIES);
    body.push(Token::Own(ShutdownOwn::Shutdown {
        grace_ms: draft.workload.gen_range(SHUTDOWN_GRACE_MS),
    }));
    let has_retain = body.iter().any(|token| matches!(token, Token::Retain { .. }));
    let drawn = draw_forms(
        &mut draft.faults,
        &[Form::Hold, Form::Path, Form::PublicArm, Form::UpstreamArm, Form::Sweep],
        SHUTDOWN_HOLD_WINDOWS_MAX,
        has_retain,
    );
    place_connection_faults(&mut body, &drawn, &mut draft.faults);
    // The shutdown is the last token of the body; a hold window opens before it.
    let limit = body.len() - 1;
    insert_hold_windows(
        &mut body,
        drawn.holds,
        limit,
        true,
        (&mut draft.schedule, &mut draft.faults),
    );
    // A sweep failure sits right before the shutdown, so no row reads the failing counts between
    // the arm and the sweep that consumes it.
    let shutdown_at = body
        .iter()
        .position(|token| matches!(token, Token::Own(ShutdownOwn::Shutdown { .. })))
        .unwrap_or_else(|| unreachable!("the plan placed its shutdown token"));
    for (operation, error) in drawn.sweep.iter().rev() {
        body.insert(shutdown_at, Token::ConnectFailure { operation: *operation, error });
    }

    let (route_id, hostname) = (draft.route_id.clone(), draft.hostname.clone());
    let mut rows = Vec::new();
    let mut at_ms = 0_u64;
    for token in body {
        rows.push(match token {
            Token::Apply { path } => GatewayShutdownRow::ApplyRoute {
                at_ms,
                route_id: route_id.clone(),
                hostname: hostname.clone(),
                path,
            },
            Token::Retain { span_ms } => {
                GatewayShutdownRow::RetainConnection { at_ms, retain_span_ms: span_ms }
            }
            Token::Hold => GatewayShutdownRow::FaultGatewayConnectHold { at_ms },
            Token::Release => GatewayShutdownRow::FaultGatewayConnectRelease { at_ms },
            Token::ConnectFailure { operation, error } => {
                GatewayShutdownRow::FaultGatewayConnectFailure {
                    at_ms,
                    operation: format!("{operation:?}"),
                    error: error.to_owned(),
                }
            }
            Token::PublicArm => GatewayShutdownRow::FaultGatewayPublicArmFailure { at_ms },
            Token::UpstreamArm => GatewayShutdownRow::FaultGatewayUpstreamArmFailure { at_ms },
            Token::Own(ShutdownOwn::Shutdown { grace_ms }) => {
                GatewayShutdownRow::BeginShutdown { at_ms, grace_ms }
            }
        });
        at_ms += draft.gap();
    }
    rows.push(GatewayShutdownRow::Heal { at_ms });
    TimelineFile::planned(invariant, seed, draft.draws, rows)
}

// ---------------------------------------------------------------------------
// The ledger and the oracle
// ---------------------------------------------------------------------------

/// One status read, with each generation named by its apply ordinal.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sighting {
    listener_bound: bool,
    staged: Option<u32>,
    current: Option<u32>,
    draining: Vec<u32>,
    /// The Staged and Current application generations are the same.
    staged_is_current: bool,
    unavailable: Option<String>,
    connect: String,
}

/// What the world knows about the generations it applied.
#[derive(Debug, Default)]
struct Ledger {
    /// Apply ordinals in apply order, by route generation.
    ordinals: BTreeMap<RouteGeneration, u32>,
    /// The Route path of each ordinal.
    paths: BTreeMap<u32, String>,
    /// The latest applied generation; `None` before the first apply and after a withdrawal.
    latest: Option<u32>,
    /// Generations observed Current at some read.
    ever_current: BTreeSet<u32>,
    /// Generations superseded, withdrawn or left behind by a restart before they were Current.
    never_promotable: BTreeSet<u32>,
    /// The Current of the last read.
    prev_current: Option<u32>,
    /// The connect probe hold is armed.
    hold_open: bool,
}

impl Ledger {
    /// A new generation is applied: every generation that was not yet Current is superseded.
    fn applied(&mut self, generation: RouteGeneration, path: &str) -> u32 {
        self.supersede_unpromoted();
        let next = u32::try_from(self.ordinals.len() + 1).unwrap_or(u32::MAX);
        let ordinal = *self.ordinals.entry(generation).or_insert(next);
        // The owner stages a candidate that is neither Staged nor Current, so a Route applied again
        // after it was superseded is the same content-addressed generation and promotes once more.
        self.never_promotable.remove(&ordinal);
        self.paths.insert(ordinal, path.to_owned());
        self.latest = Some(ordinal);
        ordinal
    }

    fn withdrawn(&mut self) {
        self.supersede_unpromoted();
        self.latest = None;
    }

    /// The owner is composed again: only the durable generation is relisted.
    fn restarted(&mut self) {
        for ordinal in self.ordinals.values() {
            if Some(*ordinal) != self.latest && !self.ever_current.contains(ordinal) {
                self.never_promotable.insert(*ordinal);
            }
        }
        self.prev_current = None;
    }

    fn supersede_unpromoted(&mut self) {
        for ordinal in self.ordinals.values() {
            if !self.ever_current.contains(ordinal) {
                self.never_promotable.insert(*ordinal);
            }
        }
    }

    /// Record what a read showed.
    fn saw(&mut self, sighting: &Sighting) {
        self.ever_current.extend(sighting.current);
        self.prev_current = sighting.current;
    }

    fn ordinal_of(&self, generation: RouteGeneration) -> Option<u32> {
        self.ordinals.get(&generation).copied()
    }
}

/// What a read is checked against.
struct Facts<'a> {
    ledger: &'a Ledger,
    /// Generations of the retained connections still open at the read.
    open_retained: &'a [u32],
    shutdown_in_progress: bool,
}

/// The safety oracle: every property holds at every read, whatever the interleaving of rows.
fn check_sighting(sighting: &Sighting, facts: &Facts<'_>) -> Result<(), String> {
    let ledger = facts.ledger;
    if sighting.staged_is_current {
        return Err("Staged equals Current".to_owned());
    }
    if let Some(staged) = sighting.staged
        && Some(staged) != ledger.latest
    {
        return Err(format!("g{staged} is Staged but is not the latest applied generation"));
    }
    if let Some(current) = sighting.current
        && Some(current) != ledger.prev_current
    {
        if ledger.never_promotable.contains(&current) {
            return Err(format!(
                "g{current}, superseded or withdrawn before it was Current, became Current"
            ));
        }
        if Some(current) != ledger.latest {
            return Err(format!(
                "g{current} was promoted but is not the latest applied generation"
            ));
        }
        if ledger.hold_open {
            return Err(format!("g{current} was promoted while the connect probe was held"));
        }
    }
    if let Some(draining) = sighting.draining.iter().find(|g| !ledger.ever_current.contains(g)) {
        return Err(format!("g{draining} is Draining but was never Current"));
    }
    if sighting.unavailable.is_some()
        && let Some(current) = sighting.current
    {
        return Err(format!(
            "the application reports itself unavailable while g{current} is Current: a gate \
             that failed removes only its staged candidate"
        ));
    }
    if !facts.shutdown_in_progress
        && let Some(lost) = facts.open_retained.iter().find(|generation| {
            sighting.staged != Some(**generation)
                && sighting.current != Some(**generation)
                && !sighting.draining.contains(generation)
        })
    {
        return Err(format!("g{lost} retired before its retained connection closed"));
    }
    Ok(())
}

/// The liveness oracle, from the `heal` row: every plan ended with a shutdown, and everything the
/// faults and the clock held back has resolved.
fn check_settled(sighting: &Sighting, facts: &Facts<'_>) -> Result<(), String> {
    if !facts.open_retained.is_empty() {
        return Err(format!("{} retained connection(s) still open", facts.open_retained.len()));
    }
    if sighting.listener_bound {
        return Err("the listener is still bound after shutdown".to_owned());
    }
    if sighting.staged.is_some() {
        return Err("a generation is still Staged".to_owned());
    }
    if !sighting.draining.is_empty() {
        return Err(format!("{} generation(s) still Draining", sighting.draining.len()));
    }
    if sighting.current.is_some() {
        return Err(format!(
            "Current is {} where nothing remains after shutdown",
            render_ordinal(sighting.current)
        ));
    }
    Ok(())
}

/// The non-secret fields of a shutdown report the oracle reads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ShutdownFacts {
    forced_connections: u32,
    task_failures: usize,
    cleanup_failures: usize,
    application_errors: usize,
    identity_empty: bool,
    residual_connect: bool,
}

impl ShutdownFacts {
    fn of(report: &GatewayShutdownReport) -> Self {
        Self {
            forced_connections: report.forced_connections,
            task_failures: report.task_failures.len(),
            cleanup_failures: report.cleanup_failures.len(),
            application_errors: report.application_errors.len(),
            identity_empty: report.identity_empty,
            residual_connect: report.residual_connect.is_some(),
        }
    }

    fn render(&self) -> String {
        format!(
            "clean={} forced={} identity_empty={} residual={}",
            self.forced_connections == 0
                && self.task_failures == 0
                && self.cleanup_failures == 0
                && self.application_errors == 0
                && self.identity_empty
                && !self.residual_connect,
            self.forced_connections,
            self.identity_empty,
            self.residual_connect
        )
    }
}

/// A shutdown finishes with no failure of any task, cleanup or application command, an empty
/// identity slot and no residual connect state; it forces no more connections than the retained
/// connections still open at the drain deadline.
fn check_shutdown_report(
    facts: &ShutdownFacts,
    drain_deadline_ns: u64,
    open_retained_close_ns: &[u64],
) -> Result<(), String> {
    if facts.task_failures + facts.cleanup_failures + facts.application_errors > 0 {
        return Err(format!("the shutdown report is not clean: {}", facts.render()));
    }
    if !facts.identity_empty {
        return Err("the gateway identity slot was not empty after shutdown".to_owned());
    }
    if facts.residual_connect {
        return Err("residual connect state after shutdown".to_owned());
    }
    let outlived =
        open_retained_close_ns.iter().filter(|close| **close > drain_deadline_ns).count();
    if usize::try_from(facts.forced_connections).unwrap_or(usize::MAX) > outlived {
        return Err(format!(
            "{} connection(s) were forced though only {outlived} retained connection(s) outlived \
             the drain deadline",
            facts.forced_connections
        ));
    }
    Ok(())
}

/// The shutdown's report when a read of the final sweep was armed to fail
/// (`GatewayHandle::shutdown` sweeps the connect path and reports what it could not read as
/// `residual_connect`): the report must say so, and every other part of the closing contract
/// holds as in [`check_shutdown_report`]. With no sweep failure armed the report is held to
/// [`check_shutdown_report`] unchanged.
fn check_shutdown_report_under(
    facts: &ShutdownFacts,
    drain_deadline_ns: u64,
    open_retained_close_ns: &[u64],
    sweep_armed: bool,
) -> Result<(), String> {
    if !sweep_armed {
        return check_shutdown_report(facts, drain_deadline_ns, open_retained_close_ns);
    }
    if !facts.residual_connect {
        return Err("a failed read of the final sweep was not reported as residual connect state"
            .to_owned());
    }
    let failures = ShutdownFacts { residual_connect: false, ..facts.clone() };
    check_shutdown_report(&failures, drain_deadline_ns, open_retained_close_ns)
}

fn render_ordinal(ordinal: Option<u32>) -> String {
    ordinal.map_or_else(|| "-".to_owned(), |ordinal| format!("g{ordinal}"))
}

fn render_sighting(sighting: &Sighting, counts: (Option<u32>, Option<u32>)) -> String {
    format!(
        "listener={} staged={} current={} draining=[{}] unavailable={} connect={} intents={:?} \
         receipts={:?}",
        if sighting.listener_bound { "bound" } else { "unbound" },
        render_ordinal(sighting.staged),
        render_ordinal(sighting.current),
        sighting.draining.iter().map(|g| format!("g{g}")).collect::<Vec<_>>().join(","),
        sighting.unavailable.as_deref().unwrap_or("-"),
        sighting.connect,
        counts.0,
        counts.1,
    )
}

// ---------------------------------------------------------------------------
// The rig: one production composition over Sim ports
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Addresses {
    bind: Ipv4Addr,
    vip: Ipv4Addr,
}

impl Addresses {
    /// The address pair of `slot` for a scenario of `kind`.
    fn at(kind: u8, slot: u64) -> Self {
        let third = u8::try_from(slot / 250).unwrap_or(0);
        let fourth = u8::try_from(slot % 250).unwrap_or(0) + 1;
        Self {
            bind: Ipv4Addr::new(127, kind, third, fourth),
            vip: Ipv4Addr::new(127, kind + 2, third, fourth),
        }
    }
}

/// Claim a distinct address pair for one scenario of `kind` by binding the Service frontend
/// listener at the first free slot.
///
/// The addresses are process-private state: nothing in the trace renders them. The search starts
/// from a slot mixed from the seed and the process id, so concurrent processes that run the same
/// or neighbouring seeds land apart without touching the seed-determined trace. The bind is the
/// claim: `AddrInUse` moves to the next slot, any other error is returned.
fn claim_addresses(kind: u8, seed: u64) -> Result<(Addresses, std::net::TcpListener), String> {
    let mixed = (seed ^ (u64::from(std::process::id()) << 32)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let start = (mixed >> 16) % SLOTS;
    for step in 0..SLOTS {
        let addresses = Addresses::at(kind, (start + step) % SLOTS);
        match std::net::TcpListener::bind((addresses.vip, SERVICE_PORT)) {
            Ok(listener) => return Ok((addresses, listener)),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {}
            Err(error) => {
                return Err(format!("Service frontend listener: {}", error.kind()));
            }
        }
    }
    Err("no free loopback address pair for the scenario".to_owned())
}

/// The durable stores and Sim ports one composition is built from; they outlive a restart.
struct Ports {
    hostname: String,
    chain_path: std::path::PathBuf,
    key_path: std::path::PathBuf,
    addresses: Addresses,
    clock: Arc<SimClock>,
    intent: Arc<LocalIntentStore>,
    observations: Arc<SimObservationStore>,
    vip_view: Arc<SimServiceVipView>,
    connect: Arc<SimGatewayConnectDataplane>,
    hold: SimConnectHold,
    relay: Arc<SimGatewayRelay>,
    identity: Arc<SimGatewayIdentityActionTarget>,
    entropy_seed: u64,
    /// The Sim dataplane the connect port shares: the world re-programs the Service's frontend
    /// through it.
    dataplane: Arc<SimDataplane>,
    /// The identity the Sim peer behind the Service's endpoint presents. It outlives a restart.
    presented_peer: parking_lot::Mutex<SpiffeId>,
    /// The live composition's client mTLS, so the presented peer can change while it runs.
    client: parking_lot::Mutex<Option<Arc<SimGatewayClientMtls>>>,
}

/// The connect operation named by a `fault-gateway-connect-failure` row: the variant name of
/// `ConnectOperation`, which the feature-delta leaves unspelled.
fn parse_operation(name: &str) -> Option<ConnectOperation> {
    [
        ConnectOperation::Probe,
        ConnectOperation::OpenUpstream,
        ConnectOperation::TakeReceipt,
        ConnectOperation::Cleanup,
        ConnectOperation::CleanupAllGatewayIntents,
        ConnectOperation::SelectedBackendIdentity,
        ConnectOperation::LiveIntentCount,
        ConnectOperation::LiveReceipts,
    ]
    .into_iter()
    .find(|operation| format!("{operation:?}") == name)
}

/// The error named by a `fault-gateway-connect-failure` row: a payload-free variant name of
/// `GatewayConnectDataplaneError`.
fn parse_connect_error(name: &str) -> Option<GatewayConnectDataplaneError> {
    match name {
        "Unavailable" => Some(GatewayConnectDataplaneError::Unavailable),
        "Kernel" => Some(GatewayConnectDataplaneError::Kernel),
        _ => None,
    }
}

fn node_id() -> Result<NodeId, String> {
    NodeId::new(HOST).map_err(|error| format!("node ID: {error}"))
}

fn frontend_for(addresses: Addresses) -> Result<ServiceFrontend, String> {
    ServiceFrontend::new(
        ServiceVip::new(addresses.vip.into()).map_err(|error| format!("VIP: {error}"))?,
        NonZeroU16::new(SERVICE_PORT).ok_or("service port is nonzero")?,
        Proto::Tcp,
    )
    .map_err(|error| format!("frontend: {error}"))
}

fn build_route(route_id: &str, hostname: &str, path: &str) -> Result<Route, String> {
    Route::from_submit(PublicRouteInput {
        id: route_id.to_owned(),
        hostname: hostname.to_owned(),
        path: path.to_owned(),
        path_match: "segment_prefix".to_owned(),
        certified_key: "api-origin".to_owned(),
        target: ServiceListenerReferenceInput {
            service: "api".to_owned(),
            port: SERVICE_PORT,
            protocol: "tcp".to_owned(),
        },
    })
    .map_err(|error| format!("Route input: {error}"))
}

/// A gateway identity slot holding a freshly issued, audited SVID at the first
/// epoch.
fn fresh_identity(
    clock: &Arc<SimClock>,
    entropy_seed: u64,
) -> Result<Arc<SimGatewayIdentityActionTarget>, String> {
    let node = node_id()?;
    let identity = Arc::new(SimGatewayIdentityActionTarget::new(GatewayIdentityDesired {
        epoch: GatewayIdentityEpoch::first(),
        spiffe_id: Some(SpiffeId::for_gateway(&node)),
    }));
    let ca = SimCa::new(Arc::new(SimEntropy::new(entropy_seed)));
    let now = clock.unix_now();
    let material = ca
        .issue_svid(&SvidRequest::new(
            SpiffeId::for_gateway(&node),
            UnixInstant::from_unix_duration(now),
            UnixInstant::from_unix_duration(now + Duration::from_secs(86_400)),
        ))
        .map_err(|error| format!("gateway SVID: {error}"))?;
    identity.hold_audited(GatewayIdentityEpoch::first(), material);
    Ok(identity)
}

/// Compose the production owner over the durable stores and Sim ports.
async fn compose(
    ports: &Ports,
) -> Result<(GatewayHandle, GatewayRouteCommands, GatewayStatusReads), String> {
    let config = GatewayConfig::new(
        ports.addresses.bind,
        ManualCertifiedKeyConfig::new(
            PublicCertifiedKeyId::new("api-origin")
                .map_err(|error| format!("certified-key ID: {error}"))?,
            ports.chain_path.clone(),
            ports.key_path.clone(),
        ),
    );
    let kek_id = KekId::new("overdrive-public-certified-key")
        .map_err(|error| format!("custody KEK ID: {error}"))?;
    let kek = Arc::new(SimKek::new().with(&kek_id, [0x5a; KEK_LEN]));
    let intent_port: Arc<dyn IntentStore> = ports.intent.clone();
    let observation_port: Arc<dyn ObservationStore> = ports.observations.clone();
    let clock_port: Arc<dyn Clock> = ports.clock.clone();
    let node = node_id()?;
    let builder = UnboundGatewayBuilder::new(
        node.clone(),
        config,
        intent_port,
        observation_port,
        ports.vip_view.clone(),
        Arc::new(PublicCertifiedKeyAeadCodec::new(kek)),
        clock_port.clone(),
    )
    .await
    .map_err(|error| format!("gateway builder: {error}"))?;
    let routes = builder.route_commands();
    let status = builder.status_reads();
    let (builder, seal) = builder.into_builder();
    let client = Arc::new(SimGatewayClientMtls::new(seal, ports.relay.clone(), clock_port.clone()));
    client.set_peer(ports.presented_peer.lock().clone());
    *ports.client.lock() = Some(Arc::clone(&client));
    let evaluation = Evaluation {
        reconciler: ReconcilerName::new("gateway-svid-lifecycle")
            .map_err(|error| format!("reconciler name: {error}"))?,
        target: TargetResource::new(&format!("node/{}", node.as_str()))
            .map_err(|error| format!("target: {error}"))?,
    };
    let lifecycle = SimGatewayIdentityLifecycleControl::new(
        ports.identity.clone(),
        Arc::new(parking_lot::Mutex::new(EvaluationBroker::new())),
        evaluation,
        clock_port,
    )
    .with_hold(ports.hold.clone());
    let connect: Arc<dyn GatewayConnectDataplane> = ports.connect.clone();
    let dependencies = GatewayRuntimeDependencies::new(
        GatewayLimits::first_slice(),
        connect,
        client,
        Arc::new(lifecycle),
        ports.relay.clone(),
    );
    Ok((builder.start(dependencies).await.into_parts(), routes, status))
}

/// The one public hostname a plan's Route and certificate carry: every `apply-route` row names it.
fn plan_hostname<R: ScenarioRows>(plan: &GatewayPlan<R>) -> Result<String, String> {
    let mut names = plan.row.iter().filter_map(ScenarioRows::hostname);
    let first = names.next().ok_or_else(|| "the plan applies no Route".to_owned())?;
    if let Some(other) = names.find(|name| *name != first) {
        return Err(format!("the plan names two hostnames: {first} and {other}"));
    }
    Ok(first.to_owned())
}

/// DER: one tag-length-value.
fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match u8::try_from(content.len()) {
        Ok(short) if short < 0x80 => out.push(short),
        _ => {
            let length = content.len().to_be_bytes();
            let significant: Vec<u8> =
                length.iter().copied().skip_while(|octet| *octet == 0).collect();
            out.push(0x80 | u8::try_from(significant.len()).unwrap_or(u8::MAX));
            out.extend(significant);
        }
    }
    out.extend_from_slice(content);
    out
}

fn base64_pem(label: &str, der: &[u8]) -> String {
    use base64::Engine as _;
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    let mut pem = format!("-----BEGIN {label}-----\n");
    for line in body.as_bytes().chunks(64) {
        pem.push_str(&String::from_utf8_lossy(line));
        pem.push('\n');
    }
    pem.push_str("-----END ");
    pem.push_str(label);
    pem.push_str("-----\n");
    pem
}

/// A throwaway self-signed-shaped leaf over the fixture key, valid 2020..2100, whose one dNSName
/// SAN is `hostname`; it protects nothing. Nothing in the world verifies a certificate signature
/// (the owner parses the leaf, checks its validity window and key correspondence), so the
/// signature is a fixed well-formed placeholder: the bytes are a pure function of `hostname`.
fn fixture_chain_pem(hostname: &str) -> Result<String, String> {
    use base64::Engine as _;
    let body: String = FIXTURE_KEY_PEM.lines().filter(|line| !line.starts_with("-----")).collect();
    let pkcs8 = base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|error| format!("fixture key: {error}"))?;
    let key = rustls::pki_types::PrivateKeyDer::try_from(pkcs8.as_slice())
        .map_err(|error| format!("fixture key: {error}"))?;
    let signing = rustls::crypto::ring::sign::any_supported_type(&key)
        .map_err(|error| format!("fixture key: {error}"))?;
    let spki = signing.public_key().ok_or_else(|| "fixture key has no public half".to_owned())?;

    let signature_algorithm =
        der(0x30, &der(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]));
    let name = der(
        0x30,
        &der(
            0x31,
            &der(
                0x30,
                &[der(0x06, &[0x55, 0x04, 0x03]), der(0x0c, b"overdrive-sim fixture")].concat(),
            ),
        ),
    );
    let validity =
        der(0x30, &[der(0x17, b"200101000000Z"), der(0x18, b"21000101000000Z")].concat());
    let subject_alt_name = der(
        0x30,
        &[der(0x06, &[0x55, 0x1d, 0x11]), der(0x04, &der(0x30, &der(0x82, hostname.as_bytes())))]
            .concat(),
    );
    let tbs = der(
        0x30,
        &[
            der(0xa0, &der(0x02, &[0x02])),
            der(0x02, &[0x01]),
            signature_algorithm.clone(),
            name.clone(),
            validity,
            name,
            spki.as_ref().to_vec(),
            der(0xa3, &der(0x30, &subject_alt_name)),
        ]
        .concat(),
    );
    let placeholder_signature =
        der(0x03, &[&[0x00][..], &[0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x01]].concat());
    let certificate = der(0x30, &[tbs, signature_algorithm, placeholder_signature].concat());
    Ok(base64_pem("CERTIFICATE", &certificate))
}

fn write_private(path: &std::path::Path, contents: &str, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::write(path, contents).map_err(|error| format!("write {}: {error}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| format!("chmod {}: {error}", path.display()))
}

async fn persist_api_service(
    intent: &LocalIntentStore,
    vip: Ipv4Addr,
) -> Result<Arc<SimServiceVipView>, String> {
    let service = Service::from_submit(ServiceSpecInput {
        id: "api".to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(10),
            memory: ByteSize::new(16 * 1024 * 1024),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/bin/true".to_owned(),
            args: Vec::new(),
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port: SERVICE_PORT, protocol: "tcp".to_owned() }],
        startup_probes: Vec::new(),
        readiness_probes: Vec::new(),
        liveness_probes: Vec::new(),
    })
    .map_err(|error| format!("api Service input: {error}"))?;
    let service_intent = WorkloadIntent::Service(service);
    let digest = service_intent.spec_digest().map_err(|error| format!("digest: {error}"))?;
    declare_workload(intent, &service_intent).await;
    Ok(Arc::new(SimServiceVipView::new(BTreeMap::<ContentHash, ServiceVip>::from([(
        digest,
        ServiceVip::new(vip.into()).map_err(|error| format!("VIP: {error}"))?,
    )]))))
}

/// The id the owner reports for an application generation: the first eight bytes of its digest.
fn application_id(generation: &GatewayApplicationGenerationStatus) -> u64 {
    let bytes = generation.application_generation.as_bytes();
    let mut head = [0_u8; 8];
    head.copy_from_slice(&bytes[..8]);
    u64::from_be_bytes(head)
}

/// The generations of an application status row, by the ids the owner reports, `draining`
/// ascending.
fn status_of(row: &GatewayApplicationStatusRowV1) -> ApplicationStatusRead {
    let mut draining: Vec<u64> = row.draining.iter().map(application_id).collect();
    draining.sort_unstable();
    ApplicationStatusRead {
        staged: row.staged.as_ref().map(application_id),
        current: row.current.as_ref().map(application_id),
        draining,
    }
}

/// An armed failure on the path of a retained connection, in the order the connection meets them
/// (`serve_connection` accepts the public leg, then the connector opens the upstream, takes its
/// receipt, resolves the selected identity and arms the upstream leg).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathFault {
    PublicArm,
    OpenUpstream,
    TakeReceipt,
    SelectedIdentity,
    UpstreamArm,
}

/// The failures the world armed on its ports and has not seen act.
#[derive(Debug, Default)]
struct Armed {
    open_upstream: u32,
    take_receipt: u32,
    selected_identity: u32,
    public_arm: bool,
    upstream_arm: bool,
    /// Armed reads of the final sweep, by operation.
    sweep: BTreeMap<ConnectOperation, u32>,
}

impl Armed {
    fn connect(&mut self, operation: ConnectOperation) {
        match operation {
            ConnectOperation::OpenUpstream => self.open_upstream += 1,
            ConnectOperation::TakeReceipt => self.take_receipt += 1,
            ConnectOperation::SelectedBackendIdentity => self.selected_identity += 1,
            ConnectOperation::CleanupAllGatewayIntents
            | ConnectOperation::LiveIntentCount
            | ConnectOperation::LiveReceipts => *self.sweep.entry(operation).or_default() += 1,
            // The probe fires at a boot's first gate, and the per-intent cleanup fires at the end
            // of a dial; neither is read back by the world.
            ConnectOperation::Probe | ConnectOperation::Cleanup => {}
        }
    }

    /// The failure the next retained connection meets first.
    const fn next_on_path(&self) -> Option<PathFault> {
        if self.public_arm {
            Some(PathFault::PublicArm)
        } else if self.open_upstream > 0 {
            Some(PathFault::OpenUpstream)
        } else if self.take_receipt > 0 {
            Some(PathFault::TakeReceipt)
        } else if self.selected_identity > 0 {
            Some(PathFault::SelectedIdentity)
        } else if self.upstream_arm {
            Some(PathFault::UpstreamArm)
        } else {
            None
        }
    }

    const fn acted(&mut self, fault: PathFault) {
        match fault {
            PathFault::PublicArm => self.public_arm = false,
            PathFault::OpenUpstream => self.open_upstream -= 1,
            PathFault::TakeReceipt => self.take_receipt -= 1,
            PathFault::SelectedIdentity => self.selected_identity -= 1,
            PathFault::UpstreamArm => self.upstream_arm = false,
        }
    }

    fn sweep_pending(&self) -> bool {
        self.sweep.values().any(|count| *count > 0)
    }

    /// A shutdown's final sweep read every operation once.
    fn swept(&mut self) {
        for count in self.sweep.values_mut() {
            *count = count.saturating_sub(1);
        }
    }
}

/// What a retained connection's first request was answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Served,
    BadGateway,
    /// The public handshake was refused: no leg was admitted.
    Refused,
}

impl Answer {
    const fn label(self) -> &'static str {
        match self {
            Self::Served => "served",
            Self::BadGateway => "bad-gateway",
            Self::Refused => "refused",
        }
    }

    /// What a connection that meets `fault` first is answered with.
    const fn owed(fault: Option<PathFault>) -> Self {
        match fault {
            None => Self::Served,
            Some(PathFault::PublicArm) => Self::Refused,
            Some(_) => Self::BadGateway,
        }
    }
}

/// One retained connection: the client end, the generation it pins and when its idle span ends.
struct Retained {
    client: TcpStream,
    generation: u32,
    /// The application generation id the connection's lease retains, as the owner reports it.
    application: u64,
    close_at_ns: u64,
    closed: bool,
    /// The trace already records the connection's close.
    close_recorded: bool,
}

/// Why the world began a shutdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Restart,
    Final,
}

/// A shutdown the world began and has not yet seen finish.
struct InFlight {
    task: tokio::task::JoinHandle<GatewayShutdownReport>,
    purpose: Purpose,
    drain_deadline_ns: u64,
    open_close_ns: Vec<u64>,
    /// A read of the final sweep was armed to fail when the shutdown began.
    sweep_armed: bool,
}

pub(crate) struct GatewayWorld<R> {
    scenario: PhantomData<fn(&R)>,
    ports: Ports,
    _dir: TempDir,
    _frontend_listener: std::net::TcpListener,
    routes: GatewayRouteCommands,
    status: GatewayStatusReads,
    handle: Option<GatewayHandle>,
    shutdown: Option<InFlight>,
    retained: Vec<Retained>,
    pacer: TickPacer,
    now_ns: u64,
    ledger: Ledger,
    /// The id of the one Route the plan applies.
    route_id: Option<String>,
    /// The final shutdown's report, once it finished.
    report: Option<ShutdownFacts>,
    /// Failures armed on the ports and not yet seen to act.
    armed: Armed,
    /// While another workload holds the Service's address: the number of upstream legs the relay
    /// had minted when it took it. No leg may be minted while it holds the address.
    other_workload_since_legs: Option<usize>,
    /// The effects observed in the step in progress (ADR-0401).
    effects: Vec<GatewayEffect>,
    /// The closed steps of the run: each with an effect, and the status read at its end.
    steps: Vec<SpecStep<GatewayEffect>>,
    /// The owner's published status rows, from the store's subscription taken before the owner was
    /// composed.
    published: parking_lot::Mutex<LagAwareSubscription>,
    /// The subscription reported a gap: rows may be missing, so the run is not validated.
    lagged: bool,
    /// The final shutdown began: the spec has no action for it, so the trace stops there.
    recording: bool,
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

impl<R: ScenarioRows> GatewayWorld<R> {
    async fn build(plan: &GatewayPlan<R>, kind: Kind) -> Result<Self, Violation> {
        Self::start(plan, kind).await.map_err(violation)
    }

    async fn start(plan: &GatewayPlan<R>, kind: Kind) -> Result<Self, String> {
        let (addresses, listener) = claim_addresses(kind.address_kind(), plan.draws.ids_seed)?;
        let dir = tempfile::tempdir().map_err(|error| format!("tempdir: {}", error.kind()))?;
        let chain_path = dir.path().join("api-origin-chain.pem");
        let key_path = dir.path().join("api-origin-key.pem");
        let hostname = plan_hostname(plan)?;
        write_private(&chain_path, &fixture_chain_pem(&hostname)?, 0o644)?;
        write_private(&key_path, FIXTURE_KEY_PEM, 0o600)?;
        let clock = Arc::new(SimClock::new());
        let intent = Arc::new(
            LocalIntentStore::open_in_memory().map_err(|error| format!("intent store: {error}"))?,
        );
        let node = node_id()?;
        let observations = Arc::new(SimObservationStore::single_peer(node));
        let vip_view = persist_api_service(&intent, addresses.vip).await?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("nonblocking frontend listener: {}", error.kind()))?;
        let frontend = frontend_for(addresses)?;

        let workload = WorkloadId::new("api").map_err(|error| format!("workload ID: {error}"))?;
        let backend_identity = SpiffeId::for_workload(&workload);
        let dataplane = Arc::new(SimDataplane::new());
        dataplane
            .update_service(
                frontend,
                vec![Backend {
                    workload_identity: backend_identity.clone(),
                    addr: std::net::SocketAddr::from((addresses.vip, SERVICE_PORT)),
                    weight: 1,
                    healthy: true,
                }],
            )
            .await
            .map_err(|error| format!("program the Service: {error}"))?;
        let connect = Arc::new(SimGatewayConnectDataplane::new(Arc::clone(&dataplane)));
        let hold = connect.connect_hold();
        let relay = Arc::new(SimGatewayRelay::new(clock.clone()));

        let entropy_seed = plan.draws.entropy_seed;
        let identity = fresh_identity(&clock, entropy_seed)?;
        let ports = Ports {
            hostname,
            chain_path,
            key_path,
            addresses,
            clock,
            intent,
            observations,
            vip_view,
            connect,
            hold,
            relay,
            identity,
            presented_peer: parking_lot::Mutex::new(backend_identity),
            entropy_seed,
            dataplane,
            client: parking_lot::Mutex::new(None),
        };
        let published = ports
            .observations
            .subscribe_all_events()
            .await
            .map_err(|error| format!("subscribe to the owner's status rows: {error:?}"))?;
        let (handle, routes, status) = compose(&ports).await?;
        Ok(Self {
            scenario: PhantomData,
            ports,
            _dir: dir,
            _frontend_listener: listener,
            routes,
            status,
            handle: Some(handle),
            shutdown: None,
            retained: Vec::new(),
            pacer: TickPacer::new(OWNER_TICK),
            now_ns: 0,
            ledger: Ledger::default(),
            route_id: None,
            report: None,
            armed: Armed::default(),
            other_workload_since_legs: None,
            effects: Vec::new(),
            steps: Vec::new(),
            published: parking_lot::Mutex::new(published),
            lagged: false,
            recording: true,
        })
    }

    /// Fold the status rows the owner published since the last drain into the step in progress,
    /// in the order the store accepted them.
    fn drain_published(&mut self) {
        while let Some(Some(event)) = self.published.get_mut().next().now_or_never() {
            match event {
                SubscriptionEvent::Row(ObservationRow::GatewayApplicationStatus(row)) => {
                    if self.recording {
                        self.effects.push(GatewayEffect::StatusPublished(status_of(&row)));
                    }
                }
                SubscriptionEvent::Row(_) => {}
                SubscriptionEvent::Lagged { .. } => self.lagged |= self.recording,
            }
        }
    }

    /// Record an effect the owner or its ports produced in the step in progress, after every row
    /// the owner published before it.
    fn record(&mut self, effect: GatewayEffect) {
        self.drain_published();
        if self.recording {
            self.effects.push(effect);
        }
    }

    /// Record the closes that fell due at the clock tick just made, without folding in the rows
    /// the owner published since: a close takes effect when the clock passes its span, so a row
    /// the owner published after that instant is a consequence of it and follows it.
    fn record_due_closes(&mut self) {
        let now = self.now_ns;
        for retained in &mut self.retained {
            if !retained.close_recorded && retained.close_at_ns <= now {
                retained.close_recorded = true;
                if self.recording {
                    self.effects
                        .push(GatewayEffect::ConnectionClosed { generation: retained.application });
                }
            }
        }
    }

    /// The run the recorded steps derive, or why the scenario is not validated: a subscription
    /// that lagged (rows may be missing; the derivation cannot see it), or a row sequence the
    /// derivation cannot classify.
    fn gateway_run(&self) -> Result<SpecRun, NotValidated> {
        if self.lagged {
            return Err(NotValidated(
                "the owner's status-row subscription lagged: rows may be missing",
            ));
        }
        SpecRun::derive(self.steps.clone())
    }

    /// Read `GatewayStatusReads::application_status()` as the owner reports it.
    async fn read_application(&self) -> Result<ApplicationStatusRead, Violation> {
        let row = self
            .status
            .application_status()
            .await
            .map_err(|error| violation(format!("application status read: {error}")))?;
        Ok(row.as_ref().map_or_else(
            || ApplicationStatusRead { staged: None, current: None, draining: Vec::new() },
            status_of,
        ))
    }

    /// Close the step in progress: with any effect observed, record it with the application
    /// status read at its end; a step with no effect is not recorded.
    async fn close_step(&mut self) -> Result<(), Violation> {
        if !self.recording {
            return Ok(());
        }
        self.drain_published();
        if self.effects.is_empty() {
            return Ok(());
        }
        let status = self.read_application().await?;
        let effects = std::mem::take(&mut self.effects);
        self.steps.push(SpecStep { effects, state: status });
        Ok(())
    }

    fn live_counts(&self) -> (Option<u32>, Option<u32>) {
        (
            self.ports.connect.live_intent_count().ok(),
            self.ports
                .connect
                .live_receipts()
                .ok()
                .and_then(|receipts| u32::try_from(receipts.len()).ok()),
        )
    }

    /// Two settles: the I/O-woken task a first settle woke has then run.
    async fn settle_hops() {
        settle().await;
        settle().await;
    }

    fn open_retained(&self) -> Vec<u32> {
        self.retained
            .iter()
            .filter(|r| !r.closed && r.close_at_ns > self.now_ns)
            .map(|r| r.generation)
            .collect()
    }

    /// Read the application status as a `Sighting`.
    async fn sight(&self) -> Result<Sighting, Violation> {
        let row = self
            .status
            .application_status()
            .await
            .map_err(|error| violation(format!("application status read: {error}")))?;
        let ordinal =
            |generation: &overdrive_core::public_ingress::GatewayApplicationGenerationStatus| {
                self.ledger.ordinal_of(generation.route_generation)
            };
        let Some(row) = row else {
            return Ok(Sighting {
                listener_bound: false,
                staged: None,
                current: None,
                draining: Vec::new(),
                staged_is_current: false,
                unavailable: None,
                connect: "no-row".to_owned(),
            });
        };
        let known =
            |generation: &overdrive_core::public_ingress::GatewayApplicationGenerationStatus| {
                ordinal(generation).ok_or_else(|| {
                    violation("the status names a generation the world never applied".to_owned())
                })
            };
        let staged = row.staged.as_ref().map(known).transpose()?;
        let current = row.current.as_ref().map(known).transpose()?;
        let mut draining = row.draining.iter().map(known).collect::<Result<Vec<_>, _>>()?;
        draining.sort_unstable();
        Ok(Sighting {
            listener_bound: matches!(row.listener, GatewayListenerStatus::Bound { .. }),
            staged,
            current,
            draining,
            staged_is_current: matches!(
                (&row.staged, &row.current),
                (Some(s), Some(c)) if s.application_generation == c.application_generation
            ),
            unavailable: row.unavailable.map(|cause| format!("{cause:?}")),
            connect: format!("{:?}", row.connect_path),
        })
    }

    /// Read, check and trace the status after `label`; a shutdown in progress traces the label
    /// only (a read then depends on how far the shutdown task has progressed).
    async fn observe(&mut self, label: &str, trace: &mut Trace) -> Result<(), Violation> {
        Self::settle_hops().await;
        let sighting = self.sight().await?;
        let in_progress = self.shutdown.is_some();
        self.check(&sighting)?;
        if in_progress {
            trace.scenario(label, "shutdown in progress");
        } else {
            trace.scenario(label, render_sighting(&sighting, self.live_counts()));
        }
        self.ledger.saw(&sighting);
        Ok(())
    }

    fn check(&self, sighting: &Sighting) -> Result<(), Violation> {
        let open = self.open_retained();
        let facts = Facts {
            ledger: &self.ledger,
            open_retained: &open,
            shutdown_in_progress: self.shutdown.is_some(),
        };
        check_sighting(sighting, &facts).map_err(violation)?;
        self.check_other_workload_untouched()
    }

    /// The upstream legs the relay minted: each one is a completed handshake with whichever
    /// workload the dataplane selected.
    fn upstream_legs(&self) -> usize {
        self.ports
            .relay
            .leg_transcripts()
            .iter()
            .filter(|leg| leg.role == LegRole::Upstream)
            .count()
    }

    /// While another workload holds the Service's address, no leg is armed toward it.
    fn check_other_workload_untouched(&self) -> Result<(), Violation> {
        let Some(baseline) = self.other_workload_since_legs else {
            return Ok(());
        };
        let now = self.upstream_legs();
        if now > baseline {
            return Err(violation(format!(
                "{} upstream leg(s) were armed toward a workload other than the Route's Service",
                now - baseline
            )));
        }
        Ok(())
    }

    fn require_owner(&self, op: &str) -> Result<(), Violation> {
        if self.handle.is_some() {
            Ok(())
        } else {
            Err(violation(format!("the plan placed `{op}` while the owner is down")))
        }
    }

    async fn apply_route(
        &mut self,
        (route_id, hostname, path): (&str, &str, &str),
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        self.require_owner("apply-route")?;
        let route = build_route(route_id, hostname, path).map_err(violation)?;
        self.route_id = Some(route_id.to_owned());
        let ordinal = self.ledger.applied(route.route_generation(), path);
        // Recorded before the command: the rows its apply makes the owner publish follow it.
        self.record(GatewayEffect::RouteDeclared);
        self.routes
            .routes()
            .apply(route)
            .await
            .map_err(|error| violation(format!("apply Route g{ordinal}: {error}")))?;
        trace.scenario("apply", format!("route={route_id} path={path} generation=g{ordinal}"));
        self.observe("apply-route", trace).await
    }

    async fn withdraw_route(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.require_owner("withdraw-route")?;
        let id = self.route_id()?;
        self.ledger.withdrawn();
        // Recorded before the command: the row its withdraw makes the owner publish follows it.
        self.record(GatewayEffect::RouteWithdrawn);
        self.routes
            .routes()
            .withdraw(id)
            .await
            .map_err(|error| violation(format!("withdraw Route: {error}")))?;
        self.observe("withdraw-route", trace).await
    }

    fn route_id(&self) -> Result<RouteId, Violation> {
        self.route_id
            .as_deref()
            .ok_or_else(|| violation("the plan withdraws a Route it never applied".to_owned()))
            .and_then(|id| {
                RouteId::new(id).map_err(|error| violation(format!("Route ID: {error}")))
            })
    }
}

impl<R: ScenarioRows> GatewayWorld<R> {
    /// Open a keep-alive connection on the Current generation, scripted to serve one response
    /// and idle `span` of injected time before the peer's close_notify.
    async fn retain_connection(
        &mut self,
        span_ms: u64,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        self.require_owner("retain-connection")?;
        let sighting = self.sight().await?;
        let (Some(current), true) = (sighting.current, sighting.listener_bound) else {
            trace.scenario("retain-skipped", "no Current generation to retain a connection on");
            return self.observe("retain-connection", trace).await;
        };
        let path = self.ledger.paths.get(&current).cloned().unwrap_or_default();
        let application = self.read_application().await?.current.ok_or_else(|| {
            violation("a Current generation the status read does not show".to_owned())
        })?;
        let span = Duration::from_millis(span_ms);
        let first = self.ports.relay.leg_transcripts().len();
        // The scripts a connection that meets an armed failure never reaches are not queued: the
        // relay would play them for a later connection.
        let held_by_other = self.other_workload_since_legs.is_some();
        let owed = match (self.armed.next_on_path(), held_by_other) {
            // Another workload holds the address: the gate refuses it, a 502 with no leg. The
            // refusal precedes the upstream arm, so an armed upstream-arm failure stays armed.
            (None | Some(PathFault::UpstreamArm), true) => Answer::BadGateway,
            (fault, _) => Answer::owed(fault),
        };
        if owed != Answer::Refused {
            self.ports.relay.script_public_connection(PublicLegScript {
                sni: PublicHostname::new(&self.ports.hostname)
                    .map_err(|error| violation(format!("SNI: {error}")))?,
                inbound: LegScript::new()
                    .octets(
                        format!(
                            "GET {path}/retained HTTP/1.1\r\nHost: {}\r\n\r\n",
                            self.ports.hostname
                        )
                        .into_bytes(),
                    )
                    .quiet(span)
                    .close_notify(),
            });
        }
        if owed == Answer::Served {
            self.ports.relay.script_upstream_leg(
                LegScript::new()
                    .octets(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\none".to_vec()),
            );
        }
        let client = TcpStream::connect(SocketAddrV4::new(self.ports.addresses.bind, PUBLIC_PORT))
            .map_err(|error| {
                violation(format!("connect to the public listener: {}", error.kind()))
            })?;
        let answer = self.first_answer(first).await?;
        if answer != owed {
            return Err(violation(format!(
                "the retained connection was {} where {} was owed",
                answer.label(),
                owed.label()
            )));
        }
        let acted = self
            .armed
            .next_on_path()
            .filter(|fault| !(held_by_other && *fault == PathFault::UpstreamArm));
        if let Some(fault) = acted {
            self.armed.acted(fault);
        }
        if answer == Answer::Refused {
            drop(client);
            trace.scenario("connection", "refused at the handshake");
        } else {
            self.record(GatewayEffect::ConnectionOpened);
            self.retained.push(Retained {
                client,
                generation: current,
                application,
                close_at_ns: self.now_ns.saturating_add(nanos(span)),
                closed: false,
                close_recorded: false,
            });
            let detail = if answer == Answer::Served {
                format!("retained on g{current} span_ms={span_ms}")
            } else {
                format!("{} on g{current} span_ms={span_ms}", answer.label())
            };
            trace.scenario("connection", detail);
        }
        self.observe("retain-connection", trace).await
    }

    /// What the first request of the connection the relay minted after `first` legs was answered
    /// with: the status line the public leg was written, or a refusal when no public leg was
    /// admitted by the time the bounded poll ends.
    async fn first_answer(&self, first: usize) -> Result<Answer, Violation> {
        let contains = |written: &[u8], marker: &[u8]| {
            written.windows(marker.len()).any(|window| window == marker)
        };
        let mut minted = false;
        for _ in 0..SERVED_POLLS {
            settle().await;
            for leg in self
                .ports
                .relay
                .leg_transcripts_after(first)
                .iter()
                .filter(|leg| leg.role == LegRole::Public)
            {
                minted = true;
                if contains(&leg.written, RESPONSE_MARKER) {
                    return Ok(Answer::Served);
                }
                if contains(&leg.written, BAD_GATEWAY_MARKER) {
                    return Ok(Answer::BadGateway);
                }
            }
        }
        if minted {
            return Err(violation(
                "the retained connection never answered its first request".to_owned(),
            ));
        }
        Ok(Answer::Refused)
    }

    /// Begin a shutdown of the running owner; the world finishes it at the owner tick that finds
    /// it done.
    fn begin_shutdown(&mut self, grace: Duration, purpose: Purpose) -> Result<(), Violation> {
        let handle = self
            .handle
            .take()
            .ok_or_else(|| violation("the plan stops an owner that is not running".to_owned()))?;
        let drain_deadline = grace.saturating_sub(DRAIN_RESERVE);
        if purpose == Purpose::Restart {
            // After every row the owner published before it: the rows the shutdown publishes follow.
            self.record(GatewayEffect::GatewayShutdownBegan);
        }
        self.shutdown = Some(InFlight {
            task: tokio::spawn(handle.shutdown(grace)),
            purpose,
            drain_deadline_ns: self.now_ns.saturating_add(nanos(drain_deadline)),
            open_close_ns: self
                .retained
                .iter()
                .filter(|r| !r.closed)
                .map(|r| r.close_at_ns)
                .collect(),
            sweep_armed: self.armed.sweep_pending(),
        });
        Ok(())
    }

    /// The world's owner tick: close the retained connections whose span elapsed, and finish a
    /// shutdown that completed.
    async fn owner_tick(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let now = self.now_ns;
        for retained in &mut self.retained {
            if !retained.closed && retained.close_at_ns <= now {
                retained.closed = true;
                trace.scenario("connection", format!("closed on g{}", retained.generation));
            }
        }
        if !self.shutdown.as_ref().is_some_and(|flight| flight.task.is_finished()) {
            return Ok(());
        }
        let Some(flight) = self.shutdown.take() else {
            return Ok(());
        };
        let report =
            flight.task.await.map_err(|error| violation(format!("shutdown task: {error}")))?;
        let facts = ShutdownFacts::of(&report);
        check_shutdown_report_under(
            &facts,
            flight.drain_deadline_ns,
            &flight.open_close_ns,
            flight.sweep_armed,
        )
        .map_err(violation)?;
        if flight.sweep_armed {
            self.armed.swept();
        }
        let mut closed = Vec::new();
        for retained in &mut self.retained {
            if !retained.close_recorded {
                closed.push(retained.application);
            }
            retained.closed = true;
            retained.close_recorded = true;
        }
        for generation in closed {
            self.record(GatewayEffect::ConnectionClosed { generation });
        }
        drain_clients(&mut self.retained);
        match flight.purpose {
            Purpose::Final => {
                trace.scenario("report", facts.render());
                self.report = Some(facts);
                self.observe("after-shutdown", trace).await
            }
            Purpose::Restart => {
                trace.scenario("restart", "shutdown finished");
                self.compose_successor(trace).await
            }
        }
    }

    /// Compose the owner again over the unchanged durable stores.
    async fn compose_successor(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        // Recorded before the successor is composed: the rows it publishes follow it.
        self.record(GatewayEffect::GatewayRestarted);
        // The gateway identity is volatile: the clean stop cleared it, and the node's SVID
        // issuance supplies a fresh one for the restarted owner.
        self.ports.identity =
            fresh_identity(&self.ports.clock, self.ports.entropy_seed).map_err(violation)?;
        let (handle, routes, status) = compose(&self.ports).await.map_err(violation)?;
        self.routes = routes;
        self.status = status;
        self.handle = Some(handle);
        self.ledger.restarted();
        self.observe("owner-restarted", trace).await
    }

    /// The shutdown the plan began has finished and its report passed.
    const fn shut_down(&self) -> bool {
        self.report.is_some()
    }
}

/// Close the client ends: the owner's side of each connection is gone, so a read sees the end.
fn drain_clients(retained: &mut Vec<Retained>) {
    for connection in retained.drain(..) {
        let mut client = connection.client;
        let _ = client.set_nonblocking(true);
        let mut sink = [0_u8; 16];
        let _ = client.read(&mut sink);
    }
}

impl<R: ScenarioRows> TimelineWorld for GatewayWorld<R> {
    type Row = R;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;
    const SPEC: SpecCoverage = SpecCoverage::Covered(GatewayEffect::BINDING);

    fn op(row: &R) -> &'static str {
        row.op()
    }

    fn fault_class(row: &R) -> Option<FaultClass> {
        row.op().starts_with("fault-").then_some(FaultClass::GatewayFault)
    }

    /// `gateway-fault` clears through `SimConnectHold::release`; its other forms are one-shots
    /// that clear when they act.
    async fn heal(&mut self, remaining: &[FaultClass], trace: &mut Trace) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::GatewayFault) {
            self.release_hold(trace);
        }
        self.close_step().await
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        for (step, owner_tick) in self.pacer.steps(delta) {
            // Rows published so far precede any close this tick makes due.
            self.drain_published();
            self.ports.clock.tick(step);
            trace.advance(step);
            self.now_ns = self.now_ns.saturating_add(nanos(step));
            Self::settle_hops().await;
            self.record_due_closes();
            if owner_tick {
                self.owner_tick(trace).await?;
            }
        }
        self.close_step().await
    }

    async fn apply(&mut self, row: &R, trace: &mut Trace) -> Result<(), Violation> {
        row.apply(self, trace).await?;
        self.close_step().await
    }

    fn spec_trace(&self, _rows: &[R]) -> Result<SpecRun, NotValidated> {
        self.gateway_run()
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        let sighting = self.sight().await?;
        self.check(&sighting)
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        if self.shutdown.is_some() {
            return Err(violation("a shutdown has not finished".to_owned()));
        }
        let sighting = self.sight().await?;
        let open = self.open_retained();
        let facts =
            Facts { ledger: &self.ledger, open_retained: &open, shutdown_in_progress: false };
        if !self.shut_down() {
            return Err(violation("the plan's shutdown has not begun or finished".to_owned()));
        }
        check_settled(&sighting, &facts).map_err(violation)?;
        if self.live_counts() != (Some(0), Some(0)) {
            return Err(violation(format!(
                "the connect path holds intents or receipts: {:?}",
                self.live_counts()
            )));
        }
        let live_legs = self.ports.relay.live_leg_count();
        if live_legs > 0 {
            return Err(violation(format!("{live_legs} relay leg(s) are still open")));
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        let counts = self.live_counts();
        let status = match self.sight().await {
            Ok(sighting) => render_sighting(&sighting, counts),
            Err(violation) => format!("unreadable: {}", violation.cause),
        };
        match &self.report {
            Some(report) => format!("{status} report: {}", report.render()),
            None => status,
        }
    }
}

impl<R: ScenarioRows> GatewayWorld<R> {
    fn release_hold(&mut self, trace: &mut Trace) {
        if let Ok(frontend) = frontend_for(self.ports.addresses) {
            self.ports.hold.release(frontend);
        }
        if std::mem::take(&mut self.ledger.hold_open) {
            trace.scenario("fault", "connect probe released");
        }
    }

    /// The `restart-owner` row: begin the shutdown the successor is composed after.
    async fn restart_owner(&mut self) -> Result<(), Violation> {
        self.begin_shutdown(RESTART_GRACE, Purpose::Restart)?;
        Self::settle_hops().await;
        Ok(())
    }

    /// The `begin-shutdown` row: begin the final shutdown.
    async fn final_shutdown(&mut self, grace_ms: u64) -> Result<(), Violation> {
        self.recording = false;
        self.begin_shutdown(Duration::from_millis(grace_ms), Purpose::Final)?;
        Self::settle_hops().await;
        Ok(())
    }

    async fn hold_connect_probe(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let frontend = frontend_for(self.ports.addresses).map_err(violation)?;
        self.ports.hold.hold(frontend);
        self.ledger.hold_open = true;
        trace.scenario("fault", "connect probe held");
        self.observe("fault-gateway-connect-hold", trace).await
    }

    async fn release_connect_probe(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.release_hold(trace);
        self.observe("fault-gateway-connect-release", trace).await
    }

    /// The `fault-gateway-connect-failure` row: the next call of `operation` fails with `error`.
    fn fail_connect(&mut self, operation: &str, error: &str) -> Result<(), Violation> {
        let operation = parse_operation(operation)
            .ok_or_else(|| violation(format!("unknown connect operation `{operation}`")))?;
        let error = parse_connect_error(error)
            .ok_or_else(|| violation(format!("unknown connect error `{error}`")))?;
        self.ports.connect.fail_next(operation, error);
        self.armed.connect(operation);
        Ok(())
    }

    /// The `fault-gateway-public-arm-failure` row.
    fn fail_public_arm(&mut self) {
        self.ports.relay.fail_next_public_arm(KtlsArmError::KernelConnection);
        self.armed.public_arm = true;
    }

    /// The `fault-gateway-upstream-arm-failure` row.
    fn fail_upstream_arm(&mut self) {
        self.ports.relay.fail_next_upstream_arm(KtlsArmError::KernelConnection);
        self.armed.upstream_arm = true;
    }

    /// The `heal` row: the fault phase ends and the status is read.
    async fn end_fault_phase(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.observe("heal", trace).await
    }

    /// Program the Service's frontend with one backend of `workload` at the endpoint the Route's
    /// frozen frontend names, and make the Sim peer present that workload's identity.
    async fn program_service_holder(&self, workload: &str) -> Result<(), Violation> {
        let id = WorkloadId::new(workload)
            .map_err(|error| violation(format!("workload ID `{workload}`: {error}")))?;
        let identity = SpiffeId::for_workload(&id);
        let addresses = self.ports.addresses;
        let frontend = frontend_for(addresses).map_err(violation)?;
        self.ports
            .dataplane
            .update_service(
                frontend,
                vec![Backend {
                    workload_identity: identity.clone(),
                    addr: std::net::SocketAddr::from((addresses.vip, SERVICE_PORT)),
                    weight: 1,
                    healthy: true,
                }],
            )
            .await
            .map_err(|error| violation(format!("program the Service holder: {error}")))?;
        *self.ports.presented_peer.lock() = identity.clone();
        if let Some(client) = self.ports.client.lock().as_ref() {
            client.set_peer(identity);
        }
        Ok(())
    }

    /// The `hand-address-to-other-workload` row.
    async fn hand_address_to_other(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.program_service_holder("docs-site").await?;
        if self.other_workload_since_legs.is_none() {
            self.other_workload_since_legs = Some(self.upstream_legs());
        }
        trace.scenario("address", "held by another workload");
        self.observe("hand-address-to-other-workload", trace).await
    }

    /// The `withdraw-then-program-endpoint` row. The world learns the `BackendId` the Service
    /// selects, as a receipt hands it to the gateway, withdraws the Service and programs the same
    /// endpoint again for the workload that held it. The id it learned has left every committed
    /// generation, so a read of it must not resolve an identity unless a committed generation
    /// still names it. The read goes to the dataplane's association table beneath the connect
    /// port, so no fault armed for a retained connection is consumed by the observation.
    async fn reprogram_endpoint(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let addresses = self.ports.addresses;
        let frontend = frontend_for(addresses).map_err(violation)?;
        let learned = self
            .ports
            .dataplane
            .selected_backend_for(addresses.vip, SERVICE_PORT, Proto::Tcp)
            .ok_or_else(|| {
                violation("the Service names no backend to learn an id from".to_owned())
            })?;
        self.ports
            .dataplane
            .update_service(frontend, Vec::new())
            .await
            .map_err(|error| violation(format!("withdraw the Service: {error}")))?;
        self.check_departed_read(learned, "after the withdraw")?;
        let holder = if self.other_workload_since_legs.is_some() { "docs-site" } else { "api" };
        self.program_service_holder(holder).await?;
        self.check_departed_read(learned, "after the endpoint was programmed again")?;
        let addresses = self.ports.addresses;
        if self.ports.dataplane.selected_backend_for(addresses.vip, SERVICE_PORT, Proto::Tcp)
            == Some(learned)
        {
            return Err(violation(
                "the endpoint programmed again was given the departed backend id".to_owned(),
            ));
        }
        trace.scenario("endpoint", "withdrawn and programmed again");
        self.observe("withdraw-then-program-endpoint", trace).await
    }

    /// An `Ok(identity)` read of `learned` implies a committed generation names that id.
    fn check_departed_read(&self, learned: BackendId, when: &str) -> Result<(), Violation> {
        let addresses = self.ports.addresses;
        let named =
            self.ports.dataplane.selected_backend_for(addresses.vip, SERVICE_PORT, Proto::Tcp)
                == Some(learned);
        if self.ports.dataplane.applied_identity(learned).is_some() && !named {
            return Err(violation(format!(
                "a backend id no committed generation names resolved an identity {when}"
            )));
        }
        Ok(())
    }

    /// The `return-address-to-route-service` row.
    async fn return_address(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.program_service_holder("api").await?;
        self.other_workload_since_legs = None;
        trace.scenario("address", "held by the Route's Service");
        self.observe("return-address-to-route-service", trace).await
    }
}

/// `gateway-application-generation-lifecycle-is-safe` on the timeline driver.
pub(crate) struct GatewayLifecycleScenario;

impl TimelineScenario for GatewayLifecycleScenario {
    type Plan = GatewayPlan<GatewayLifecycleRow>;
    type World = GatewayWorld<GatewayLifecycleRow>;

    fn plan(seed: RootSeed) -> GatewayPlan<GatewayLifecycleRow> {
        plan_lifecycle(seed)
    }

    async fn execute(plan: &GatewayPlan<GatewayLifecycleRow>) -> Execution {
        let name = Kind::Lifecycle.invariant().as_canonical();
        run_world(name, GatewayWorld::build(plan, Kind::Lifecycle), &plan.row).await
    }
}

/// `gateway-application-shutdown-converges` on the timeline driver.
pub(crate) struct GatewayShutdownScenario;

impl TimelineScenario for GatewayShutdownScenario {
    type Plan = GatewayPlan<GatewayShutdownRow>;
    type World = GatewayWorld<GatewayShutdownRow>;

    fn plan(seed: RootSeed) -> GatewayPlan<GatewayShutdownRow> {
        plan_shutdown(seed)
    }

    async fn execute(plan: &GatewayPlan<GatewayShutdownRow>) -> Execution {
        let name = Kind::Shutdown.invariant().as_canonical();
        run_world(name, GatewayWorld::build(plan, Kind::Shutdown), &plan.row).await
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "tests fail by panicking on a violated precondition")]
mod tests {
    use super::*;

    fn sighting() -> Sighting {
        Sighting {
            listener_bound: true,
            staged: None,
            current: None,
            draining: Vec::new(),
            staged_is_current: false,
            unavailable: None,
            connect: "Ready".to_owned(),
        }
    }

    fn ledger_with(latest: u32, ever_current: &[u32], never: &[u32]) -> Ledger {
        Ledger {
            latest: Some(latest),
            ever_current: ever_current.iter().copied().collect(),
            never_promotable: never.iter().copied().collect(),
            ..Ledger::default()
        }
    }

    fn check(sighting: &Sighting, ledger: &Ledger, open: &[u32]) -> Result<(), String> {
        check_sighting(
            sighting,
            &Facts { ledger, open_retained: open, shutdown_in_progress: false },
        )
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_staged_generation_equal_to_current_is_refused() {
        let mut read = sighting();
        read.staged_is_current = true;
        assert!(check(&read, &Ledger::default(), &[]).is_err());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_generation_superseded_before_it_was_current_never_becomes_current() {
        let mut read = sighting();
        read.current = Some(1);
        let ledger = ledger_with(2, &[], &[1]);
        assert!(check(&read, &ledger, &[]).is_err());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_promotion_while_the_probe_is_held_is_refused() {
        let mut read = sighting();
        read.current = Some(2);
        let mut ledger = ledger_with(2, &[], &[]);
        ledger.hold_open = true;
        assert!(check(&read, &ledger, &[]).is_err());
        ledger.hold_open = false;
        assert!(check(&read, &ledger, &[]).is_ok());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_retained_connection_keeps_its_generation_present() {
        let mut read = sighting();
        read.current = Some(2);
        let mut ledger = ledger_with(2, &[1, 2], &[]);
        ledger.prev_current = Some(2);
        assert!(check(&read, &ledger, &[1]).is_err());
        read.draining = vec![1];
        assert!(check(&read, &ledger, &[1]).is_ok());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_shutdown_forces_a_connection_only_when_one_outlived_the_drain() {
        let facts = ShutdownFacts {
            forced_connections: 1,
            task_failures: 0,
            cleanup_failures: 0,
            application_errors: 0,
            identity_empty: true,
            residual_connect: false,
        };
        assert!(check_shutdown_report(&facts, 1_000, &[900]).is_err());
        assert!(check_shutdown_report(&facts, 1_000, &[1_001]).is_ok());
    }

    // -----------------------------------------------------------------------------------------
    // The gateway's spec derivation (feature-delta "Gateway derivation: `GatewayRows`"): the
    // derivation is the numbering authority, driven here through `SpecRun::derive` over
    // hand-built `SpecStep<GatewayEffect>` sequences. Oracle: the derived steps (`SpecRun::steps`)
    // or the `NotValidated` reason. Tier 1. `CONTRACT_SHAPE`: pure-function.
    // -----------------------------------------------------------------------------------------

    use crate::spec::{ActionCall, ActionDerivation, Arg, DerivedStep, NotValidated, SpecEffect};
    use crate::{SpecRun, SpecStep};

    /// A status row as the owner reports it.
    fn read(staged: Option<u64>, current: Option<u64>, draining: &[u64]) -> ApplicationStatusRead {
        ApplicationStatusRead { staged, current, draining: draining.to_vec() }
    }

    /// The empty status: nothing staged, current or draining.
    fn empty() -> ApplicationStatusRead {
        read(None, None, &[])
    }

    /// An accepted status row the owner published.
    fn published(staged: Option<u64>, current: Option<u64>, draining: &[u64]) -> GatewayEffect {
        GatewayEffect::StatusPublished(read(staged, current, draining))
    }

    /// One scenario step: the effects observed and the status read at its end.
    fn at_end(
        effects: Vec<GatewayEffect>,
        state: ApplicationStatusRead,
    ) -> SpecStep<GatewayEffect> {
        SpecStep { effects, state }
    }

    /// The `n`th owner generation id a test stages (`900 + n`); the owner's ids are opaque.
    const fn id(n: u64) -> u64 {
        900 + n
    }

    fn derive(steps: Vec<SpecStep<GatewayEffect>>) -> Result<SpecRun, NotValidated> {
        SpecRun::derive(steps)
    }

    fn derived(steps: Vec<SpecStep<GatewayEffect>>) -> Vec<DerivedStep> {
        derive(steps).expect("the steps derive").steps().to_vec()
    }

    /// A gateway action call: the gateway draws on no fault budget.
    fn call(name: &'static str, args: Vec<Arg>) -> ActionCall {
        ActionCall { name, args, budget: false }
    }

    /// The projection's arguments for these gids: current and draining.
    fn gids(current: &[u64], draining: &[u64]) -> Vec<Arg> {
        vec![Arg::Set(current.to_vec()), Arg::Set(draining.to_vec())]
    }

    /// A derived step's `expect` with each set ascending: the order a set is carried in is not
    /// the contract (a set renders ascending).
    fn normalised(step: &DerivedStep) -> Option<Vec<Arg>> {
        step.expect.as_ref().map(|args| {
            args.iter()
                .map(|arg| match arg {
                    Arg::Set(members) => {
                        let mut ascending = members.clone();
                        ascending.sort_unstable();
                        Arg::Set(ascending)
                    }
                    other => other.clone(),
                })
                .collect()
        })
    }

    /// The action calls of each derived step.
    fn actions(steps: &[DerivedStep]) -> Vec<Vec<ActionCall>> {
        steps.iter().map(|step| step.actions.clone()).collect()
    }

    /// The `n` generations a test stages in order, each superseding the last: `n` stages.
    fn stages(n: u64) -> Vec<SpecStep<GatewayEffect>> {
        (1..=n)
            .map(|k| at_end(vec![published(Some(id(k)), None, &[])], read(Some(id(k)), None, &[])))
            .collect()
    }

    /// A trace that stages `id(1)`, promotes it and holds a retained connection on it: the
    /// generation is gid 1 and current.
    fn one_current_generation() -> Vec<SpecStep<GatewayEffect>> {
        vec![
            at_end(
                vec![GatewayEffect::RouteDeclared, published(Some(id(1)), None, &[])],
                read(Some(id(1)), None, &[]),
            ),
            at_end(vec![published(None, Some(id(1)), &[])], read(None, Some(id(1)), &[])),
            at_end(vec![GatewayEffect::ConnectionOpened], read(None, Some(id(1)), &[])),
        ]
    }

    /// Asserts the outcome is `NotValidated` with exactly this reason: each unclassifiable shape
    /// has its own pinned reason, so two arms with their reasons swapped fail.
    fn assert_not_validated(outcome: &Result<SpecRun, NotValidated>, reason: &'static str) {
        match outcome {
            Err(got) => assert_eq!(got, &NotValidated(reason)),
            Ok(_) => panic!("an unclassifiable shape must be not validated, got {outcome:?}"),
        }
    }

    /// Contract: the gateway binds `gateway_application`'s `app_trace`: owner module, trace
    /// module, start action, projection and the generation bound `MAXG` = 4; no ordinal and no
    /// fault budget; the derivation's projection takes two arguments (current and draining).
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_gateway_vocabulary_binds_the_application_spec_trace_and_reads_its_generation_bound() {
        let binding = GatewayEffect::BINDING;

        crate::spec::tests::assert_binding_names_trace_file(
            binding.file,
            "public-ingress-gateway",
            "app_trace",
            "GatewayEffect::BINDING",
        );
        assert_eq!(binding.owner, "gateway_application");
        assert_eq!(binding.trace, "app_trace");
        assert_eq!(binding.start, "start_trace");
        assert_eq!(binding.projection, "app_projects");
        assert_eq!(binding.bound("MAXG"), Some(4));
        assert_eq!(binding.ordinal, None);
        assert_eq!(binding.budget, None);
        assert_eq!(
            <<GatewayEffect as SpecEffect>::Derivation as ActionDerivation<GatewayEffect>>::PROJECTION_ARITY,
            2
        );
    }

    /// Row: scenario start is `init`, which is the binding's start action: the derived steps
    /// hold no `init` call, and the first step's actions are the first effect's.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_run_begins_at_the_start_action_so_no_derived_step_performs_init() {
        let steps = derived(vec![at_end(vec![GatewayEffect::RouteDeclared], empty())]);

        assert_eq!(GatewayEffect::BINDING.start, "start_trace");
        assert!(
            steps.iter().flat_map(|step| &step.actions).all(|call| call.name != "init"),
            "init is the start action, never a derived call; got {steps:?}"
        );
        assert_eq!(actions(&steps), vec![vec![call("route_declare", vec![])]]);
    }

    /// Row: `RouteDeclared` is `route_declare`.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_declared_route_is_route_declare() {
        let steps = derived(vec![at_end(vec![GatewayEffect::RouteDeclared], empty())]);

        assert_eq!(actions(&steps), vec![vec![call("route_declare", vec![])]]);
        assert_eq!(normalised(&steps[0]), Some(gids(&[], &[])));
    }

    /// Row: `RouteWithdrawn` is `route_withdraw`.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_withdrawn_route_is_route_withdraw() {
        let steps = derived(vec![
            at_end(vec![GatewayEffect::RouteDeclared], empty()),
            at_end(vec![GatewayEffect::RouteWithdrawn], empty()),
        ]);

        assert_eq!(actions(&steps)[1], vec![call("route_withdraw", vec![])]);
    }

    /// Row: a row whose `staged` goes from `None` to `Some(x)` is `stage`, the first token; the
    /// staged generation is not compared, so the expectation is empty current and draining sets.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_staged_generation_appearing_is_stage() {
        let steps = derived(vec![at_end(
            vec![GatewayEffect::RouteDeclared, published(Some(id(1)), None, &[])],
            read(Some(id(1)), None, &[]),
        )]);

        assert_eq!(
            actions(&steps),
            vec![vec![call("route_declare", vec![]), call("stage", vec![])]]
        );
        assert_eq!(normalised(&steps[0]), Some(gids(&[], &[])));
    }

    /// Row: a staged id that clears and is now `current` is `probe_result(k, true)` with the
    /// token `k` of its stage, and the projected state is that gid as current.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_staged_generation_that_becomes_current_is_a_true_probe_result() {
        let mut trace = one_current_generation();
        trace.truncate(2);

        let steps = derived(trace);

        assert_eq!(
            actions(&steps)[1],
            vec![call("probe_result", vec![Arg::Int(1), Arg::Bool(true)])]
        );
        assert_eq!(normalised(&steps[1]), Some(gids(&[1], &[])));
    }

    /// Row: a staged id that clears, is not promoted and has seen no `RouteWithdrawn` since its
    /// stage is `probe_result(k, false)`: the failure is read from the rows, no effect says it.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_staged_generation_that_clears_unpromoted_is_a_false_probe_result() {
        let steps = derived(vec![
            at_end(
                vec![GatewayEffect::RouteDeclared, published(Some(id(1)), None, &[])],
                read(Some(id(1)), None, &[]),
            ),
            at_end(vec![published(None, None, &[])], empty()),
        ]);

        assert_eq!(
            actions(&steps)[1],
            vec![call("probe_result", vec![Arg::Int(1), Arg::Bool(false)])]
        );
        assert_eq!(normalised(&steps[1]), Some(gids(&[], &[])));
    }

    /// Row: a rejected promotion lands as the same false `probe_result`: the candidate clears
    /// while the earlier current generation stays current, so it was not promoted; the token is
    /// the candidate's own (2), not the current generation's.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_rejected_promotion_is_a_false_probe_result_for_the_candidates_own_token() {
        let mut trace = one_current_generation();
        trace.push(at_end(
            vec![published(Some(id(2)), Some(id(1)), &[])],
            read(Some(id(2)), Some(id(1)), &[]),
        ));
        trace.push(at_end(vec![published(None, Some(id(1)), &[])], read(None, Some(id(1)), &[])));

        let steps = derived(trace);

        assert_eq!(actions(&steps)[3], vec![call("stage", vec![])]);
        assert_eq!(
            actions(&steps)[4],
            vec![call("probe_result", vec![Arg::Int(2), Arg::Bool(false)])]
        );
        assert_eq!(normalised(&steps[4]), Some(gids(&[1], &[])));
    }

    /// Row: a staged id that clears in the row that follows `RouteWithdrawn` is part of
    /// `route_withdraw` and has no result of its own.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_staged_generation_cleared_with_its_withdrawn_route_has_no_probe_result() {
        let steps = derived(vec![
            at_end(
                vec![GatewayEffect::RouteDeclared, published(Some(id(1)), None, &[])],
                read(Some(id(1)), None, &[]),
            ),
            at_end(vec![GatewayEffect::RouteWithdrawn, published(None, None, &[])], empty()),
        ]);

        assert_eq!(actions(&steps)[1], vec![call("route_withdraw", vec![])]);
        assert_eq!(normalised(&steps[1]), Some(gids(&[], &[])));
    }

    /// Row: the row a withdraw publishes may follow in a later step than the step that recorded
    /// `RouteWithdrawn`; the clear is still part of `route_withdraw`, with no result.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_row_a_withdraw_publishes_in_a_later_step_still_has_no_probe_result() {
        let steps = derived(vec![
            at_end(
                vec![GatewayEffect::RouteDeclared, published(Some(id(1)), None, &[])],
                read(Some(id(1)), None, &[]),
            ),
            at_end(vec![GatewayEffect::RouteWithdrawn], read(Some(id(1)), None, &[])),
            at_end(vec![published(None, None, &[])], empty()),
        ]);

        assert_eq!(actions(&steps)[1], vec![call("route_withdraw", vec![])]);
        assert_eq!(actions(&steps)[2], Vec::<ActionCall>::new());
    }

    /// Row: `Some(x)` to `Some(y)` is `stage` for `y` with no result for `x` (supersession), and
    /// the numbering continues: `y`'s promotion is token 2.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_superseded_staged_generation_has_no_result_and_the_numbering_continues() {
        let mut trace = stages(2);
        trace.push(at_end(vec![published(None, Some(id(2)), &[])], read(None, Some(id(2)), &[])));

        let steps = derived(trace);

        assert_eq!(actions(&steps)[0], vec![call("stage", vec![])]);
        assert_eq!(actions(&steps)[1], vec![call("stage", vec![])]);
        assert_eq!(
            actions(&steps)[2],
            vec![call("probe_result", vec![Arg::Int(2), Arg::Bool(true)])]
        );
        assert_eq!(normalised(&steps[2]), Some(gids(&[2], &[])));
    }

    /// Row: a draining id the next row no longer lists is `retire(gid)`; the projection maps the
    /// current and draining ids to their gids.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_draining_generation_absent_from_the_next_row_is_retired_by_its_gid() {
        let mut trace = one_current_generation();
        trace.push(at_end(
            vec![published(Some(id(2)), Some(id(1)), &[])],
            read(Some(id(2)), Some(id(1)), &[]),
        ));
        trace.push(at_end(
            vec![published(None, Some(id(2)), &[id(1)])],
            read(None, Some(id(2)), &[id(1)]),
        ));
        trace.push(at_end(vec![published(None, Some(id(2)), &[])], read(None, Some(id(2)), &[])));

        let steps = derived(trace);

        assert_eq!(normalised(&steps[4]), Some(gids(&[2], &[1])));
        assert_eq!(actions(&steps)[5], vec![call("retire", vec![Arg::Int(1)])]);
        assert_eq!(normalised(&steps[5]), Some(gids(&[2], &[])));
    }

    /// Row: the projection maps the owner's ids to their gids, whatever order the ids sort in:
    /// ids 50, 40 and 30 are staged in that order (gids 1, 2, 3), so the draining ids the owner
    /// lists ascending (40, 50) are the gids 2 and 1, and the current id 30 is gid 3.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_expectation_maps_current_and_draining_ids_to_their_gids_not_to_their_order() {
        let steps = derived(vec![
            at_end(vec![published(Some(50), None, &[])], read(Some(50), None, &[])),
            at_end(vec![published(None, Some(50), &[])], read(None, Some(50), &[])),
            at_end(vec![published(Some(40), Some(50), &[])], read(Some(40), Some(50), &[])),
            at_end(vec![published(None, Some(40), &[50])], read(None, Some(40), &[50])),
            at_end(vec![published(Some(30), Some(40), &[50])], read(Some(30), Some(40), &[50])),
            at_end(vec![published(None, Some(30), &[40, 50])], read(None, Some(30), &[40, 50])),
        ]);

        assert_eq!(normalised(&steps[3]), Some(gids(&[2], &[1])));
        assert_eq!(normalised(&steps[5]), Some(gids(&[3], &[1, 2])));
    }

    /// Row: `ConnectionOpened` is `open_connection`.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn an_opened_connection_is_open_connection() {
        let steps = derived(one_current_generation());

        assert_eq!(actions(&steps)[2], vec![call("open_connection", vec![])]);
    }

    /// Row: `ConnectionClosed { generation }` is `close_connection(gid of generation)`.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_closed_connection_is_close_connection_for_the_gid_of_its_generation() {
        let mut trace = one_current_generation();
        trace.push(at_end(
            vec![GatewayEffect::ConnectionClosed { generation: id(1) }],
            read(None, Some(id(1)), &[]),
        ));

        let steps = derived(trace);

        assert_eq!(actions(&steps)[3], vec![call("close_connection", vec![Arg::Int(1)])]);
    }

    /// A trace of a retained connection on the current generation, then an owner restart in one
    /// step: the old owner publishes its demotion and its empty row, the forced close is
    /// recorded, and the successor is composed.
    fn restart_step() -> SpecStep<GatewayEffect> {
        at_end(
            vec![
                GatewayEffect::GatewayShutdownBegan,
                published(None, None, &[id(1)]),
                GatewayEffect::ConnectionClosed { generation: id(1) },
                published(None, None, &[]),
                GatewayEffect::GatewayRestarted,
            ],
            empty(),
        )
    }

    /// Restart window: every `StatusPublished` and `ConnectionClosed` inside the window is
    /// absorbed (no `retire`, no `close_connection`), and `restart_owner` is emitted at
    /// `GatewayRestarted`; the step holding `GatewayRestarted` is compared, against empty sets.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_restart_absorbs_the_rows_and_closes_inside_its_window_and_emits_restart_owner() {
        let mut trace = one_current_generation();
        trace.push(restart_step());

        let steps = derived(trace);

        assert_eq!(actions(&steps)[3], vec![call("restart_owner", vec![])]);
        assert_eq!(normalised(&steps[3]), Some(gids(&[], &[])));
    }

    /// Restart window: a step that ends inside the window carries `expect` `None` (the owner is
    /// mid-shutdown); the step that holds `GatewayRestarted` is compared. The actions are emitted
    /// at the restart, not before.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_step_ending_inside_the_restart_window_is_not_compared_and_the_closing_step_is() {
        let mut trace = one_current_generation();
        trace.push(at_end(
            vec![GatewayEffect::GatewayShutdownBegan, published(None, None, &[id(1)])],
            read(None, None, &[id(1)]),
        ));
        trace.push(at_end(
            vec![
                GatewayEffect::ConnectionClosed { generation: id(1) },
                published(None, None, &[]),
                GatewayEffect::GatewayRestarted,
            ],
            empty(),
        ));

        let steps = derived(trace);

        assert_eq!(steps[3].expect, None, "a step ending inside the window is not compared");
        assert_eq!(actions(&steps)[3], Vec::<ActionCall>::new());
        assert_eq!(actions(&steps)[4], vec![call("restart_owner", vec![])]);
        assert_eq!(normalised(&steps[4]), Some(gids(&[], &[])));
    }

    /// Restart window: a window that holds no row is valid when the status last seen is already
    /// empty (the previous row is the one consulted).
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_restart_window_holding_no_row_closes_on_the_previous_empty_status() {
        let steps = derived(vec![
            at_end(vec![GatewayEffect::RouteDeclared], empty()),
            at_end(
                vec![GatewayEffect::GatewayShutdownBegan, GatewayEffect::GatewayRestarted],
                empty(),
            ),
        ]);

        assert_eq!(actions(&steps)[1], vec![call("restart_owner", vec![])]);
    }

    /// Restart window: the id-to-gid map clears while the token counter and `next_gid` continue,
    /// so the same owner id staged after the restart is a new gid (2), is promoted with token 2,
    /// and is the gid a later `close_connection` names.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_same_owner_id_staged_after_a_restart_gets_a_new_gid() {
        let mut trace = one_current_generation();
        trace.push(restart_step());
        trace.push(at_end(vec![published(Some(id(1)), None, &[])], read(Some(id(1)), None, &[])));
        trace.push(at_end(vec![published(None, Some(id(1)), &[])], read(None, Some(id(1)), &[])));
        trace.push(at_end(
            vec![GatewayEffect::ConnectionClosed { generation: id(1) }],
            read(None, Some(id(1)), &[]),
        ));

        let steps = derived(trace);

        assert_eq!(
            actions(&steps)[4],
            vec![call("stage", vec![])],
            "the successor's first row is an ordinary stage from the empty status"
        );
        assert_eq!(
            actions(&steps)[5],
            vec![call("probe_result", vec![Arg::Int(2), Arg::Bool(true)])]
        );
        assert_eq!(normalised(&steps[5]), Some(gids(&[2], &[])));
        assert_eq!(actions(&steps)[6], vec![call("close_connection", vec![Arg::Int(2)])]);
    }

    /// Unclassifiable: the owner stages a generation id it already staged within one owner
    /// lifetime (no restart between). The acceptance of the same id after a restart is
    /// `the_same_owner_id_staged_after_a_restart_gets_a_new_gid`.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn an_owner_generation_id_staged_twice_within_one_owner_lifetime_is_not_validated() {
        let trace = vec![
            at_end(vec![published(Some(id(1)), None, &[])], read(Some(id(1)), None, &[])),
            at_end(vec![published(None, Some(id(1)), &[])], read(None, Some(id(1)), &[])),
            at_end(
                vec![published(Some(id(1)), Some(id(1)), &[])],
                read(Some(id(1)), Some(id(1)), &[]),
            ),
        ];

        assert_not_validated(&derive(trace), "the owner staged a generation id it already staged");
    }

    /// Row: a row with the same `staged`, `current` and `draining` as the previous status (the
    /// successor's first row after a withdraw, a change of `unavailable` only) maps to nothing.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_row_with_the_same_status_as_the_previous_one_maps_to_nothing() {
        let mut trace = one_current_generation();
        trace.push(at_end(vec![published(None, Some(id(1)), &[])], read(None, Some(id(1)), &[])));

        let steps = derived(trace);

        assert_eq!(actions(&steps)[3], Vec::<ActionCall>::new());
        assert_eq!(normalised(&steps[3]), Some(gids(&[1], &[])));
    }

    /// A trace with a restart-window shape that is not classifiable: `inside` effects sit
    /// between `GatewayShutdownBegan` and the empty row that closes it.
    fn window_holding(inside: Vec<GatewayEffect>) -> Vec<SpecStep<GatewayEffect>> {
        let mut effects = vec![GatewayEffect::GatewayShutdownBegan];
        effects.extend(inside);
        effects.push(published(None, None, &[]));
        effects.push(GatewayEffect::GatewayRestarted);
        let mut trace = one_current_generation();
        trace.push(at_end(effects, empty()));
        trace
    }

    /// Unclassifiable: a `ConnectionOpened` inside the restart window.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_connection_opened_inside_the_restart_window_is_not_validated() {
        let outcome = derive(window_holding(vec![GatewayEffect::ConnectionOpened]));

        assert_not_validated(&outcome, "a connection opened inside an owner-restart window");
    }

    /// Unclassifiable: a `RouteDeclared` inside the restart window.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_route_declared_inside_the_restart_window_is_not_validated() {
        let outcome = derive(window_holding(vec![GatewayEffect::RouteDeclared]));

        assert_not_validated(&outcome, "a Route was declared inside an owner-restart window");
    }

    /// Unclassifiable: a `RouteWithdrawn` inside the restart window.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_route_withdrawn_inside_the_restart_window_is_not_validated() {
        let outcome = derive(window_holding(vec![GatewayEffect::RouteWithdrawn]));

        assert_not_validated(&outcome, "a Route was withdrawn inside an owner-restart window");
    }

    /// Unclassifiable: a second `GatewayShutdownBegan` inside an open window.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_second_shutdown_beginning_inside_the_restart_window_is_not_validated() {
        let outcome = derive(window_holding(vec![GatewayEffect::GatewayShutdownBegan]));

        assert_not_validated(&outcome, "a second shutdown began inside an owner-restart window");
    }

    /// Unclassifiable: a `GatewayRestarted` with no open window.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_restart_with_no_open_window_is_not_validated() {
        let mut trace = one_current_generation();
        trace.push(at_end(vec![GatewayEffect::GatewayRestarted], read(None, Some(id(1)), &[])));

        let outcome = derive(trace);

        assert_not_validated(&outcome, "the owner restarted with no owner-restart window open");
    }

    /// Unclassifiable: the status last seen in the window is not empty when it closes (the
    /// postcondition of the owner's shutdown).
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_restart_window_closing_on_a_status_that_is_not_empty_is_not_validated() {
        let mut trace = one_current_generation();
        trace.push(at_end(
            vec![
                GatewayEffect::GatewayShutdownBegan,
                published(None, None, &[id(1)]),
                GatewayEffect::GatewayRestarted,
            ],
            empty(),
        ));

        let outcome = derive(trace);

        assert_not_validated(
            &outcome,
            "the status at the end of an owner-restart window is not empty",
        );
    }

    /// Unclassifiable: a window that holds no row closes against the previous status, which is
    /// not empty here.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_restart_window_with_no_row_after_a_non_empty_status_is_not_validated() {
        let mut trace = one_current_generation();
        trace.push(at_end(
            vec![GatewayEffect::GatewayShutdownBegan, GatewayEffect::GatewayRestarted],
            empty(),
        ));

        let outcome = derive(trace);

        assert_not_validated(
            &outcome,
            "the status at the end of an owner-restart window is not empty",
        );
    }

    /// Unclassifiable: a Current generation id that was never staged.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_current_generation_that_was_never_staged_is_not_validated() {
        let outcome = derive(vec![at_end(
            vec![GatewayEffect::RouteDeclared, published(None, Some(id(1)), &[])],
            read(None, Some(id(1)), &[]),
        )]);

        assert_not_validated(
            &outcome,
            "a generation the owner reports as current, draining or closed was never staged",
        );
    }

    /// Unclassifiable: more stages than `MAXG`, read from the binding. `MAXG` stages derive; one
    /// more is not validated.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn more_stages_than_the_specs_generation_bound_are_not_validated() {
        let max = GatewayEffect::BINDING.bound("MAXG").expect("the binding reads MAXG");

        assert!(derive(stages(max)).is_ok(), "{max} stages are within the bound");
        assert_not_validated(
            &derive(stages(max + 1)),
            "more stages than the spec's generation bound (MAXG)",
        );
    }

    /// The token counter and `next_gid` continue across a restart, so the bound counts stages
    /// before and after it: `MAXG` stages split by a restart derive, one more is not validated.
    ///
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_generation_bound_counts_the_stages_on_both_sides_of_a_restart() {
        let max = GatewayEffect::BINDING.bound("MAXG").expect("the binding reads MAXG");
        let split = |total: u64| {
            let mut trace = stages(2);
            trace.push(at_end(
                vec![
                    GatewayEffect::GatewayShutdownBegan,
                    published(None, None, &[]),
                    GatewayEffect::GatewayRestarted,
                ],
                empty(),
            ));
            trace.extend((3..=total).map(|k| {
                at_end(vec![published(Some(id(k)), None, &[])], read(Some(id(k)), None, &[]))
            }));
            trace
        };

        assert!(derive(split(max)).is_ok(), "{max} stages across a restart are within the bound");
        assert_not_validated(
            &derive(split(max + 1)),
            "more stages than the spec's generation bound (MAXG)",
        );
    }
}
