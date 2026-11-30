//! Frame wire contract (C3): the pure codec shared by the server and the CLI.
// SCAFFOLD: true
#![allow(
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::needless_pass_by_ref_mut,
    clippy::unused_self,
    clippy::doc_markdown
)]

use bytes::Bytes;

/// The `Upgrade` token the tunnel route speaks.
pub const TUNNEL_UPGRADE_TOKEN: &str = "overdrive-tunnel/1";

/// The largest `DATA` frame payload.
pub const TUNNEL_MAX_DATA: usize = 65_536;

/// One frame of the tunnel protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelFrame {
    /// Tunnel payload bytes (1..=`TUNNEL_MAX_DATA`).
    Data(Bytes),
    /// The sender's direction has ended cleanly.
    HalfClose,
    /// The session's terminal frame (server to client only).
    End(TunnelEnd),
}

/// Why a session ended, as the server reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelEnd {
    /// Both directions half-closed.
    Completed,
    /// The guest reset the connection.
    GuestReset,
    /// The allocation ended (stopped, replaced, or its guest network paused).
    AllocationEnded,
    /// `overdrive serve` is shutting down.
    ServeShutdown,
}

impl TunnelEnd {
    /// The cause's canonical label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::GuestReset => "guest_reset",
            Self::AllocationEnded => "allocation_ended",
            Self::ServeShutdown => "serve_shutdown",
        }
    }
}

/// A frame the codec refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    /// A `DATA` frame larger than the bound.
    #[error("data frame of {len} bytes exceeds the {TUNNEL_MAX_DATA}-byte bound")]
    DataTooLarge {
        /// The offending length.
        len: usize,
    },
    /// A `DATA` frame with no payload.
    #[error("empty data frame")]
    EmptyData,
    /// A frame kind byte the protocol does not define.
    #[error("unknown frame kind {kind:#04x}")]
    UnknownKind {
        /// The kind byte.
        kind: u8,
    },
    /// An `END` cause byte the protocol does not define.
    #[error("unknown end cause {cause:#04x}")]
    UnknownEndCause {
        /// The cause byte.
        cause: u8,
    },
}

/// Appends the encoding of `frame` to `out`.
pub fn encode_frame(_frame: &TunnelFrame, _out: &mut Vec<u8>) -> Result<(), FrameError> {
    panic!("RED scaffold: tunnel frame encoding is not implemented")
}

/// Incremental frame decoder: byte-exact for any input chunking.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    _private: (),
}

impl FrameDecoder {
    /// A decoder with no buffered input.
    pub fn new() -> Self {
        Self { _private: () }
    }

    /// Buffers `input`.
    pub fn push(&mut self, _input: &[u8]) {
        panic!("RED scaffold: tunnel frame decoder push is not implemented")
    }

    /// The next complete frame; `Ok(None)` when more input is needed.
    pub fn next_frame(&mut self) -> Result<Option<TunnelFrame>, FrameError> {
        panic!("RED scaffold: tunnel frame decoding is not implemented")
    }
}
