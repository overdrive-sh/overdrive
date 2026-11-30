//! Operator TCP tunnel — the frame wire contract (feature-delta C3).
//!
//! Stories: US-OTT-2 (byte-exact bulk transfer, half-close preserved) and
//! US-OTT-3 (the ending is named by a framed `END` cause, never inferred from
//! a transport symptom). Tier 1, default lane, in-process pure codec.
//!
//! Every scenario drives the codec only through its pinned surface
//! (`encode_frame`, `FrameDecoder::{new, push, next_frame}`). The codec is a
//! scaffold today, so every scenario that calls it is pending: it keeps its
//! full executable body and is marked `#[should_panic]` with the scaffold's
//! message, so it is proven RED on every run and flags its own marker for
//! removal the moment the codec exists.
//!
//! Sequencing rules of C3 (one `END`, `DATA` after `HALF_CLOSE`, `END` only
//! after both directions half-closed) are session invariants, not codec
//! errors; they are covered at the session boundary, not here.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use bytes::Bytes;
use overdrive_control_plane::tunnel::wire::{
    FrameDecoder, FrameError, TUNNEL_MAX_DATA, TUNNEL_UPGRADE_TOKEN, TunnelEnd, TunnelFrame,
    encode_frame,
};
use proptest::collection::vec;
use proptest::prelude::*;

use overdrive_testing::placement;

placement!(host_pure);

const ENDS: [TunnelEnd; 4] = [
    TunnelEnd::Completed,
    TunnelEnd::GuestReset,
    TunnelEnd::AllocationEnded,
    TunnelEnd::ServeShutdown,
];

/// Proptest settings for pending scenarios: few cases, no shrinking, and no
/// regression file written (the scaffold panics on the first case).
fn pending_cfg() -> ProptestConfig {
    ProptestConfig {
        cases: 8,
        max_shrink_iters: 0,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn frame_strategy() -> impl Strategy<Value = TunnelFrame> {
    prop_oneof![
        4 => vec(any::<u8>(), 1..=2_048).prop_map(|b| TunnelFrame::Data(Bytes::from(b))),
        1 => Just(TunnelFrame::HalfClose),
        1 => (0_usize..4).prop_map(|i| TunnelFrame::End(ENDS[i])),
    ]
}

fn encode_all(frames: &[TunnelFrame]) -> Vec<u8> {
    let mut wire = Vec::new();
    for frame in frames {
        encode_frame(frame, &mut wire).expect("an in-bounds frame encodes");
    }
    wire
}

/// Feeds `wire` to a fresh decoder in chunks of the given sizes (cycled),
/// draining every complete frame after each push.
fn decode_chunked(wire: &[u8], chunk_sizes: &[usize]) -> Result<Vec<TunnelFrame>, FrameError> {
    let mut decoder = FrameDecoder::new();
    let mut frames = Vec::new();
    let mut offset = 0;
    let mut turn = 0;
    while offset < wire.len() {
        let size = chunk_sizes[turn % chunk_sizes.len()].max(1);
        let end = (offset + size).min(wire.len());
        decoder.push(&wire[offset..end]);
        offset = end;
        turn += 1;
        while let Some(frame) = decoder.next_frame()? {
            frames.push(frame);
        }
    }
    Ok(frames)
}

/// The constants the CLI and the server must agree on.
///
/// Contract shape: pure-function.
#[test]
fn wire_constants_are_the_pinned_contract() {
    assert_eq!(TUNNEL_UPGRADE_TOKEN, "overdrive-tunnel/1");
    assert_eq!(TUNNEL_MAX_DATA, 65_536);
    assert_eq!(TunnelEnd::Completed.as_str(), "completed");
    assert_eq!(TunnelEnd::GuestReset.as_str(), "guest_reset");
    assert_eq!(TunnelEnd::AllocationEnded.as_str(), "allocation_ended");
    assert_eq!(TunnelEnd::ServeShutdown.as_str(), "serve_shutdown");
}

/// US-OTT-2 / C3 layout: `DATA` is kind `0x01`, a big-endian `u32` length,
/// then the payload; `HALF_CLOSE` is the single byte `0x02`; `END` is `0x03`
/// then the cause byte (`0x00` Completed, `0x01` GuestReset, `0x02`
/// AllocationEnded, `0x03` ServeShutdown). Pins the bytes, not a round trip.
///
/// Boundary scenario: none. Quint run: none. Tier 1.
/// Contract shape: pure-function.
#[test]
#[should_panic(expected = "RED scaffold")]
fn each_frame_kind_encodes_to_its_pinned_bytes() {
    let mut out = Vec::new();
    encode_frame(&TunnelFrame::Data(Bytes::from_static(b"abc")), &mut out).expect("data");
    assert_eq!(out, [0x01, 0, 0, 0, 3, b'a', b'b', b'c']);

    out.clear();
    encode_frame(&TunnelFrame::HalfClose, &mut out).expect("half close");
    assert_eq!(out, [0x02]);

    for (cause, end) in ENDS.into_iter().enumerate() {
        out.clear();
        encode_frame(&TunnelFrame::End(end), &mut out).expect("end");
        assert_eq!(out, [0x03, u8::try_from(cause).expect("cause fits a byte")]);
    }
}

/// US-OTT-2: `encode_frame` appends to `out` and never disturbs what is
/// already there (frames are written back to back on one connection).
///
/// Contract shape: bounded-change.
#[test]
#[should_panic(expected = "RED scaffold")]
fn encoding_appends_to_the_output_buffer() {
    let mut out = vec![0xEE, 0xEF];
    encode_frame(&TunnelFrame::HalfClose, &mut out).expect("half close");
    encode_frame(&TunnelFrame::End(TunnelEnd::Completed), &mut out).expect("end");
    assert_eq!(out, [0xEE, 0xEF, 0x02, 0x03, 0x00]);
}

/// US-OTT-2 edge: a `DATA` frame of exactly the bound encodes and decodes
/// (the bound is inclusive).
///
/// Contract shape: pure-function.
#[test]
#[should_panic(expected = "RED scaffold")]
fn a_data_frame_of_exactly_the_bound_round_trips() {
    let payload = Bytes::from(vec![0xAB_u8; TUNNEL_MAX_DATA]);
    let mut wire = Vec::new();
    encode_frame(&TunnelFrame::Data(payload.clone()), &mut wire).expect("the bound is inclusive");
    assert_eq!(wire.len(), 1 + 4 + TUNNEL_MAX_DATA);

    let mut decoder = FrameDecoder::new();
    decoder.push(&wire);
    assert_eq!(decoder.next_frame(), Ok(Some(TunnelFrame::Data(payload))));
    assert_eq!(decoder.next_frame(), Ok(None));
}

/// US-OTT-2 edge: a `DATA` frame one byte over the bound is refused by the
/// encoder, naming the offending length; nothing is appended.
///
/// Contract shape: pure-function.
#[test]
#[should_panic(expected = "RED scaffold")]
fn encoding_a_data_frame_over_the_bound_is_refused() {
    let mut out = Vec::new();
    let result =
        encode_frame(&TunnelFrame::Data(Bytes::from(vec![0_u8; TUNNEL_MAX_DATA + 1])), &mut out);
    assert_eq!(result, Err(FrameError::DataTooLarge { len: TUNNEL_MAX_DATA + 1 }));
    assert!(out.is_empty(), "a refused frame writes nothing");
}

/// US-OTT-2 edge: an empty `DATA` frame cannot be encoded (an empty read is
/// an EOF, which is `HALF_CLOSE`, never a zero-length `DATA`).
///
/// Contract shape: pure-function.
#[test]
#[should_panic(expected = "RED scaffold")]
fn encoding_an_empty_data_frame_is_refused() {
    let mut out = Vec::new();
    assert_eq!(
        encode_frame(&TunnelFrame::Data(Bytes::new()), &mut out),
        Err(FrameError::EmptyData)
    );
    assert!(out.is_empty());
}

/// US-OTT-2 edge: a decoder is a total function of its input. A peer's
/// `DATA` header announcing more than the bound is refused (the whole frame
/// is supplied, so a decoder that waits for the body is not mistaken for one
/// that never checks).
///
/// Contract shape: pure-function.
#[test]
#[should_panic(expected = "RED scaffold")]
fn decoding_a_data_frame_over_the_bound_is_refused() {
    let len = TUNNEL_MAX_DATA + 1;
    let mut wire = vec![0x01];
    wire.extend_from_slice(&u32::try_from(len).expect("fits").to_be_bytes());
    wire.extend(std::iter::repeat_n(0_u8, len));
    let mut decoder = FrameDecoder::new();
    decoder.push(&wire);
    assert_eq!(decoder.next_frame(), Err(FrameError::DataTooLarge { len }));
}

/// US-OTT-2 edge: a zero-length `DATA` header is refused on decode.
///
/// Contract shape: pure-function.
#[test]
#[should_panic(expected = "RED scaffold")]
fn decoding_an_empty_data_frame_is_refused() {
    let mut decoder = FrameDecoder::new();
    decoder.push(&[0x01, 0, 0, 0, 0]);
    assert_eq!(decoder.next_frame(), Err(FrameError::EmptyData));
}

/// US-OTT-3 edge: an unknown `END` cause byte is refused, naming the byte
/// (a client never maps an unknown cause to a known ending).
///
/// Contract shape: pure-function.
#[test]
#[should_panic(expected = "RED scaffold")]
fn decoding_an_end_with_an_unknown_cause_is_refused() {
    for cause in [0x04_u8, 0x7F, 0xFF] {
        let mut decoder = FrameDecoder::new();
        decoder.push(&[0x03, cause]);
        assert_eq!(decoder.next_frame(), Err(FrameError::UnknownEndCause { cause }));
    }
}

/// A frame with no body yet is "need more input", never an error: an `END`
/// whose cause byte has not arrived waits.
///
/// Contract shape: pure-function.
#[test]
#[should_panic(expected = "RED scaffold")]
fn a_truncated_end_waits_for_its_cause_byte() {
    let mut decoder = FrameDecoder::new();
    decoder.push(&[0x03]);
    assert_eq!(decoder.next_frame(), Ok(None));
    decoder.push(&[0x01]);
    assert_eq!(decoder.next_frame(), Ok(Some(TunnelFrame::End(TunnelEnd::GuestReset))));
}

proptest! {
    #![proptest_config(pending_cfg())]

    /// US-OTT-2 (byte-exact, any chunking): every frame sequence the encoder
    /// produces decodes to the identical sequence, whatever the sizes of the
    /// reads the decoder is fed with (one byte at a time included).
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn any_frame_sequence_round_trips_under_any_input_chunking(
        frames in vec(frame_strategy(), 0..12),
        chunks in vec(1_usize..300, 1..8),
    ) {
        let wire = encode_all(&frames);
        let decoded = decode_chunked(&wire, &chunks).expect("a valid stream decodes");
        prop_assert_eq!(decoded, frames);
    }

    /// US-OTT-2: the decoder withholds a frame until it is complete. Every
    /// strict prefix of one frame yields `Ok(None)`; the last byte releases
    /// the frame, and nothing else is left over.
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn a_frame_is_released_only_by_its_last_byte(frame in frame_strategy()) {
        let wire = encode_all(std::slice::from_ref(&frame));
        for cut in 0..wire.len() {
            let mut decoder = FrameDecoder::new();
            decoder.push(&wire[..cut]);
            prop_assert_eq!(decoder.next_frame(), Ok(None), "prefix of {} bytes", cut);
        }
        let mut decoder = FrameDecoder::new();
        decoder.push(&wire);
        prop_assert_eq!(decoder.next_frame(), Ok(Some(frame)));
        prop_assert_eq!(decoder.next_frame(), Ok(None));
    }

    /// US-OTT-3 edge: a kind byte the protocol does not define is refused,
    /// naming the byte.
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn an_undefined_frame_kind_is_refused(
        kind in prop_oneof![Just(0x00_u8), 4_u8..=255],
        tail in vec(any::<u8>(), 0..16),
    ) {
        let mut decoder = FrameDecoder::new();
        let mut wire = vec![kind];
        wire.extend_from_slice(&tail);
        decoder.push(&wire);
        prop_assert_eq!(decoder.next_frame(), Err(FrameError::UnknownKind { kind }));
    }

    /// US-OTT-3 edge: every defined cause byte decodes to its cause and every
    /// other byte is refused; the encoder's cause bytes are the decoder's.
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn an_end_cause_byte_is_defined_exactly_for_the_four_causes(cause in any::<u8>()) {
        let mut decoder = FrameDecoder::new();
        decoder.push(&[0x03, cause]);
        let outcome = decoder.next_frame();
        match cause {
            0x00 => prop_assert_eq!(outcome, Ok(Some(TunnelFrame::End(TunnelEnd::Completed)))),
            0x01 => prop_assert_eq!(outcome, Ok(Some(TunnelFrame::End(TunnelEnd::GuestReset)))),
            0x02 => {
                prop_assert_eq!(outcome, Ok(Some(TunnelFrame::End(TunnelEnd::AllocationEnded))));
            }
            0x03 => {
                prop_assert_eq!(outcome, Ok(Some(TunnelFrame::End(TunnelEnd::ServeShutdown))));
            }
            other => prop_assert_eq!(outcome, Err(FrameError::UnknownEndCause { cause: other })),
        }
    }

    /// US-OTT-2 edge: an over-bound payload is refused by the encoder for
    /// every length above the bound, and an in-bound one never is.
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn the_data_bound_is_exactly_the_pinned_maximum(len in 0_usize..(TUNNEL_MAX_DATA + 64)) {
        let mut out = Vec::new();
        let result = encode_frame(&TunnelFrame::Data(Bytes::from(vec![7_u8; len])), &mut out);
        match len {
            0 => prop_assert_eq!(result, Err(FrameError::EmptyData)),
            l if l > TUNNEL_MAX_DATA => prop_assert_eq!(result, Err(FrameError::DataTooLarge { len: l })),
            _ => prop_assert_eq!(result, Ok(())),
        }
    }
}
