//! The typed pieces of a faithful exit (feature `restart-history-across-replacement`, ADR-0441,
//! ADR-0444; feature-delta section 3.4c, D18): how the guest says its workload ended, which stop
//! signal it claims to have delivered, the host's own record of whether its stop reached the
//! execution, and the outcome of the host's OOM read.
//!
//! SCAFFOLD (restart-history-across-replacement): these are the additive plain-data types the
//! delta pins. `GuestSignal` is final (its accepted domain is a pinned wire contract). They are not
//! yet fields of `ExitEvent` nor members of `BeaconMessage::Exit`: those two in-place layout changes
//! are DELIVER's, and the pure functions over them (`classify_end`, `explains`, the wire line) are
//! authored as complete bodies under `pending_owner_api/` until then.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::traits::driver::OomFacts;

/// The largest signal number the pinned x86 appliance kernel delivers (`_NSIG`,
/// `arch/x86/include/asm/signal.h:11 @ v7.0`).
const SIGNAL_MAX: u8 = 64;

/// A signal number the guest reports: a validated `u8` in `1..=64`; `0` is no signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GuestSignal(u8);

/// Why text is not a [`GuestSignal`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GuestSignalError {
    /// The text is not a canonical unsigned decimal number. It carries no text: the text is
    /// guest-authored and never echoed (feature-delta section 3.7.7).
    #[error("guest signal is not an unsigned decimal number")]
    NotANumber,
    /// The number is `0` or above `_NSIG`.
    #[error("guest signal {0} is outside 1..=64")]
    OutOfRange(u64),
}

impl GuestSignal {
    /// The signal number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for GuestSignal {
    type Error = GuestSignalError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if (1..=SIGNAL_MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(GuestSignalError::OutOfRange(u64::from(value)))
        }
    }
}

impl fmt::Display for GuestSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for GuestSignal {
    type Err = GuestSignalError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return Err(GuestSignalError::NotANumber);
        }
        let number: u64 = text.parse().map_err(|_| GuestSignalError::NotANumber)?;
        let byte = u8::try_from(number).map_err(|_| GuestSignalError::OutOfRange(number))?;
        Self::try_from(byte)
    }
}

impl Serialize for GuestSignal {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for GuestSignal {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let byte = u8::deserialize(deserializer)?;
        Self::try_from(byte).map_err(serde::de::Error::custom)
    }
}

/// How the guest agent says the direct child ended (from the typed wait status).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestEnd {
    /// The child exited with this code (`0..=255`).
    Exited {
        /// The exit code.
        code: u8,
    },
    /// The child was terminated by this signal.
    Signaled {
        /// The terminating signal.
        signal: GuestSignal,
    },
}

/// The stop signal the guest agent claims it delivered before it reaped the direct child.
#[allow(
    clippy::enum_variant_names,
    reason = "the delta pins the variant names NotDelivered, TermDelivered and KillDelivered"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopDelivery {
    /// No stop signal (`none`).
    NotDelivered,
    /// SIGTERM after a host `SHUTDOWN` (`term`).
    TermDelivered,
    /// The grace-deadline SIGKILL as well (`kill`).
    KillDelivered,
}

/// The host's record of its `SHUTDOWN` write (monotone in the driver's per-execution entry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownMark {
    /// `Driver::stop` never ran for the execution.
    NotAttempted,
    /// `Driver::stop` recorded the attempt before its write.
    Attempted,
    /// The `SHUTDOWN` write returned an error.
    Failed,
}

/// The host's own fact that gates the guest's claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostStop {
    /// The `SHUTDOWN` mark sampled when the watcher read the `EXIT` line.
    pub shutdown: ShutdownMark,
    /// Whether the host had sent its terminate signal.
    pub terminate_sent: bool,
}

/// What the exit event says the guest reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReport {
    /// A valid report; `stop` is the guest's claim.
    GuestReported {
        /// The guest's claim.
        stop: StopDelivery,
    },
    /// No valid report: `kind` carries the VMM's own end.
    VmmOnly,
}

/// Why the host's OOM read is unreadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OomReadFailure {
    /// The scope was already removed.
    ScopeGone,
    /// Permission denied.
    Denied,
    /// The file did not parse.
    Malformed,
    /// The read exceeded its bound.
    TimedOut,
    /// Any other I/O failure.
    Io,
}

/// The typed outcome of the host's OOM read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OomObservation {
    /// The host made no read (a guest-reported exit).
    NotRead,
    /// A read that returned a zero count.
    Clear,
    /// A positive count.
    Killed(OomFacts),
    /// The read failed; never read as `Clear`.
    Unreadable {
        /// The distinct failure.
        failure: OomReadFailure,
    },
}
