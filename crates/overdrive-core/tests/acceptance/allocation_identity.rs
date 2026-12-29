//! Acceptance scenarios for the identity vocabulary of
//! `random-allocation-identity` (ADR-0411, ADR-0412, ADR-0413; feature-delta
//! sections 3.1 and 5): the allocation ordinal newtype, the per-evaluation
//! `TickNonce`, and the minted allocation id.
//!
//! Every test enters through the public API of `overdrive_core` (the newtype
//! and its `Display` / `FromStr` / serde / rkyv forms; `TickNonce::draw` over
//! the `Entropy` port; `AllocationId::mint`). The type shapes are the exact
//! shapes the design pins; DISTILL ships inert scaffolds of them, so each
//! test that exercises behaviour the scaffold does not yet have is pending as
//! `#[should_panic(expected = ..)]`, naming the assertion that fails today.
//! The crafter removes only the pending marker.
//!
//! Contract shape (feature-delta section 5): the ordinal rules and `mint` are
//! pure functions (proptest); `TickNonce::draw` is bounded-change over the
//! injected `Entropy` port (call recording on the port).

use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};

use overdrive_core::id::{AllocationId, AllocationOrdinal};
use overdrive_core::reconcilers::TickNonce;
use overdrive_core::traits::entropy::Entropy;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

/// Proptest configuration for this module: a failing pending test must not
/// write a regressions file next to the sources.
fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

/// The canonical base-10 text of the ordinal numbered `n`.
fn ordinal_text(n: u32) -> String {
    n.to_string()
}

fn ordinal(n: u32) -> AllocationOrdinal {
    ordinal_text(n).parse().expect("a decimal ordinal in 1..=u32::MAX parses")
}

// -----------------------------------------------------------------------------
// AllocationOrdinal (ADR-0413, feature-delta 3.1)
// -----------------------------------------------------------------------------

#[test]
#[should_panic(expected = "the first ordinal of a workload prints as 1")]
fn the_first_ordinal_of_a_workload_prints_as_one() {
    assert_eq!(
        AllocationOrdinal::first().to_string(),
        "1",
        "the first ordinal of a workload prints as 1"
    );
}

proptest! {
    #![proptest_config(config())]

    /// `Display` is base-10 and `FromStr` is its inverse for every ordinal in
    /// `1..=u32::MAX`.
    #[test]
    #[should_panic(expected = "a decimal ordinal in 1..=u32::MAX parses")]
    fn an_ordinal_round_trips_through_its_decimal_text(n in 1u32..=u32::MAX) {
        let parsed = ordinal(n);
        prop_assert_eq!(parsed.to_string(), ordinal_text(n));
        prop_assert_eq!(AllocationOrdinal::from_str(&parsed.to_string()), Ok(parsed));
    }

    /// `next` is one more, numerically, below `u32::MAX`.
    #[test]
    #[should_panic(expected = "a decimal ordinal in 1..=u32::MAX parses")]
    fn the_next_ordinal_is_one_more(n in 1u32..u32::MAX) {
        prop_assert_eq!(
            ordinal(n).next(),
            Some(ordinal(n + 1)),
            "next must be one more than the ordinal"
        );
    }

    /// Ordinals order numerically, not lexically: `9 < 10`, `99 < 100`.
    #[test]
    #[should_panic(expected = "a decimal ordinal in 1..=u32::MAX parses")]
    fn ordinals_order_numerically(a in 1u32..=u32::MAX, b in 1u32..=u32::MAX) {
        prop_assert_eq!(ordinal(a).cmp(&ordinal(b)), a.cmp(&b));
    }

    /// `FromStr` is strict base-10: it accepts exactly the canonical decimal
    /// text of a value in `1..=u32::MAX` (no sign, no leading zero, no `+`, no
    /// space, nothing else) and rejects every other string. The oracle is
    /// `u32`'s own decimal round trip.
    #[test]
    #[should_panic(expected = "FromStr accepts exactly the canonical decimal text")]
    fn the_ordinal_text_grammar_is_strict_base_10(
        raw in prop_oneof![
            any::<u32>().prop_map(|n| n.to_string()),
            "[+\\- 0]{0,2}[0-9]{1,10}",
            "\\PC{0,12}",
        ]
    ) {
        let canonical =
            raw.parse::<u32>().ok().filter(|n| *n >= 1 && n.to_string() == raw);
        prop_assert_eq!(
            AllocationOrdinal::from_str(&raw).is_ok(),
            canonical.is_some(),
            "FromStr accepts exactly the canonical decimal text of 1..=u32::MAX: {:?}",
            raw
        );
    }

    /// serde (JSON) carries the `Display` text; the wire form is the string.
    #[test]
    #[should_panic(expected = "a decimal ordinal in 1..=u32::MAX parses")]
    fn an_ordinal_serialises_as_its_decimal_text(n in 1u32..=u32::MAX) {
        let value = ordinal(n);
        let json = serde_json::to_string(&value).expect("an ordinal serialises");
        prop_assert_eq!(&json, &format!("\"{n}\""));
        let back: AllocationOrdinal =
            serde_json::from_str(&json).expect("an ordinal deserialises from its own text");
        prop_assert_eq!(back, value);
    }

    /// rkyv archive, access and deserialise round-trips an ordinal
    /// (mandatory call site: `.claude/rules/testing.md`, rkyv roundtrip).
    #[test]
    #[should_panic(expected = "a decimal ordinal in 1..=u32::MAX parses")]
    fn an_ordinal_round_trips_through_rkyv(n in 1u32..=u32::MAX) {
        let value = ordinal(n);
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&value).expect("archive an ordinal");
        let back = rkyv::from_bytes::<AllocationOrdinal, rkyv::rancor::Error>(&bytes)
            .expect("deserialise an archived ordinal");
        prop_assert_eq!(back, value);
    }
}

#[test]
#[should_panic(expected = "u32::MAX is an ordinal")]
fn an_ordinal_at_the_limit_has_no_successor_and_the_one_below_has() {
    // Boundary pair (feature-delta 3.1): `next` is `None` at `u32::MAX`
    // (no clamp, no wrap, no reuse, no panic inside the type) and `Some` just
    // below it.
    let last: AllocationOrdinal = u32::MAX.to_string().parse().expect("u32::MAX is an ordinal");
    assert_eq!(last.next(), None, "an ordinal at u32::MAX has no successor");
    let below: AllocationOrdinal =
        (u32::MAX - 1).to_string().parse().expect("u32::MAX - 1 is an ordinal");
    assert_eq!(below.next(), Some(last));
}

#[test]
#[should_panic(expected = "the first ordinal has a successor")]
fn the_first_ordinal_has_a_successor_that_is_the_second() {
    let second = AllocationOrdinal::first().next();
    assert!(second.is_some(), "the first ordinal has a successor");
    assert_eq!(second, Some(ordinal(2)));
}

// -----------------------------------------------------------------------------
// TickNonce::draw (ADR-0412, feature-delta 3.1 and 3.2)
// -----------------------------------------------------------------------------

/// An `Entropy` that hands out a scripted byte pattern and records how the
/// port was used.
struct ScriptedEntropy {
    /// The bytes every `fill` writes, cycled.
    pattern: Vec<u8>,
    fills: AtomicU64,
    filled_bytes: AtomicU64,
    u64s: AtomicU64,
}

impl ScriptedEntropy {
    fn new(pattern: Vec<u8>) -> Self {
        assert!(!pattern.is_empty(), "a scripted pattern has at least one byte");
        Self {
            pattern,
            fills: AtomicU64::new(0),
            filled_bytes: AtomicU64::new(0),
            u64s: AtomicU64::new(0),
        }
    }
}

impl Entropy for ScriptedEntropy {
    fn u64(&self) -> u64 {
        self.u64s.fetch_add(1, Ordering::SeqCst);
        0
    }

    fn fill(&self, buf: &mut [u8]) {
        self.fills.fetch_add(1, Ordering::SeqCst);
        // The offset into the pattern continues where the previous fill ended,
        // so two draws from one source see different bytes.
        let start =
            usize::try_from(self.filled_bytes.fetch_add(buf.len() as u64, Ordering::SeqCst))
                .expect("fill offsets fit usize");
        for (i, slot) in buf.iter_mut().enumerate() {
            *slot = self.pattern[(start + i) % self.pattern.len()];
        }
    }
}

#[test]
#[should_panic(expected = "a nonce is one fill of 16 bytes from the injected entropy")]
fn a_tick_nonce_is_one_sixteen_byte_fill_from_the_injected_entropy() {
    let pattern: Vec<u8> = (0u8..16).collect();
    let entropy = ScriptedEntropy::new(pattern.clone());

    let nonce = TickNonce::draw(&entropy);

    let expected: [u8; 16] = pattern.try_into().expect("16 pattern bytes");
    assert_eq!(
        (
            entropy.fills.load(Ordering::SeqCst),
            entropy.filled_bytes.load(Ordering::SeqCst),
            entropy.u64s.load(Ordering::SeqCst),
            nonce == TickNonce::from_bytes(expected),
        ),
        (1, 16, 0, true),
        "a nonce is one fill of 16 bytes from the injected entropy"
    );
}

#[test]
#[should_panic(expected = "an all-zero draw is a valid nonce and is not redrawn")]
fn an_all_zero_draw_is_a_valid_nonce_and_is_not_redrawn() {
    let entropy = ScriptedEntropy::new(vec![0u8]);

    let nonce = TickNonce::draw(&entropy);

    assert_eq!(
        (entropy.fills.load(Ordering::SeqCst), nonce == TickNonce::from_bytes([0u8; 16])),
        (1, true),
        "an all-zero draw is a valid nonce and is not redrawn: exactly one fill"
    );
    // Not vacuous: the draw really read the port (see the previous test), so a
    // port that returns zeros is what produced the zero nonce.
    assert_eq!(entropy.filled_bytes.load(Ordering::SeqCst), 16, "the draw consumed 16 bytes");
}

#[test]
#[should_panic(expected = "successive draws consume successive bytes and differ")]
fn successive_tick_nonces_come_from_successive_entropy_bytes() {
    let pattern: Vec<u8> = (0u8..32).collect();
    let entropy = ScriptedEntropy::new(pattern);

    let first = TickNonce::draw(&entropy);
    let second = TickNonce::draw(&entropy);

    assert!(first != second, "successive draws consume successive bytes and differ");
    assert_eq!(entropy.filled_bytes.load(Ordering::SeqCst), 32);
}

// -----------------------------------------------------------------------------
// AllocationId::mint (ADR-0411, feature-delta 3.1)
// -----------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// A minted id is `alloc-` plus 32 lowercase hex characters (38 bytes,
    /// grammar-valid, never fails), is a function of the nonce alone, and two
    /// distinct nonces mint two distinct ids (128 random bits are preserved,
    /// so a collision is a defect, not luck). All-zero is a valid nonce.
    #[test]
    #[should_panic(expected = "distinct nonces must mint distinct ids")]
    fn a_minted_id_is_opaque_fixed_length_and_distinct_per_nonce(
        a in proptest::array::uniform16(any::<u8>()),
        b in proptest::array::uniform16(any::<u8>()),
    ) {
        let (na, nb) = (TickNonce::from_bytes(a), TickNonce::from_bytes(b));
        let id_a = AllocationId::mint(&na);

        let text = id_a.as_str();
        prop_assert_eq!(text.len(), 38, "alloc- plus 32 hex is 38 bytes");
        prop_assert!(text.starts_with("alloc-"));
        prop_assert!(
            text["alloc-".len()..].bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "the suffix is lowercase hexadecimal: {}", text
        );
        prop_assert_eq!(&AllocationId::new(text).expect("a minted id is grammar-valid"), &id_a);
        prop_assert_eq!(AllocationId::mint(&na), id_a.clone(), "mint is a function of the nonce");
        prop_assert!(
            (a == b) == (id_a == AllocationId::mint(&nb)),
            "distinct nonces must mint distinct ids"
        );
    }
}

#[test]
fn every_existing_literal_allocation_id_stays_valid() {
    // ADR-0411: the label grammar of `AllocationId` is unchanged, so literal
    // ids written by fixtures (`alloc-w-0`, `alloc-payments-7`) keep compiling
    // and parsing. Guards the grammar while `mint` changes the producer.
    for raw in ["alloc-w-0", "alloc-payments-7", "alloc-0123456789abcdef0123456789abcdef"] {
        let id = AllocationId::new(raw).expect("existing literal ids stay valid");
        assert_eq!(id.as_str(), raw);
    }
}
