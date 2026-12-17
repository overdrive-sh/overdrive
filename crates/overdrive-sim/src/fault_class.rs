//! The closed vocabulary of fault classes the swarm draws from (ADR-0394, ADR-0395).
//!
//! SCAFFOLD: true — DISTILL for `dst-seed-exploration`. The public shape is the one pinned in
//! `docs/feature/dst-seed-exploration/feature-delta.md` § "Classes": `FaultClass`, one variant per
//! row of the class table in the table's order, `FaultClass::ALL` (the one enumeration) and
//! `FaultClass::as_str` (the kebab-case name). The variant names are DELIVER's (the design pins
//! the kebab-case names, not the identifiers); `as_str` panics until DELIVER fills it.

/// A fault class. Public at `overdrive_sim::FaultClass`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaultClass {
    GossipPartition,
    GossipLoss,
    GossipReorder,
    GossipStall,
    ObservationWriteFailure,
    ObservationReadFailure,
    ClockWallStepBack,
    DriverStopFailure,
    DriverStartRejection,
    DriverExit,
    VmmFault,
    JournalFsyncFailure,
    ViewStoreFsyncFailure,
    DataplaneUpdateFailure,
    VolumeBackingFault,
    VmHostFault,
    GatewayFault,
}

impl FaultClass {
    /// Every class, in declaration order (the design's class table order).
    pub const ALL: [Self; 17] = [
        Self::GossipPartition,
        Self::GossipLoss,
        Self::GossipReorder,
        Self::GossipStall,
        Self::ObservationWriteFailure,
        Self::ObservationReadFailure,
        Self::ClockWallStepBack,
        Self::DriverStopFailure,
        Self::DriverStartRejection,
        Self::DriverExit,
        Self::VmmFault,
        Self::JournalFsyncFailure,
        Self::ViewStoreFsyncFailure,
        Self::DataplaneUpdateFailure,
        Self::VolumeBackingFault,
        Self::VmHostFault,
        Self::GatewayFault,
    ];

    /// The kebab-case class name in the design's class table.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        let _ = self;
        panic!("RED scaffold: FaultClass::as_str is not implemented (ADR-0394)")
    }
}
