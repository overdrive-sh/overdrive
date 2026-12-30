//! The AF_PACKET wire-capture decoder of the mesh-egress conformance, with the oracle that
//! reassembles a peer wire from captured frames.
//!
//! It is test support with no production owner: every type here is defined in this file only.
//! Everything is a pure function over captured frames; the live AF_PACKET capture that fed it
//! has no consumer in the conformance suite and was not carried over. The `#[cfg(test)]` module
//! holds the decoder's own tests, which run on the host (`overdrive_test_default!(host_pure)`
//! in `lib.rs`).
//!
//! CONTRACT_SHAPE (decoder): pure-function.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::missing_const_for_fn,
    clippy::too_many_lines,
    clippy::unwrap_used,
    clippy::missing_panics_doc,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    reason = "capture decoder fixtures fail fast; names are kernel and protocol tokens"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddrV4};

pub const SERVICE_PORT: u16 = 18_951;
pub const REQUEST: &[u8] =
    b"GTI_REQUEST_guest_plaintext_dial_by_name_must_be_encrypted_on_peer_wire_0201";
pub const RESPONSE: &[u8] =
    b"GTI_RESPONSE_peer_authored_distinct_reply_returns_to_guest_byte_exact_0201";
pub const REQUEST2: &[u8] =
    b"GTI_REQUEST2_post_establishment_must_use_the_same_ktls_splice_owner_0201";
pub const RESPONSE2: &[u8] =
    b"GTI_RESPONSE2_same_owner_returns_post_establishment_reply_byte_exact_0201";

pub const IPV4_HEADER_LEN: usize = 20;
pub const ETH_P_IP: u16 = 0x0800;
pub const TP_STATUS_CSUMNOTREADY: u32 = 1 << 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FlowTuple {
    source: SocketAddrV4,
    destination: SocketAddrV4,
}

pub struct ParsedTcpSegment<'a> {
    tuple: FlowTuple,
    sequence: u32,
    flags: u8,
    payload: &'a [u8],
}

impl FlowTuple {
    #[must_use]
    pub fn reverse(self) -> Self {
        Self { source: self.destination, destination: self.source }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WireScan {
    plaintext_hits_on_exact_peer_tuple: u64,
    plaintext_hits_on_other_same_port_streams: u64,
    pub same_port_streams_observed: usize,
    plaintext_markers_by_tuple: BTreeMap<FlowTuple, u64>,
    plaintext_markers_by_interface_tuple: BTreeMap<(u32, FlowTuple), u64>,
    interfaces_by_tuple: BTreeMap<FlowTuple, BTreeSet<u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KtlsSocketEvidence {
    tuple: FlowTuple,
    inode: u64,
    fds: BTreeSet<i32>,
    record: String,
}

#[derive(Debug)]
pub struct CapturedFrame {
    pub ifindex: u32,
    protocol: u16,
    packet_type: u8,
    wire_len: usize,
    pub truncated: bool,
    pub control_truncated: bool,
    aux: Option<PacketAuxData>,
    pub bytes: Vec<u8>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PacketAuxData {
    status: u32,
    len: u32,
    snaplen: u32,
    mac: u16,
    net: u16,
    vlan_tci: u16,
    vlan_tpid: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PacketStatistics {
    packets: u32,
    pub drops: u32,
}

pub fn capture_statistics_are_lossless(statistics: PacketStatistics) -> Result<(), String> {
    if statistics.drops == 0 {
        Ok(())
    } else {
        Err(format!("AF_PACKET reported {} dropped packets", statistics.drops))
    }
}

pub fn scan_frames(
    frames: &[CapturedFrame],
    peer_port: u16,
    exact_tuple: Option<FlowTuple>,
) -> WireScan {
    #[derive(Default)]
    struct DirectionCapture {
        syn_sequence: Option<u32>,
        pieces: Vec<(u32, bool, Vec<u8>, u8)>,
    }

    let mut captures: BTreeMap<(u32, FlowTuple), DirectionCapture> = BTreeMap::new();
    for frame in frames {
        let Some(segment) =
            parse_tcp_segment(frame, false).unwrap_or_else(|error| {
                panic!("peer-wire capture contains a truncated/malformed/ambiguous L3 frame: {error}; frame={frame:?}")
            })
        else {
            continue;
        };
        if segment.tuple.source.port() != peer_port && segment.tuple.destination.port() != peer_port
        {
            continue;
        }
        let packet_type_bit = match frame.packet_type {
            libc::PACKET_HOST => 0b01,
            libc::PACKET_OUTGOING => 0b10,
            libc::PACKET_OTHERHOST => 0b100,
            other => panic!(
                "same-port stream has an unclassified AF_PACKET packet_type={other}; frame={frame:?}"
            ),
        };
        let capture = captures.entry((frame.ifindex, segment.tuple)).or_default();
        let syn = segment.flags & 0x02 != 0;
        if syn {
            match capture.syn_sequence {
                Some(sequence) => assert_eq!(
                    sequence, segment.sequence,
                    "one directional peer stream cannot carry competing SYN sequence anchors"
                ),
                None => capture.syn_sequence = Some(segment.sequence),
            }
        }
        capture.pieces.push((segment.sequence, syn, segment.payload.to_vec(), packet_type_bit));
    }

    let mut streams = BTreeMap::new();
    for ((ifindex, tuple), capture) in captures {
        let Some(syn_sequence) = capture.syn_sequence else {
            if capture.pieces.iter().all(|(_, _, payload, _)| payload.is_empty()) {
                // A bare RST/ACK (typically the kernel rejecting a
                // readiness probe) has no application byte stream to scan.
                continue;
            }
            panic!(
                "peer stream {tuple:?} has payload observations without a captured SYN; pieces={:?}",
                capture.pieces
            );
        };
        let first_payload_sequence = syn_sequence.wrapping_add(1);
        let mut bytes_by_offset = BTreeMap::<u32, u8>::new();
        let mut logical_copies = BTreeMap::<(u32, bool, Vec<u8>), u8>::new();
        for (sequence, syn, payload, packet_type_bit) in capture.pieces {
            let logical = (sequence, syn, payload.clone());
            *logical_copies.entry(logical).or_default() |= packet_type_bit;
            if payload.is_empty() {
                continue;
            }
            let payload_sequence = sequence.wrapping_add(u32::from(syn));
            let start = payload_sequence.wrapping_sub(first_payload_sequence);
            assert!(
                start < (1_u32 << 31),
                "peer stream {tuple:?} has ambiguous TCP sequence ordering around wrap: syn={syn_sequence} payload={payload_sequence}"
            );
            for (index, byte) in payload.into_iter().enumerate() {
                let index = u32::try_from(index).expect("one captured TCP payload fits u32");
                let offset = start.checked_add(index).unwrap_or_else(|| {
                    panic!("peer stream {tuple:?} sequence space overflows its half-window")
                });
                assert!(
                    offset < (1_u32 << 31),
                    "peer stream {tuple:?} exceeds the unambiguous TCP sequence half-window"
                );
                if let Some(previous) = bytes_by_offset.insert(offset, byte) {
                    assert_eq!(
                        previous, byte,
                        "peer stream {tuple:?} has conflicting retransmitted/shared-bridge-copy bytes at offset {offset}"
                    );
                }
            }
        }
        assert!(
            logical_copies.values().all(|copy_types| *copy_types & !0b111 == 0),
            "peer stream {tuple:?} retained an unclassified AF_PACKET copy"
        );
        let mut stream = Vec::with_capacity(bytes_by_offset.len());
        for (expected, (observed, byte)) in (0_u32..).zip(bytes_by_offset) {
            assert_eq!(
                observed, expected,
                "peer stream {tuple:?} has a capture/reassembly gap before TCP offset {observed}"
            );
            stream.push(byte);
        }
        streams.insert((ifindex, tuple), stream);
    }

    let mut scan = WireScan { same_port_streams_observed: streams.len(), ..WireScan::default() };
    scan.plaintext_markers_by_interface_tuple =
        streams.iter().map(|(key, bytes)| (*key, plaintext_marker_hits(bytes))).collect();
    for ((ifindex, tuple), hits) in &scan.plaintext_markers_by_interface_tuple {
        *scan.plaintext_markers_by_tuple.entry(*tuple).or_default() += hits;
        scan.interfaces_by_tuple.entry(*tuple).or_default().insert(*ifindex);
    }
    if let Some(tuple) = exact_tuple {
        let reverse = tuple.reverse();
        for ((_, observed), bytes) in &streams {
            let plaintext_hits = plaintext_marker_hits(bytes);
            if *observed == tuple || *observed == reverse {
                // Confidentiality is scoped to the exact production kTLS
                // socket and its reverse. It remains independent of positive
                // TLS parsing so malformed cleartext cannot hide there.
                scan.plaintext_hits_on_exact_peer_tuple += plaintext_hits;
            } else {
                // Same-port guest-local streams are intentionally plaintext.
                // Retain them as a diagnostic complement, never as peer wire.
                scan.plaintext_hits_on_other_same_port_streams += plaintext_hits;
            }
        }
    } else {
        scan.plaintext_hits_on_other_same_port_streams =
            streams.values().map(|bytes| plaintext_marker_hits(bytes)).sum();
    }
    scan
}

pub fn correlate_ktls_candidates(
    frames: &[CapturedFrame],
    peer_port: u16,
    loopback_ifindex: u32,
    candidates: &[KtlsSocketEvidence],
) -> (WireScan, Result<KtlsSocketEvidence, String>) {
    let mut matches = candidates
        .iter()
        .filter(|candidate| {
            record_has_bidirectional_tls13_ktls(&candidate.record)
                && candidate.inode != 0
                && candidate.fds.len() == 1
        })
        .map(|candidate| (scan_frames(frames, peer_port, Some(candidate.tuple)), candidate.clone()))
        .filter(|(scan, candidate)| {
            let expected = BTreeSet::from([loopback_ifindex]);
            scan.interfaces_by_tuple.get(&candidate.tuple) == Some(&expected)
                && scan.interfaces_by_tuple.get(&candidate.tuple.reverse()) == Some(&expected)
        })
        .collect::<Vec<_>>();
    match matches.len() {
        1 => {
            let (scan, candidate) = matches.pop().expect("one exact candidate");
            (scan, Ok(candidate))
        }
        0 => (
            scan_frames(frames, peer_port, None),
            Err(format!(
                "no eligible kTLS TX/RX inode/fd candidate appeared bidirectionally and only on loopback; candidates={candidates:?}"
            )),
        ),
        count => (
            scan_frames(frames, peer_port, None),
            Err(format!(
                "{count} eligible kTLS TX/RX inode/fd candidates ambiguously appeared bidirectionally and only on loopback: {:?}",
                matches.iter().map(|(_, candidate)| candidate).collect::<Vec<_>>()
            )),
        ),
    }
}

pub fn exact_tuple_appears_on_wrong_interface(
    frames: &[CapturedFrame],
    tuple: FlowTuple,
    expected_ifindex: u32,
) -> bool {
    frames.iter().any(|frame| {
        parse_tcp_segment(frame, false).is_ok_and(|segment| {
            segment.is_some_and(|segment| {
                (segment.tuple == tuple || segment.tuple == tuple.reverse())
                    && frame.ifindex != expected_ifindex
            })
        })
    })
}

pub fn assert_all_interface_plaintext_boundaries(
    scan: &WireScan,
    caller: Ipv4Addr,
    frontend: SocketAddrV4,
    gateway: Ipv4Addr,
    service: Ipv4Addr,
    approved_ifindices: &BTreeSet<u32>,
) {
    let caller_tuple = scan
        .plaintext_markers_by_tuple
        .iter()
        .find(|(tuple, hits)| {
            tuple.source.ip() == &caller && tuple.destination == frontend && **hits >= 2
        })
        .map(|(tuple, _)| *tuple)
        .expect("caller TAP/shared bridge carries both plaintext requests toward leg F");
    let leg_s = scan
        .plaintext_markers_by_tuple
        .iter()
        .filter(|(tuple, hits)| {
            tuple.source.ip() == &gateway
                && tuple.destination.ip() == &service
                && tuple.destination.port() == SERVICE_PORT
                && **hits >= 2
        })
        .map(|(tuple, _)| *tuple)
        .collect::<Vec<_>>();
    let [leg_s] = leg_s.as_slice() else {
        panic!(
            "exactly one plaintext leg-S tuple must carry both requests: {leg_s:?} scan={scan:?}"
        )
    };
    assert!(
        scan.plaintext_markers_by_tuple.get(&leg_s.reverse()).is_some_and(|hits| *hits >= 2),
        "the exact reverse leg-S tuple carries both plaintext responses"
    );
    assert!(
        scan.interfaces_by_tuple.keys().all(|tuple| {
            !(tuple.source.ip() == &caller
                && tuple.destination.ip() == &service
                && tuple.destination.port() == SERVICE_PORT)
        }),
        "caller-to-Service direct guest bypass is absent; caller leg-F tuple is {caller_tuple:?}"
    );
    let allowed_tuples =
        BTreeSet::from([caller_tuple, caller_tuple.reverse(), *leg_s, leg_s.reverse()]);
    for ((ifindex, tuple), hits) in &scan.plaintext_markers_by_interface_tuple {
        if *hits == 0 {
            continue;
        }
        assert!(
            approved_ifindices.contains(ifindex) && allowed_tuples.contains(tuple),
            "plaintext marker escaped the approved bridge/TAP leg-F/leg-S partition: ifindex={ifindex} tuple={tuple:?} hits={hits}"
        );
    }
}

pub fn parse_tcp_segment(
    frame: &CapturedFrame,
    reject_offload_ambiguity: bool,
) -> Result<Option<ParsedTcpSegment<'_>>, String> {
    if frame.truncated || frame.control_truncated || frame.bytes.len() != frame.wire_len {
        return Err("MSG_TRUNC/MSG_CTRUNC or wire-length mismatch".to_owned());
    }
    let Some(aux) = frame.aux else {
        return Err("PACKET_AUXDATA is missing".to_owned());
    };
    if usize::try_from(aux.len).ok() != Some(frame.wire_len)
        || usize::try_from(aux.snaplen).ok() != Some(frame.bytes.len())
    {
        return Err(format!("PACKET_AUXDATA length mismatch: {aux:?}"));
    }
    if frame.protocol != ETH_P_IP {
        return Ok(None);
    }
    if frame.bytes.len() < IPV4_HEADER_LEN {
        return Err("IPv4 packet is shorter than its fixed header".to_owned());
    }
    let bytes = &frame.bytes;
    let ihl = usize::from(bytes[0] & 0x0f) * 4;
    if bytes[0] >> 4 != 4 || ihl < IPV4_HEADER_LEN || ihl > bytes.len() {
        return Err("invalid IPv4 version or IHL".to_owned());
    }
    let total_len = usize::from(u16::from_be_bytes([bytes[2], bytes[3]]));
    if total_len > bytes.len()
        || total_len > frame.wire_len
        || total_len < ihl
        || (reject_offload_ambiguity && (total_len != bytes.len() || total_len != frame.wire_len))
    {
        return Err(format!(
            "IPv4 tot_len exceeds or ambiguously differs from the captured skb: tot_len={total_len} wire_len={} copied={}",
            frame.wire_len,
            bytes.len()
        ));
    }
    let fragment = u16::from_be_bytes([bytes[6], bytes[7]]);
    if fragment & 0x3fff != 0 {
        return Err(format!("fragmented IPv4 is ineligible and ambiguous: {fragment:#06x}"));
    }
    if bytes[9] != 0x06 {
        return Ok(None);
    }
    if reject_offload_ambiguity && aux.status & TP_STATUS_CSUMNOTREADY != 0 {
        return Err(format!("checksum/offload state is not finalized: {aux:?}"));
    }
    let tcp = ihl;
    if bytes.len() < tcp + 20 {
        return Err("TCP segment is shorter than its fixed header".to_owned());
    }
    let source = u16::from_be_bytes([bytes[tcp], bytes[tcp + 1]]);
    let destination = u16::from_be_bytes([bytes[tcp + 2], bytes[tcp + 3]]);
    let source_addr = Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]);
    let destination_addr = Ipv4Addr::new(bytes[16], bytes[17], bytes[18], bytes[19]);
    let tcp_header = usize::from(bytes[tcp + 12] >> 4) * 4;
    let payload = tcp + tcp_header;
    if tcp_header < 20 || payload > total_len {
        return Err("invalid TCP data offset".to_owned());
    }
    Ok(Some(ParsedTcpSegment {
        tuple: FlowTuple {
            source: SocketAddrV4::new(source_addr, source),
            destination: SocketAddrV4::new(destination_addr, destination),
        },
        sequence: u32::from_be_bytes([
            bytes[tcp + 4],
            bytes[tcp + 5],
            bytes[tcp + 6],
            bytes[tcp + 7],
        ]),
        flags: bytes[tcp + 13],
        payload: &bytes[payload..total_len],
    }))
}

pub fn count_subslices(haystack: &[u8], needle: &[u8]) -> u64 {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }
    haystack.windows(needle.len()).filter(|window| *window == needle).count() as u64
}

pub fn plaintext_marker_hits(bytes: &[u8]) -> u64 {
    [REQUEST, RESPONSE, REQUEST2, RESPONSE2]
        .into_iter()
        .map(|marker| count_subslices(bytes, marker))
        .sum()
}

pub fn socket_inode(record: &str) -> Option<u64> {
    record
        .split_whitespace()
        .find_map(|field| field.strip_prefix("ino:").and_then(|inode| inode.parse().ok()))
}

pub fn record_has_bidirectional_tls13_ktls(record: &str) -> bool {
    record.contains("tcp-ulp-tls")
        && (record.contains("version: 1.3") || record.contains("version:1.3"))
        && (record.contains("rxconf: sw") || record.contains("rxconf:sw"))
        && (record.contains("txconf: sw") || record.contains("txconf:sw"))
}

pub fn retain_eligible_ktls_candidates(
    journal: &mut BTreeMap<(FlowTuple, u64), KtlsSocketEvidence>,
    port: u16,
    records: impl IntoIterator<Item = KtlsSocketEvidence>,
) {
    for mut record in records {
        if record.tuple.destination.port() == port
            && record_has_bidirectional_tls13_ktls(&record.record)
        {
            let key = (record.tuple, record.inode);
            if let Some(previous) = journal.get(&key) {
                // `ss` can retain a closing socket after the owner has closed
                // its last fd. Preserve the live ownership observation while
                // refreshing the full diagnostic record. Multiple observed
                // aliases remain multiple, so the sole-fd oracle fails closed.
                record.fds.extend(previous.fds.iter().copied());
            }
            journal.insert(key, record);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpliceEvidence {
    source_fds: BTreeSet<i32>,
    destination_fds: BTreeSet<i32>,
}

impl SpliceEvidence {
    pub fn proves_bidirectional_splice(&self, fd: i32) -> bool {
        self.source_fds.contains(&fd) && self.destination_fds.contains(&fd)
    }
}

pub fn require_same_socket_splice(
    ktls: &KtlsSocketEvidence,
    splice: &SpliceEvidence,
) -> Result<i32, String> {
    let mut fds = ktls.fds.iter().copied();
    let Some(fd) = fds.next() else {
        return Err(format!(
            "selected ss inode must map to exactly one in-process leg-B fd: inode={} fds={:?}",
            ktls.inode, ktls.fds
        ));
    };
    if fds.next().is_some() {
        return Err(format!(
            "selected ss inode must map to exactly one in-process leg-B fd: inode={} fds={:?}",
            ktls.inode, ktls.fds
        ));
    }
    if !splice.proves_bidirectional_splice(fd) {
        return Err(format!(
            "selected leg-B fd is not both a positive splice destination and source: fd={fd} evidence={splice:?}"
        ));
    }
    Ok(fd)
}

pub fn split_trace_tid(line: &str) -> (Option<i32>, &str) {
    let line = line.trim_start();
    let end = line.find(|character: char| !character.is_ascii_digit()).unwrap_or(line.len());
    if end == 0 {
        return (None, line);
    }
    (line[..end].parse().ok(), line[end..].trim_start())
}

pub fn completed_positive_return(body: &str) -> bool {
    let Some((_, returned)) = body.rsplit_once('=') else { return false };
    let returned = returned.trim_start();
    let end =
        returned.find(|character: char| !character.is_ascii_digit()).unwrap_or(returned.len());
    end > 0 && returned[..end].parse::<u64>().is_ok_and(|value| value > 0)
}

pub fn completed_clone_child(body: &str) -> Option<i32> {
    let (_, returned) = body.rsplit_once('=')?;
    let returned = returned.trim_start();
    let end =
        returned.find(|character: char| !character.is_ascii_digit()).unwrap_or(returned.len());
    (end > 0).then(|| returned[..end].parse().ok()).flatten()
}

pub fn clone_thread_edges(raw: &str) -> Vec<(i32, i32)> {
    let mut pending = BTreeMap::new();
    let mut edges = Vec::new();
    for line in raw.lines() {
        let (Some(parent), body) = split_trace_tid(line) else { continue };
        let start = body.starts_with("clone(") || body.starts_with("clone3(");
        let resumed = body.starts_with("<...")
            && (body.contains("clone resumed") || body.contains("clone3 resumed"));
        if !start && !resumed {
            continue;
        }
        if body.contains("<unfinished ...>") {
            pending.insert(parent, body.contains("CLONE_THREAD"));
            continue;
        }
        let is_thread = if resumed {
            pending.remove(&parent).unwrap_or(false)
        } else {
            body.contains("CLONE_THREAD")
        };
        if is_thread && let Some(child) = completed_clone_child(body) {
            edges.push((parent, child));
        }
    }
    edges
}

pub fn thread_group_closure(raw: &str, seed: &BTreeSet<i32>) -> BTreeSet<i32> {
    let edges = clone_thread_edges(raw);
    let mut group = seed.clone();
    loop {
        let mut changed = false;
        for (parent, child) in &edges {
            if group.contains(parent) && group.insert(*child) {
                changed = true;
            }
        }
        if !changed {
            return group;
        }
    }
}

pub fn splice_fd(body: &str, index: usize) -> Option<i32> {
    let start = body.find("splice(")? + "splice(".len();
    let argument = body[start..].split(',').nth(index)?.trim();
    let end =
        argument.find(|character: char| !character.is_ascii_digit()).unwrap_or(argument.len());
    (end > 0).then(|| argument[..end].parse().ok()).flatten()
}

pub fn parse_positive_splices(raw: &str, group: &BTreeSet<i32>) -> SpliceEvidence {
    let mut pending = BTreeMap::new();
    let mut evidence =
        SpliceEvidence { source_fds: BTreeSet::new(), destination_fds: BTreeSet::new() };
    for line in raw.lines() {
        let (Some(tid), body) = split_trace_tid(line) else { continue };
        if !group.contains(&tid) {
            continue;
        }
        if body.starts_with("splice(") {
            let Some(pair) = splice_fd(body, 0).zip(splice_fd(body, 2)) else { continue };
            if body.contains("<unfinished ...>") {
                pending.insert(tid, pair);
            } else if completed_positive_return(body) {
                evidence.source_fds.insert(pair.0);
                evidence.destination_fds.insert(pair.1);
            }
        } else if body.starts_with("<...")
            && body.contains("splice resumed")
            && completed_positive_return(body)
            && let Some(pair) = pending.remove(&tid)
        {
            evidence.source_fds.insert(pair.0);
            evidence.destination_fds.insert(pair.1);
        }
    }
    evidence
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn synthetic_guest_tcp_frame() -> CapturedFrame {
        let mut bytes = vec![0_u8; 40];
        bytes[0] = 0x45;
        bytes[2..4].copy_from_slice(&40_u16.to_be_bytes());
        bytes[8] = 64;
        bytes[9] = 6;
        bytes[12..16].copy_from_slice(&Ipv4Addr::new(10, 99, 0, 2).octets());
        bytes[16..20].copy_from_slice(&Ipv4Addr::new(10, 96, 0, 2).octets());
        bytes[20..22].copy_from_slice(&40_000_u16.to_be_bytes());
        bytes[22..24].copy_from_slice(&SERVICE_PORT.to_be_bytes());
        bytes[32] = 5 << 4;
        bytes[33] = 0x02;
        CapturedFrame {
            ifindex: 41,
            protocol: ETH_P_IP,
            packet_type: 0,
            wire_len: bytes.len(),
            truncated: false,
            control_truncated: false,
            aux: Some(PacketAuxData {
                status: 0,
                len: 40,
                snaplen: 40,
                mac: 0,
                net: 0,
                vlan_tci: 0,
                vlan_tpid: 0,
            }),
            bytes,
        }
    }

    /// Outcome anchor: OUT-ND295-BORN-CAPTURED.
    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn tcp_offload_ambiguity_is_scoped_to_eligible_ipv4_tcp_frames() {
        let mut reported_dns = synthetic_guest_tcp_frame();
        reported_dns.bytes[9] = 17;
        reported_dns.aux.as_mut().expect("synthetic AUXDATA").status |= TP_STATUS_CSUMNOTREADY;
        assert!(
            matches!(parse_tcp_segment(&reported_dns, true), Ok(None)),
            "the reported IPv4/UDP DNS frame is ineligible for the TCP universe before checksum-offload classification"
        );

        let mut non_ipv4 = synthetic_guest_tcp_frame();
        non_ipv4.protocol = 0x0806;
        non_ipv4.aux.as_mut().expect("synthetic AUXDATA").status |= TP_STATUS_CSUMNOTREADY;
        assert!(
            matches!(parse_tcp_segment(&non_ipv4, true), Ok(None)),
            "a non-IPv4 Ethernet frame is outside the TCP universe even when AUXDATA carries CSUMNOTREADY"
        );

        let mut eligible_tcp = synthetic_guest_tcp_frame();
        eligible_tcp.aux.as_mut().expect("synthetic AUXDATA").status |= TP_STATUS_CSUMNOTREADY;
        let Err(error) = parse_tcp_segment(&eligible_tcp, true) else {
            panic!("an eligible IPv4/TCP frame with unfinished checksum state fails closed")
        };
        assert!(error.contains("checksum/offload state is not finalized"));

        let mut truncated_udp = synthetic_guest_tcp_frame();
        truncated_udp.bytes[9] = 17;
        truncated_udp.aux.as_mut().expect("synthetic AUXDATA").status |= TP_STATUS_CSUMNOTREADY;
        truncated_udp.truncated = true;
        assert!(
            parse_tcp_segment(&truncated_udp, true).is_err(),
            "truncation remains invalid before protocol eligibility"
        );
        let mut length_mismatch_udp = reported_dns;
        length_mismatch_udp.aux.as_mut().expect("synthetic AUXDATA").snaplen -= 1;
        assert!(
            parse_tcp_segment(&length_mismatch_udp, true).is_err(),
            "AUXDATA length mismatch remains invalid before protocol eligibility"
        );

        let mut padded = synthetic_guest_tcp_frame();
        padded.bytes.extend_from_slice(&[0; 6]);
        padded.wire_len += 6;
        let aux = padded.aux.as_mut().expect("synthetic AUXDATA");
        aux.len += 6;
        aux.snaplen += 6;
        assert!(
            matches!(parse_tcp_segment(&padded, false), Ok(Some(_))),
            "all-interface classification accepts validated Ethernet padding outside IPv4 tot_len"
        );
        assert!(
            parse_tcp_segment(&padded, true).is_err(),
            "the guest/TAP offload oracle retains strict complete-skb equality"
        );
    }

    fn synthetic_peer_tcp_frame(
        tuple: FlowTuple,
        sequence: u32,
        flags: u8,
        payload: &[u8],
        packet_type: u8,
    ) -> CapturedFrame {
        synthetic_peer_tcp_frame_on(1, tuple, sequence, flags, payload, packet_type)
    }

    fn synthetic_peer_tcp_frame_on(
        ifindex: u32,
        tuple: FlowTuple,
        sequence: u32,
        flags: u8,
        payload: &[u8],
        packet_type: u8,
    ) -> CapturedFrame {
        let total_len = 40_usize.checked_add(payload.len()).expect("synthetic frame length");
        let mut bytes = vec![0_u8; total_len];
        bytes[0] = 0x45;
        bytes[2..4].copy_from_slice(
            &u16::try_from(total_len).expect("synthetic IPv4 length fits u16").to_be_bytes(),
        );
        bytes[8] = 64;
        bytes[9] = 6;
        bytes[12..16].copy_from_slice(&tuple.source.ip().octets());
        bytes[16..20].copy_from_slice(&tuple.destination.ip().octets());
        bytes[20..22].copy_from_slice(&tuple.source.port().to_be_bytes());
        bytes[22..24].copy_from_slice(&tuple.destination.port().to_be_bytes());
        bytes[24..28].copy_from_slice(&sequence.to_be_bytes());
        bytes[32] = 5 << 4;
        bytes[33] = flags;
        bytes[40..].copy_from_slice(payload);
        CapturedFrame {
            ifindex,
            protocol: ETH_P_IP,
            packet_type,
            wire_len: total_len,
            truncated: false,
            control_truncated: false,
            aux: Some(PacketAuxData {
                status: 0,
                len: u32::try_from(total_len).expect("synthetic length fits u32"),
                snaplen: u32::try_from(total_len).expect("synthetic length fits u32"),
                mac: 0,
                net: 0,
                vlan_tci: 0,
                vlan_tpid: 0,
            }),
            bytes,
        }
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn peer_wire_reassembly_uses_sequence_space_and_deduplicates_loopback_copies() {
        let exact_peer = FlowTuple {
            source: SocketAddrV4::new(Ipv4Addr::new(100, 95, 0, 1), 40_001),
            destination: SocketAddrV4::new(Ipv4Addr::new(100, 95, 0, 2), SERVICE_PORT),
        };
        let guest_local = FlowTuple {
            source: SocketAddrV4::new(Ipv4Addr::new(100, 95, 0, 3), 40_002),
            destination: SocketAddrV4::new(Ipv4Addr::new(10, 98, 0, 1), SERVICE_PORT),
        };
        let split = REQUEST.len() / 2;
        let second_sequence = 1_001_u32 + u32::try_from(split).expect("marker split fits u32");
        let opaque_loopback = b"same-node-loopback-payload-is-not-a-TLS-record-oracle";
        let frames = vec![
            synthetic_peer_tcp_frame(guest_local, 1_000, 0x02, &[], libc::PACKET_OUTGOING),
            synthetic_peer_tcp_frame(guest_local, 1_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(
                guest_local,
                second_sequence,
                0x18,
                &REQUEST[split..],
                libc::PACKET_OUTGOING,
            ),
            synthetic_peer_tcp_frame(
                guest_local,
                1_001,
                0x18,
                &REQUEST[..split],
                libc::PACKET_HOST,
            ),
            synthetic_peer_tcp_frame(
                guest_local,
                1_001,
                0x18,
                &REQUEST[..split],
                libc::PACKET_OUTGOING,
            ),
            synthetic_peer_tcp_frame(
                guest_local,
                second_sequence,
                0x18,
                &REQUEST[split..],
                libc::PACKET_HOST,
            ),
            synthetic_peer_tcp_frame(exact_peer, 5_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(exact_peer, 5_001, 0x18, opaque_loopback, libc::PACKET_HOST),
            synthetic_peer_tcp_frame(exact_peer.reverse(), 6_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(
                exact_peer.reverse(),
                6_001,
                0x18,
                opaque_loopback,
                libc::PACKET_HOST,
            ),
        ];
        let ktls_record = "tcp-ulp-tls version:1.3 rxconf:sw txconf:sw";
        let unrelated_candidate = KtlsSocketEvidence {
            tuple: FlowTuple {
                source: SocketAddrV4::new(Ipv4Addr::new(100, 95, 0, 1), 40_000),
                destination: exact_peer.destination,
            },
            inode: 40_000,
            fds: BTreeSet::from([70]),
            record: ktls_record.to_owned(),
        };
        let exact_candidate = KtlsSocketEvidence {
            tuple: exact_peer,
            inode: 40_001,
            fds: BTreeSet::from([71]),
            record: ktls_record.to_owned(),
        };
        let exact_after_close = KtlsSocketEvidence {
            tuple: exact_peer,
            inode: 40_001,
            fds: BTreeSet::new(),
            record: format!("{ktls_record} bytes_acked:77"),
        };
        let exact_latest =
            KtlsSocketEvidence { fds: BTreeSet::from([71]), ..exact_after_close.clone() };
        let ineligible = KtlsSocketEvidence {
            tuple: FlowTuple {
                source: SocketAddrV4::new(Ipv4Addr::new(100, 95, 0, 1), 39_999),
                destination: SocketAddrV4::new(Ipv4Addr::new(100, 95, 0, 2), SERVICE_PORT + 1),
            },
            inode: 39_999,
            fds: BTreeSet::from([72]),
            record: ktls_record.to_owned(),
        };
        let mut journal = BTreeMap::new();
        retain_eligible_ktls_candidates(
            &mut journal,
            SERVICE_PORT,
            [exact_candidate, unrelated_candidate.clone()],
        );
        retain_eligible_ktls_candidates(
            &mut journal,
            SERVICE_PORT,
            [exact_after_close, ineligible],
        );
        let journal = journal.into_values().collect::<Vec<_>>();
        assert_eq!(
            journal.iter().map(|candidate| candidate.tuple).collect::<Vec<_>>(),
            vec![unrelated_candidate.tuple, exact_peer],
            "the journal is tuple/inode-deduplicated and deterministically ordered"
        );
        assert_eq!(
            journal[1], exact_latest,
            "a later closing-state ss record retains the earlier live sole-fd ownership evidence"
        );
        let reused_tuple = KtlsSocketEvidence {
            tuple: exact_peer,
            inode: 40_002,
            fds: BTreeSet::from([72]),
            record: ktls_record.to_owned(),
        };
        let mut reuse_journal = BTreeMap::new();
        retain_eligible_ktls_candidates(
            &mut reuse_journal,
            SERVICE_PORT,
            [exact_latest.clone(), reused_tuple],
        );
        let reused_candidates = reuse_journal.into_values().collect::<Vec<_>>();
        assert_eq!(
            reused_candidates.len(),
            2,
            "tuple reuse by another inode remains two candidates instead of erasing ambiguity"
        );
        assert!(
            correlate_ktls_candidates(&frames, SERVICE_PORT, 1, &reused_candidates).1.is_err(),
            "two owned inodes for one captured tuple fail closed"
        );
        assert_eq!(socket_inode("ESTAB ... ino:40001 sk:1"), Some(40_001));
        let seed = BTreeSet::from([100]);
        let trace = "100 clone(child_stack=NULL, flags=CLONE_VM|CLONE_THREAD) = 101\n\
                     101 splice(5, NULL, 71, NULL, 73, SPLICE_F_MOVE) = 73\n\
                     101 splice(71, NULL, 6, NULL, 71, SPLICE_F_MOVE) = 71\n\
                     999 splice(8, NULL, 71, NULL, 99, SPLICE_F_MOVE) = 99\n";
        let group = thread_group_closure(trace, &seed);
        assert_eq!(group, BTreeSet::from([100, 101]));
        let splice = parse_positive_splices(trace, &group);
        assert_eq!(
            require_same_socket_splice(&exact_latest, &splice)
                .expect("same-inode/fd evidence correlates"),
            71,
            "only the selected in-process fd is both a positive splice destination and source"
        );
        assert!(
            require_same_socket_splice(
                &exact_latest,
                &SpliceEvidence {
                    source_fds: BTreeSet::from([71]),
                    destination_fds: BTreeSet::new()
                },
            )
            .is_err(),
            "one missing splice direction fails closed"
        );
        let mut no_owner = exact_latest.clone();
        no_owner.fds.clear();
        assert!(
            correlate_ktls_candidates(&frames, SERVICE_PORT, 1, &[no_owner]).1.is_err(),
            "a captured kTLS tuple without a live fd owner receives no credit"
        );
        let mut ambiguous_owner = exact_latest.clone();
        ambiguous_owner.fds.insert(72);
        assert!(
            correlate_ktls_candidates(&frames, SERVICE_PORT, 1, &[ambiguous_owner]).1.is_err(),
            "a captured kTLS inode with multiple in-process fds receives no credit"
        );
        let (scan, selected) = correlate_ktls_candidates(&frames, SERVICE_PORT, 1, &journal);
        assert_eq!(
            selected.expect("the second same-port candidate is the exact captured TLS connection"),
            exact_latest
        );
        assert!(!exact_tuple_appears_on_wrong_interface(&frames, exact_peer, 1));
        assert!(exact_tuple_appears_on_wrong_interface(&frames, exact_peer, 2));
        assert_eq!(scan.same_port_streams_observed, 3);
        assert_eq!(
            scan.plaintext_hits_on_exact_peer_tuple, 0,
            "guest-local plaintext must not be attributed to the exact peer tuple"
        );
        assert_eq!(
            scan.plaintext_hits_on_other_same_port_streams, 1,
            "dequeue reordering and duplicate copies reconstruct the intentional guest-local plaintext once"
        );

        let (unknown_scan, unknown_match) =
            correlate_ktls_candidates(&frames, SERVICE_PORT, 1, &[unrelated_candidate]);
        assert!(unknown_match.is_err(), "an unrelated first candidate fails closed");
        assert_eq!(unknown_scan.plaintext_hits_on_exact_peer_tuple, 0);
        assert_eq!(
            unknown_scan.plaintext_hits_on_other_same_port_streams, 1,
            "an unknown tuple never adopts an unrelated same-port stream as peer evidence"
        );

        let (_, ambiguous) = correlate_ktls_candidates(
            &frames,
            SERVICE_PORT,
            1,
            &[exact_latest.clone(), exact_latest],
        );
        assert!(ambiguous.is_err(), "multiple matching candidates fail closed as ambiguous");

        let clear_peer = vec![
            synthetic_peer_tcp_frame(exact_peer, 7_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(exact_peer, 7_001, 0x18, REQUEST, libc::PACKET_HOST),
            synthetic_peer_tcp_frame(exact_peer.reverse(), 8_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(
                exact_peer.reverse(),
                8_001,
                0x18,
                RESPONSE,
                libc::PACKET_HOST,
            ),
        ];
        let clear_scan = scan_frames(&clear_peer, SERVICE_PORT, Some(exact_peer));
        assert_eq!(
            clear_scan.plaintext_hits_on_exact_peer_tuple, 2,
            "request and response cleartext on the exact peer tuple remain a fail-closed confidentiality witness"
        );

        let requests = [REQUEST, REQUEST2].concat();
        let responses = [RESPONSE, RESPONSE2].concat();
        let leg_s = FlowTuple {
            source: SocketAddrV4::new(Ipv4Addr::new(100, 95, 0, 1), 40_003),
            destination: SocketAddrV4::new(Ipv4Addr::new(100, 95, 0, 2), SERVICE_PORT),
        };
        let mut approved_plaintext = vec![
            synthetic_peer_tcp_frame(guest_local, 9_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(guest_local, 9_001, 0x18, &requests, libc::PACKET_HOST),
            synthetic_peer_tcp_frame(leg_s, 10_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(leg_s, 10_001, 0x18, &requests, libc::PACKET_HOST),
            synthetic_peer_tcp_frame(leg_s.reverse(), 11_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(leg_s.reverse(), 11_001, 0x18, &responses, libc::PACKET_HOST),
        ];
        let approved_scan = scan_frames(&approved_plaintext, SERVICE_PORT, None);
        assert_all_interface_plaintext_boundaries(
            &approved_scan,
            *guest_local.source.ip(),
            guest_local.destination,
            *leg_s.source.ip(),
            *leg_s.destination.ip(),
            &BTreeSet::from([1]),
        );

        approved_plaintext.extend([
            synthetic_peer_tcp_frame_on(2, leg_s, 12_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame_on(2, leg_s, 12_001, 0x18, REQUEST, libc::PACKET_HOST),
        ]);
        let escaped_scan = scan_frames(&approved_plaintext, SERVICE_PORT, None);
        assert!(
            std::panic::catch_unwind(|| {
                assert_all_interface_plaintext_boundaries(
                    &escaped_scan,
                    *guest_local.source.ip(),
                    guest_local.destination,
                    *leg_s.source.ip(),
                    *leg_s.destination.ip(),
                    &BTreeSet::from([1]),
                );
            })
            .is_err(),
            "plaintext on an unapproved non-loopback interface fails closed"
        );
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn peer_wire_reassembly_rejects_gaps_conflicts_and_unknown_copy_directions() {
        let tuple = FlowTuple {
            source: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 40_002),
            destination: SocketAddrV4::new(Ipv4Addr::LOCALHOST, SERVICE_PORT),
        };
        let gap = vec![
            synthetic_peer_tcp_frame(tuple, 2_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(tuple, 2_002, 0x18, b"gap", libc::PACKET_HOST),
        ];
        assert!(
            std::panic::catch_unwind(|| scan_frames(&gap, SERVICE_PORT, Some(tuple))).is_err(),
            "a missing sequence byte fails closed"
        );

        let conflict = vec![
            synthetic_peer_tcp_frame(tuple, 3_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(tuple, 3_001, 0x18, b"a", libc::PACKET_HOST),
            synthetic_peer_tcp_frame(tuple, 3_001, 0x18, b"b", libc::PACKET_OUTGOING),
        ];
        assert!(
            std::panic::catch_unwind(|| scan_frames(&conflict, SERVICE_PORT, Some(tuple))).is_err(),
            "conflicting retransmission/copy bytes fail closed"
        );

        let unknown_direction = vec![
            synthetic_peer_tcp_frame(tuple, 4_000, 0x02, &[], libc::PACKET_HOST),
            synthetic_peer_tcp_frame(tuple, 4_001, 0x18, b"x", libc::PACKET_BROADCAST),
        ];
        assert!(
            std::panic::catch_unwind(|| {
                scan_frames(&unknown_direction, SERVICE_PORT, Some(tuple));
            })
            .is_err(),
            "an unclassified AF_PACKET direction fails closed"
        );
    }

    proptest! {
        /// Outcome anchor: OUT-ND295-BORN-CAPTURED.
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn every_d7_decoder_and_oracle_error_fails_closed(
            capture_corruption in 0_u8..8,
            drops in 1_u32..=u32::MAX,
        ) {
            let mut frame = synthetic_guest_tcp_frame();
            match capture_corruption {
                0 => frame.truncated = true,
                1 => frame.control_truncated = true,
                2 => frame.aux = None,
                3 => frame.aux.as_mut().expect("synthetic auxdata").status |= TP_STATUS_CSUMNOTREADY,
                4 => frame.aux.as_mut().expect("synthetic auxdata").len -= 1,
                5 => frame.bytes[6] = 0x20,
                6 => frame.bytes[3] -= 1,
                _ => frame.bytes[32] = 0,
            }
            prop_assert!(
                parse_tcp_segment(&frame, true).is_err(),
                "capture truncation, ancillary loss, fragment, offload, and length/header ambiguity fail closed",
            );
            prop_assert!(
                capture_statistics_are_lossless(PacketStatistics { packets: drops, drops }).is_err(),
                "every non-zero PACKET_STATISTICS drop count fails closed",
            );
        }
    }
}
