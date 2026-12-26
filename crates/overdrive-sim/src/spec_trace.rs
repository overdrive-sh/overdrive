//! Raw effects a scenario records for Quint trace validation (ADR-0401).
//!
//! The type tree of `docs/feature/dst-seed-exploration/feature-delta.md` § "Quint trace
//! validation" → "What the library records". The volume and gateway worlds record these from
//! effects observed at the owner and its driven ports and from the owners' pinned accessors; the
//! library names no Quint action and no spec path.

/// Some only when every row of the schedule has a spec action and every guard held at apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecTrace {
    /// `node_volume.qnt`.
    NodeVolume(Vec<VolumeStep>),
    /// `gateway_application.qnt`.
    GatewayApplication(Vec<GatewayStep>),
}

/// One scenario step: the effects observed while it ran, in observation order, and the state
/// read at its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeStep {
    /// Effects in observation order.
    pub effects: Vec<VolumeEffect>,
    /// `VolumeBacking::claim_state` read at the end of the step.
    pub claim: ClaimRead,
}

/// `VolumeBacking::claim_state`: `Err(NotFound)`, `Ok(Free)`, `Ok(Held)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimRead {
    /// `Err(NotFound)`.
    NotFound,
    /// `Ok(Free)`.
    Free,
    /// `Ok(Held)`.
    Held,
}

/// `alloc` is the scenario-local allocation ordinal, 1-based, in mint order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeEffect {
    /// The volume was declared.
    Declared,
    /// A `VmDriver::start` was spawned for the allocation.
    LaunchBegun {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// The create call recorded at `SimVolumeBacking`.
    EnsureCreated {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// The activate call recorded at `SimVolumeBacking`.
    EnsureActivated {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// The launch's own `claim_state` read.
    ClaimObserved {
        /// Allocation ordinal.
        alloc: u32,
        /// What the read found.
        claim: LaunchClaim,
    },
    /// `Vmm::create` result at the recording double.
    VmmCreateAccepted {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// `Vmm::create` refused.
    VmmCreateRefused {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// The guest signalled ready.
    GuestReady {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// `VmDriver::start` returned.
    StartReturned {
        /// Allocation ordinal.
        alloc: u32,
        /// The outcome.
        outcome: StartOutcome,
    },
    /// Recorded by the step that invoked `exit_process`/`kill`.
    VmmKilled {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// Recorded by the step that invoked `drain`; none when already Free or a VMM is alive.
    ClaimDrained,
    /// The restart's reclamation ended a VMM of an earlier allocation.
    OrphanReclaimed {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// One step: VMMs exited, pool rebooted, control plane restarted.
    NodeRebooted,
    /// The control plane restarted.
    ControlPlaneRestarted,
}

/// Holder liveness read at the recording `Vmm` double.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchClaim {
    /// No holder.
    Free,
    /// Held by a live process.
    HeldLive,
    /// Held by a dead process.
    HeldDead,
}

/// What `VmDriver::start` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartOutcome {
    /// Started.
    Ok,
    /// The volume is held.
    HeldVolume,
    /// The volume is unavailable.
    VolumeUnavailable,
    /// A volume command failed.
    CommandFailed,
    /// `VmDriver::start` returned `VmStartFailure::BootDeadlineExceeded`: the guest sent no READY
    /// within `VM_BOOT_DEADLINE`.
    BootDeadlineExceeded,
}

/// One gateway scenario step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayStep {
    /// Effects in observation order.
    pub effects: Vec<GatewayEffect>,
    /// `GatewayStatusReads::application_status()` read at the end of the step.
    pub status: ApplicationStatusRead,
}

/// `GatewayStatusReads::application_status()`, or the same fields of an accepted status row the
/// owner published, generation ids as the owner reports them, `draining` ascending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationStatusRead {
    /// The staged generation.
    pub staged: Option<u64>,
    /// The current generation.
    pub current: Option<u64>,
    /// Draining generations, ascending.
    pub draining: Vec<u64>,
}

/// Effects observed at the gateway owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayEffect {
    /// A Route was declared.
    RouteDeclared,
    /// A Route was withdrawn.
    RouteWithdrawn,
    /// An accepted `GatewayApplicationStatusRowV1` the owner published, seen through
    /// `ObservationStore::subscribe_all_events()`.
    StatusPublished(ApplicationStatusRead),
    /// A connection opened.
    ConnectionOpened,
    /// A connection closed.
    ConnectionClosed {
        /// The generation the connection was retained on.
        generation: u64,
    },
    /// The gateway restarted.
    GatewayRestarted,
}
