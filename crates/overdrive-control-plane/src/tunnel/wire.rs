//! Frame wire contract (C3): the pure codec shared by the server and the CLI.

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
    const fn cause_byte(self) -> u8 {
        match self {
            Self::Completed => 0x00,
            Self::GuestReset => 0x01,
            Self::AllocationEnded => 0x02,
            Self::ServeShutdown => 0x03,
        }
    }

    const fn from_cause_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::Completed),
            0x01 => Some(Self::GuestReset),
            0x02 => Some(Self::AllocationEnded),
            0x03 => Some(Self::ServeShutdown),
            _ => None,
        }
    }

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

const KIND_DATA: u8 = 0x01;
const KIND_HALF_CLOSE: u8 = 0x02;
const KIND_END: u8 = 0x03;
const DATA_HEADER_LEN: usize = 1 + 4;
const END_FRAME_LEN: usize = 2;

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
///
/// A refused frame (empty or over-bound `DATA`) appends nothing.
pub fn encode_frame(frame: &TunnelFrame, out: &mut Vec<u8>) -> Result<(), FrameError> {
    match frame {
        TunnelFrame::Data(payload) => {
            if payload.is_empty() {
                return Err(FrameError::EmptyData);
            }
            if payload.len() > TUNNEL_MAX_DATA {
                return Err(FrameError::DataTooLarge { len: payload.len() });
            }
            let len = u32::try_from(payload.len())
                .unwrap_or_else(|_| unreachable!("TUNNEL_MAX_DATA fits a u32"));
            out.reserve(DATA_HEADER_LEN + payload.len());
            out.push(KIND_DATA);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(payload);
        }
        TunnelFrame::HalfClose => out.push(KIND_HALF_CLOSE),
        TunnelFrame::End(end) => {
            out.reserve(END_FRAME_LEN);
            out.push(KIND_END);
            out.push(end.cause_byte());
        }
    }
    Ok(())
}

/// Incremental frame decoder: byte-exact for any input chunking.
///
/// A frame is released only once its last byte has been pushed. A refusal is
/// raised as soon as the bytes that prove it have arrived, before any body is
/// awaited, so the buffer never grows past one in-bound frame.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
}

impl FrameDecoder {
    /// A decoder with no buffered input.
    pub fn new() -> Self {
        Self { buffer: Vec::new() }
    }

    /// Buffers `input`.
    pub fn push(&mut self, input: &[u8]) {
        self.buffer.extend_from_slice(input);
    }

    /// The next complete frame; `Ok(None)` when more input is needed.
    pub fn next_frame(&mut self) -> Result<Option<TunnelFrame>, FrameError> {
        let Some(kind) = self.buffer.first().copied() else {
            return Ok(None);
        };
        match kind {
            KIND_DATA => self.next_data_frame(),
            KIND_HALF_CLOSE => {
                self.buffer.drain(..1);
                Ok(Some(TunnelFrame::HalfClose))
            }
            KIND_END => self.next_end_frame(),
            kind => Err(FrameError::UnknownKind { kind }),
        }
    }

    fn next_data_frame(&mut self) -> Result<Option<TunnelFrame>, FrameError> {
        let Some(header) = self.buffer.get(1..DATA_HEADER_LEN) else {
            return Ok(None);
        };
        let announced = u32::from_be_bytes(
            header.try_into().unwrap_or_else(|_| unreachable!("the header slice is 4 bytes")),
        );
        let len = usize::try_from(announced).unwrap_or(usize::MAX);
        if len == 0 {
            return Err(FrameError::EmptyData);
        }
        if len > TUNNEL_MAX_DATA {
            return Err(FrameError::DataTooLarge { len });
        }
        let frame_len = DATA_HEADER_LEN + len;
        if self.buffer.len() < frame_len {
            return Ok(None);
        }
        let payload = Bytes::copy_from_slice(&self.buffer[DATA_HEADER_LEN..frame_len]);
        self.buffer.drain(..frame_len);
        Ok(Some(TunnelFrame::Data(payload)))
    }

    fn next_end_frame(&mut self) -> Result<Option<TunnelFrame>, FrameError> {
        let Some(cause) = self.buffer.get(1).copied() else {
            return Ok(None);
        };
        let end = TunnelEnd::from_cause_byte(cause).ok_or(FrameError::UnknownEndCause { cause })?;
        self.buffer.drain(..END_FRAME_LEN);
        Ok(Some(TunnelFrame::End(end)))
    }
}
