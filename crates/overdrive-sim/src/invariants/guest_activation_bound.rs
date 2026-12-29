//! Seeded progress, no-spin and no-lost-wake evidence for the activation attempt.
//!
//! Feature `guest-network-activation-bound`, ADR-0380, contracts C-1, C-4 and
//! C-5; boundary scenarios "every activation attempt ends", "no spin" and "no
//! lost wake".
//!
//! The production action shim is driven through its own dispatch
//! (`dispatch_with_guest_network_provisioner_for_test`) over the sim guest
//! network owner (`SimSharedGuestNetworkOwner`, whose scripted `activate`
//! answers are the owner's state), the sim driver, the production pool and
//! EXEC gate wiring, and one shared `SimClock`. Each seed fixes a schedule:
//! which refusal the owner answers (the session is pending, or forwarding is
//! quiesced), whether and when before the deadline the owner's state turns
//! ready, and how many scheduler turns pass between steps. The seed is printed
//! in every failure message.
//!
//! The three properties, each checked from outside the owner through its
//! public observations (the recorded `activate` answers, the allocation's
//! status row and the driver's EXEC releases), with no test seam:
//!
//! - every attempt ends (`assert_eventually`): once the deadline's time has
//!   passed the dispatch has returned, with the allocation Failed at the
//!   guest-network activation stage;
//! - no spin (`assert_always`): the owner's `activate` calls do not grow with
//!   scheduler turns while its state is unchanged; a script that never wakes the
//!   shim's wait is asked exactly once;
//! - no lost wake (`assert_always`): an owner state that became ready before
//!   the deadline, with no higher-precedence end, never ends as a deadline
//!   failure.
//!
//! The module is gated behind `integration-tests`, like its siblings that
//! compose the control plane.

#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::print_stderr,
    clippy::panic,
    clippy::future_not_send,
    reason = "seeded scenarios assert their own preconditions and print their seed; the attempt is polled in place on a current-thread runtime"
)]

#[cfg(all(test, feature = "integration-tests"))]
mod tests {
    use std::collections::BTreeMap;
    use std::future::Future;
    use std::net::Ipv4Addr;
    use std::num::NonZeroU16;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::task::Poll;
    use std::time::{Duration, Instant};

    use overdrive_control_plane::action_shim::dispatch_with_guest_network_provisioner_for_test;
    use overdrive_control_plane::guest_network::{
        ForwardingActivation, GuestAddressPool, SharedGuestNetworkOwner,
    };
    use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
    use overdrive_core::UnixInstant;
    use overdrive_core::aggregate::WorkloadKind;
    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use overdrive_core::guest_network::GuestNetworkExecWiring;
    use overdrive_core::guest_transport::{GUEST_NODE_GATEWAY, GUEST_NODE_PREFIX};
    use overdrive_core::id::{AllocationId, NodeId, SpiffeId, WorkloadId};
    use overdrive_core::reconcilers::{Action, TickContext};
    use overdrive_core::traits::driver::{
        AllocationSpec, Driver, DriverPayload, DriverType, Resources, VmPayload,
    };
    use overdrive_core::traits::intent_store::IntentStore;
    use overdrive_core::traits::observation_store::{AllocState, ObservationStore};
    use overdrive_core::transition_reason::TransitionReason;
    use overdrive_store_local::LocalIntentStore;
    use tempfile::TempDir;

    use crate::adapters::ca::SimCa;
    use crate::adapters::clock::SimClock;
    use crate::adapters::dataplane::SimDataplane;
    use crate::adapters::driver::SimDriver;
    use crate::adapters::entropy::SimEntropy;
    use crate::adapters::guest_network::SimSharedGuestNetworkOwner;
    use crate::adapters::observation_store::SimObservationStore;

    /// The deadline the design pins (`VM_BOOT_DEADLINE`, contract C-4).
    const ACTIVATION_DEADLINE: Duration = Duration::from_secs(30);
    const SEEDS: u64 = 24;
    const TURNS: usize = 1_000;

    /// SplitMix64.
    const fn next(seed: &mut u64) -> u64 {
        *seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    struct World {
        state: overdrive_control_plane::AppState,
        clock: Arc<SimClock>,
        owner: Arc<SimSharedGuestNetworkOwner>,
        _driver: Arc<SimDriver>,
        _wiring: GuestNetworkExecWiring,
        _tmp: TempDir,
    }

    fn node() -> NodeId {
        NodeId::new("act-bound-node").expect("node id")
    }

    impl World {
        async fn new() -> Self {
            let tmp = TempDir::new().expect("tempdir");
            let clock = Arc::new(SimClock::new());
            let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
                tmp.path(),
                std::sync::Arc::new(crate::adapters::entropy::SimEntropy::new(0)),
            )
            .expect("runtime");
            runtime
                .register(overdrive_control_plane::noop_heartbeat())
                .await
                .expect("register reconciler");
            let store_path = tmp.path().join("intent.redb");
            let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
            let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(node()));
            let driver = Arc::new(SimDriver::with_clock(DriverType::Vm, clock.clone()));
            let owner = Arc::new(SimSharedGuestNetworkOwner::default());
            owner.converge_shared().await.expect("the shared owner converges");
            let wiring = GuestNetworkExecWiring::new(clock.clone());
            assert!(wiring.supervisor().open_after_boot(), "the EXEC gate opens after boot");
            let worker = {
                use overdrive_core::traits::mtls_enforcement::{MtlsEnforcement, MtlsLimits};
                use overdrive_core::traits::mtls_resolve::{MtlsResolution, MtlsResolve};
                use overdrive_worker::mtls_intercept_port::MtlsIntercept;
                use overdrive_worker::mtls_intercept_worker::MtlsInterceptWorker;
                let enforcement: Arc<dyn MtlsEnforcement> =
                    Arc::new(crate::adapters::mtls_enforcement::SimMtlsEnforcement::new(
                        Arc::new(crate::adapters::SimIdentityRead::new(BTreeMap::new(), None)),
                        MtlsLimits::default(),
                        Arc::new(crate::adapters::guest_stream_dial::SimGuestStreamDial::new()),
                    ));
                let resolve: Arc<dyn MtlsResolve> = Arc::new(crate::adapters::SimMtlsResolve::new(
                    BTreeMap::new(),
                    MtlsResolution::NonMesh,
                ));
                let intercept: Arc<dyn MtlsIntercept> =
                    Arc::new(crate::adapters::SimMtlsIntercept::new());
                Arc::new(MtlsInterceptWorker::new(enforcement, resolve, clock.clone(), intercept))
            };
            worker.start_shared_owner().await.expect("the shared mTLS owner publishes");
            let allocator = overdrive_control_plane::test_default_allocator(
                Arc::clone(&store) as Arc<dyn IntentStore>
            );
            let pool = Arc::new(GuestAddressPool::new(
                GUEST_NODE_PREFIX,
                GUEST_NODE_GATEWAY,
                Arc::new(SimEntropy::new(0x0380)),
            ));
            let state = overdrive_control_plane::AppState::new(
                store,
                store_path,
                obs,
                Arc::new(runtime),
                Arc::clone(&driver) as Arc<dyn Driver>,
                clock.clone(),
                Arc::new(SimDataplane::new()),
                Arc::new(SimCa::new(Arc::new(SimEntropy::new(0x0380)))),
                Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
                node(),
                allocator,
                overdrive_control_plane::test_empty_listener_facts(),
                Ipv4Addr::LOCALHOST,
                worker,
                Arc::clone(&owner) as Arc<dyn SharedGuestNetworkOwner>,
                wiring.gate(),
                pool,
                false,
            );
            Self { state, clock, owner, _driver: driver, _wiring: wiring, _tmp: tmp }
        }

        fn start(name: &str) -> (AllocationId, Action) {
            let alloc = AllocationId::new(name).expect("allocation id");
            let spec = AllocationSpec {
                alloc: alloc.clone(),
                identity: SpiffeId::new("spiffe://overdrive.local/workload/act-bound")
                    .expect("SPIFFE ID"),
                driver: DriverPayload::Vm(VmPayload {
                    volume: None,
                    command: "/bin/true".to_owned(),
                    args: Vec::new(),
                    kernel: PathBuf::from("/act-bound/kernel"),
                    rootfs: PathBuf::from("/act-bound/rootfs.ext4"),
                    nested_virtualization: false,
                }),
                resources: Resources {
                    cpu: CpuQuantity::from_millis(100),
                    memory: ByteSize::new(64 * 1024 * 1024),
                },
                probe_descriptors: Vec::new(),
                transport: None,
                declared_listeners: vec![overdrive_core::aggregate::Listener {
                    protocol: overdrive_core::dataplane::Proto::Tcp,
                    port: NonZeroU16::new(8080).expect("non-zero port"),
                }],
            };
            let action = Action::StartAllocation {
                alloc_id: alloc.clone(),
                workload_id: WorkloadId::new("act-bound-service").expect("workload id"),
                node_id: node(),
                spec,
                kind: WorkloadKind::Service,
                ordinal: overdrive_core::id::AllocationOrdinal::first(),
            };
            (alloc, action)
        }

        fn dispatch(
            &self,
            action: Action,
        ) -> Pin<
            Box<
                dyn Future<Output = Result<(), overdrive_control_plane::action_shim::ShimError>>
                    + '_,
            >,
        > {
            Box::pin(async move {
                let now = Instant::now();
                let tick = TickContext {
                    now,
                    now_unix: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_200)),
                    tick: 1,
                    deadline: now + Duration::from_secs(1),
                    nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
                };
                dispatch_with_guest_network_provisioner_for_test(
                    vec![action],
                    &self.state,
                    &tick,
                    self.owner.as_ref(),
                )
                .await
            })
        }

        async fn row_state(
            &self,
            alloc: &AllocationId,
        ) -> Option<(AllocState, Option<TransitionReason>)> {
            self.state
                .obs
                .alloc_status_row(alloc)
                .await
                .expect("row readable")
                .map(|row| (row.state, row.reason))
        }
    }

    type Dispatch<'a> = Pin<
        Box<dyn Future<Output = Result<(), overdrive_control_plane::action_shim::ShimError>> + 'a>,
    >;

    /// Polls the dispatch for at most `turns` scheduler turns (the sim clock is
    /// the test's; the shim's store writes run on the blocking pool, so each
    /// turn gives that thread real time).
    async fn poll_for(
        dispatch: &mut Dispatch<'_>,
        turns: usize,
    ) -> Option<Result<(), overdrive_control_plane::action_shim::ShimError>> {
        for _ in 0..turns {
            if let Poll::Ready(result) =
                std::future::poll_fn(|cx| Poll::Ready(dispatch.as_mut().poll(cx))).await
            {
                return Some(result);
            }
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_micros(200));
        }
        None
    }

    /// The refusal the seed's owner answers.
    const fn refusal(seed: &mut u64) -> ForwardingActivation {
        if next(seed).is_multiple_of(2) {
            ForwardingActivation::ControlSessionPending
        } else {
            ForwardingActivation::QuiescenceLatched
        }
    }

    /// Every attempt ends: with the owner refusing for the whole wait, the
    /// attempt ends once the deadline's time has passed, and not before.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test(flavor = "current_thread")]
    async fn every_activation_attempt_ends_once_the_deadline_has_passed() {
        for seed0 in 0..SEEDS {
            let mut seed = seed0;
            let world = World::new().await;
            world.owner.script_standing_activation(Some(refusal(&mut seed)));
            let (alloc, action) = World::start(&format!("act-bound-ends-{seed0}"));
            let mut dispatch = world.dispatch(action);

            let early = Duration::from_millis(next(&mut seed) % 29_000);
            assert!(
                poll_for(&mut dispatch, usize::try_from(next(&mut seed) % 64).expect("small") + 8)
                    .await
                    .is_none(),
                "seed={seed0}: the attempt ended before any time passed"
            );
            // The attempt's deadline is fixed when it begins: drive it to the
            // owner's first refusal before any time passes.
            for _ in 0..TURNS {
                if !world.owner.activation_outcomes().is_empty() {
                    break;
                }
                assert!(poll_for(&mut dispatch, 1).await.is_none(), "seed={seed0}");
            }
            assert!(
                !world.owner.activation_outcomes().is_empty(),
                "seed={seed0}: the attempt never asked the owner"
            );
            world.clock.tick(early);
            assert!(
                poll_for(&mut dispatch, 64).await.is_none(),
                "seed={seed0}: the attempt ended at {early:?}, before the deadline"
            );
            world.clock.tick(ACTIVATION_DEADLINE.saturating_sub(early));
            let ended = poll_for(&mut dispatch, TURNS).await.unwrap_or_else(|| {
                panic!("seed={seed0}: the activation attempt was still running after its deadline")
            });
            assert!(ended.is_ok(), "seed={seed0}: {ended:?}");
            let (state, reason) = world.row_state(&alloc).await.expect("a row exists");
            assert_eq!(state, AllocState::Failed, "seed={seed0}");
            assert!(
                matches!(
                    reason,
                    Some(TransitionReason::WorkloadNetnsProvisionFailed { ref stage, .. })
                        if stage == "guest_network_activate"
                ),
                "seed={seed0}: {reason:?}"
            );
        }
    }

    /// No spin: while the owner's state does not change, the owner is asked once,
    /// however many scheduler turns pass. The scripted answer changes here swap one
    /// refusal for another without ever waking the shim's wait, so none of them is
    /// an owner state change the shim can observe: the true bound for this script
    /// is one ask.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test(flavor = "current_thread")]
    async fn owner_activate_calls_do_not_exceed_the_owner_state_changes_plus_one() {
        for seed0 in 0..SEEDS {
            let mut seed = seed0;
            let world = World::new().await;
            world.owner.script_standing_activation(Some(refusal(&mut seed)));
            let (_alloc, action) = World::start(&format!("act-bound-spin-{seed0}"));
            let mut dispatch = world.dispatch(action);
            for _ in 0..(next(&mut seed) % 5) {
                // a scripted answer change that stays refused and never wakes the wait
                assert!(poll_for(&mut dispatch, 64).await.is_none(), "seed={seed0}");
                world.owner.script_standing_activation(Some(refusal(&mut seed)));
            }
            assert!(poll_for(&mut dispatch, TURNS).await.is_none(), "seed={seed0}");
            let asked = world.owner.activation_outcomes().len();
            assert!(poll_for(&mut dispatch, TURNS).await.is_none(), "seed={seed0}");
            let asked_later = world.owner.activation_outcomes().len();
            assert_eq!(
                asked_later,
                asked,
                "seed={seed0}: the shim asked the owner {} more times with no owner state change",
                asked_later - asked
            );
            assert_eq!(
                asked, 1,
                "seed={seed0}: the owner was asked {asked} times; with no wake the true bound is one"
            );
        }
    }

    /// No lost wake: an owner state that turns ready before the deadline, at any
    /// instant of the seeded schedule, ends the attempt Activated, never as a
    /// deadline failure.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test(flavor = "current_thread")]
    async fn an_owner_state_ready_before_the_deadline_never_ends_as_a_deadline_failure() {
        for seed0 in 0..SEEDS {
            let mut seed = seed0;
            let world = World::new().await;
            world.owner.script_standing_activation(Some(refusal(&mut seed)));
            let (alloc, action) = World::start(&format!("act-bound-wake-{seed0}"));
            let mut dispatch = world.dispatch(action);
            let turns = usize::try_from(next(&mut seed) % 64).expect("small") + 8;
            assert!(poll_for(&mut dispatch, turns).await.is_none(), "seed={seed0}");
            let advance = Duration::from_millis(next(&mut seed) % 29_900);
            world.clock.tick(advance);
            assert!(poll_for(&mut dispatch, 32).await.is_none(), "seed={seed0}");

            world.owner.script_standing_activation(None);
            let ended = poll_for(&mut dispatch, TURNS).await.unwrap_or_else(|| {
                panic!("seed={seed0}: the owner became ready at {advance:?} and the attempt never ended")
            });
            assert!(ended.is_ok(), "seed={seed0}: {ended:?}");
            let (state, reason) = world.row_state(&alloc).await.expect("a row exists");
            assert_eq!(
                state,
                AllocState::Running,
                "seed={seed0}: ready at {advance:?} ended as {state:?} {reason:?}"
            );
        }
    }
}
