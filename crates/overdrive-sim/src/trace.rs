//! Ordered scenario traces, their two digests, the twin comparison and the sensitivity gate
//! (ADR-0396).
//!
//! The module is crate-private. The crate root re-exports `TraceDigest`, `TraceDigestParseError`,
//! `Sensitivity`, `sensitivity` and `SENSITIVITY_MIN_SEEDS`; `TraceEvent`, `EventOrigin`,
//! `full_digest`, `semantic_digest` and `first_divergence` are crate-private pure contracts of
//! ADR-0396, and their tests live in this file.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use sha2::{Digest, Sha256};

/// SHA-256 digest of a trace. `Display` / `FromStr` are 64 lowercase hex characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TraceDigest([u8; 32]);

impl TraceDigest {
    /// The digest of a result that carries no trace: every byte zero.
    pub(crate) const fn unmeasured() -> Self {
        Self([0; 32])
    }
}

impl fmt::Display for TraceDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

/// `FromStr` failure for [`TraceDigest`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a 64-character lowercase hex trace digest: {raw:?}")]
pub struct TraceDigestParseError {
    raw: String,
}

impl FromStr for TraceDigest {
    type Err = TraceDigestParseError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let reject = || TraceDigestParseError { raw: raw.to_owned() };
        let is_lowercase_hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        if raw.len() != 64 || !raw.chars().all(is_lowercase_hex) {
            return Err(reject());
        }
        let mut bytes = [0_u8; 32];
        hex::decode_to_slice(raw, &mut bytes).map_err(|_| reject())?;
        Ok(Self(bytes))
    }
}

/// Who emitted an event: the scenario itself or the timeline driver at a row boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventOrigin {
    /// Emitted by the scenario (owner status, owner and driven-port effects, final state).
    Scenario,
    /// Emitted by the driver at a row boundary.
    Driver,
}

impl EventOrigin {
    /// The origin as the word a rendered event carries.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scenario => "scenario",
            Self::Driver => "driver",
        }
    }
}

/// One trace event: a logical time, one label and a detail string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEvent {
    /// Logical time in nanoseconds since the scenario started.
    pub(crate) at_ns: u64,
    /// Who emitted it.
    pub(crate) origin: EventOrigin,
    /// One label.
    pub(crate) label: String,
    /// Deterministic detail text.
    pub(crate) detail: String,
}

/// Full digest: SHA-256 over every event, driver row-boundary events included:
/// `at_ns_le8 ‖ len_le4 ‖ label ‖ len_le4 ‖ detail`.
pub fn full_digest(events: &[TraceEvent]) -> TraceDigest {
    digest_of(events.iter(), true)
}

/// Semantic digest: SHA-256 over the scenario-emitted events only (no times, no driver events),
/// in order.
pub fn semantic_digest(events: &[TraceEvent]) -> TraceDigest {
    digest_of(events.iter().filter(|event| event.origin == EventOrigin::Scenario), false)
}

/// Hash events as `[at_ns_le8 ‖] len_le4 ‖ label ‖ len_le4 ‖ detail`; the time prefix is
/// written only when `with_time` is set.
fn digest_of<'a>(events: impl Iterator<Item = &'a TraceEvent>, with_time: bool) -> TraceDigest {
    let mut hasher = Sha256::new();
    for event in events {
        if with_time {
            hasher.update(event.at_ns.to_le_bytes());
        }
        for text in [&event.label, &event.detail] {
            // A label or detail beyond u32::MAX bytes is not a trace event; saturate rather
            // than panic so the digest stays total.
            let len = u32::try_from(text.len()).unwrap_or(u32::MAX);
            hasher.update(len.to_le_bytes());
            hasher.update(text.as_bytes());
        }
    }
    TraceDigest(hasher.finalize().into())
}

/// The first place two traces differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    /// Index of the first differing event; the length of the shorter trace when one is a
    /// prefix of the other.
    pub(crate) index: usize,
    /// The event at `index` in the first trace, if it has one.
    pub(crate) left: Option<TraceEvent>,
    /// The event at `index` in the second trace, if it has one.
    pub(crate) right: Option<TraceEvent>,
}

/// Twin comparison over two event lists.
pub fn first_divergence(a: &[TraceEvent], b: &[TraceEvent]) -> Option<Divergence> {
    (0..a.len().max(b.len())).find_map(|index| {
        let (left, right) = (a.get(index), b.get(index));
        (left != right).then(|| Divergence { index, left: left.cloned(), right: right.cloned() })
    })
}

/// Fewest fresh seeds over which sensitivity is evaluated.
pub const SENSITIVITY_MIN_SEEDS: usize = 32;

/// Verdict of the sensitivity gate for one scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensitivity {
    /// Exactly one distinct semantic digest over at least [`SENSITIVITY_MIN_SEEDS`] seeds.
    Insensitive,
    /// At least two distinct semantic digests.
    Sensitive,
    /// Fewer than [`SENSITIVITY_MIN_SEEDS`] seeds.
    NotEvaluated,
}

/// The sensitivity gate: a pure function over per-seed semantic digests of fresh seeds.
pub fn sensitivity(semantic_digests: &[TraceDigest]) -> Sensitivity {
    if semantic_digests.len() < SENSITIVITY_MIN_SEEDS {
        return Sensitivity::NotEvaluated;
    }
    let distinct: BTreeSet<&TraceDigest> = semantic_digests.iter().collect();
    if distinct.len() == 1 { Sensitivity::Insensitive } else { Sensitivity::Sensitive }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn event(at_ns: u64, origin: EventOrigin, label: &str, detail: &str) -> TraceEvent {
        TraceEvent { at_ns, origin, label: label.to_owned(), detail: detail.to_owned() }
    }

    fn scenario(label: &str, detail: &str) -> TraceEvent {
        event(0, EventOrigin::Scenario, label, detail)
    }

    /// Contract: the full digest is SHA-256 over every event, driver row-boundary events
    /// included, as `at_ns_le8 ‖ len_le4 ‖ label ‖ len_le4 ‖ detail`. Owner path: the scenario
    /// trace sink. Oracle: a pinned golden digest (64 lowercase hex, computed once from that byte
    /// layout with an independent SHA-256) for a small fixed event list. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_full_digest_of_a_fixed_trace_is_the_pinned_golden() {
        let events = [
            event(0, EventOrigin::Driver, "row-begin", "0"),
            event(7, EventOrigin::Scenario, "applied", "a"),
            event(9_000, EventOrigin::Scenario, "final-state", "s"),
        ];

        assert_eq!(
            full_digest(&events).to_string(),
            "7327486fed247c1adfc7dd9473b06370e28de2cec09c5b34de6e3d9cf5201e39",
            "the full digest must hash at_ns_le8 || len_le4 || label || len_le4 || detail per event"
        );
    }

    /// Contract: the full digest changes when only an event's time changes; the semantic digest
    /// does not (a scenario whose events do not depend on the seed but whose row offsets do must
    /// look insensitive). Oracle: both digests over two traces differing only in times. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn event_times_move_the_full_digest_but_not_the_semantic_digest() {
        let early = [scenario("applied", "a"), event(5, EventOrigin::Scenario, "final-state", "s")];
        let late =
            [scenario("applied", "a"), event(9_000, EventOrigin::Scenario, "final-state", "s")];

        assert_ne!(full_digest(&early), full_digest(&late), "time is part of the full digest");
        assert_eq!(semantic_digest(&early), semantic_digest(&late), "time is not semantic");
    }

    /// Contract: the semantic digest covers the scenario-emitted events only: driver row-boundary
    /// events do not enter it. Oracle: equality across a trace with and without driver events.
    /// Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn driver_events_do_not_enter_the_semantic_digest() {
        let bare = [scenario("applied", "a"), scenario("final-state", "s")];
        let with_driver = [
            event(0, EventOrigin::Driver, "row-begin", "0"),
            scenario("applied", "a"),
            event(1, EventOrigin::Driver, "row-end", "0"),
            scenario("final-state", "s"),
        ];

        assert_eq!(semantic_digest(&bare), semantic_digest(&with_driver));
        assert_ne!(full_digest(&bare), full_digest(&with_driver), "the full digest records them");
    }

    /// Contract: the semantic digest is sensitive to the order, the label and the detail of the
    /// scenario events, final-state event included. Oracle: inequality of digests over traces
    /// that differ in exactly one of them. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_semantic_digest_depends_on_order_label_detail_and_the_final_state() {
        let base = [scenario("a", "1"), scenario("b", "2"), scenario("final-state", "s")];
        let reordered = [scenario("b", "2"), scenario("a", "1"), scenario("final-state", "s")];
        let relabelled = [scenario("a", "1"), scenario("c", "2"), scenario("final-state", "s")];
        let redetailed = [scenario("a", "1"), scenario("b", "3"), scenario("final-state", "s")];
        let other_final = [scenario("a", "1"), scenario("b", "2"), scenario("final-state", "t")];
        let reference = semantic_digest(&base);

        for (what, changed) in [
            ("order", &reordered),
            ("label", &relabelled),
            ("detail", &redetailed),
            ("final state", &other_final),
        ] {
            assert_ne!(reference, semantic_digest(changed), "{what} must move the digest");
        }
    }

    /// Contract: the twin comparison of two identical traces reports no divergence. Oracle: the
    /// comparison result. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn identical_traces_have_no_divergence() {
        let trace = [scenario("a", "1"), scenario("final-state", "s")];

        assert_eq!(first_divergence(&trace, &trace.clone()), None);
        assert_eq!(first_divergence(&[], &[]), None);
    }

    /// Contract: a differing event is reported by its index and both events. Oracle: the
    /// divergence value. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_differing_event_is_reported_with_its_index_and_both_events() {
        let left = [scenario("a", "1"), scenario("b", "2"), scenario("c", "3")];
        let right = [scenario("a", "1"), scenario("b", "9"), scenario("c", "4")];

        let divergence = first_divergence(&left, &right).expect("the traces differ");

        assert_eq!(divergence.index, 1, "the first differing event, not the last");
        assert_eq!(divergence.left, Some(scenario("b", "2")));
        assert_eq!(divergence.right, Some(scenario("b", "9")));
    }

    /// Contract: a trace that is a strict prefix of the other diverges at the shorter length,
    /// with an absent event on the short side. Oracle: the divergence value. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_trace_that_stops_early_diverges_where_it_stops() {
        let short = [scenario("a", "1")];
        let long = [scenario("a", "1"), scenario("b", "2")];

        let divergence = first_divergence(&short, &long).expect("the traces differ in length");

        assert_eq!(divergence.index, 1);
        assert_eq!(divergence.left, None);
        assert_eq!(divergence.right, Some(scenario("b", "2")));
    }

    fn digests(distinct: usize, total: usize) -> Vec<TraceDigest> {
        (0..total)
            .map(|i| {
                let mut bytes = [0_u8; 32];
                bytes[0] = u8::try_from(i % distinct).unwrap();
                TraceDigest(bytes)
            })
            .collect()
    }

    /// Contract: one distinct semantic digest over at least 32 fresh seeds is a scenario that
    /// ignores its seed. Oracle: the verdict over a synthetic set. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn one_distinct_digest_over_thirty_two_seeds_is_insensitive() {
        assert_eq!(sensitivity(&digests(1, 32)), Sensitivity::Insensitive);
        assert_eq!(sensitivity(&digests(1, 200)), Sensitivity::Insensitive);
    }

    /// Contract: two or more distinct digests over at least 32 seeds is sensitive, however the
    /// repeats fall. Oracle: the verdict over synthetic sets. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn two_distinct_digests_over_thirty_two_seeds_is_sensitive() {
        assert_eq!(sensitivity(&digests(2, 32)), Sensitivity::Sensitive);
        assert_eq!(sensitivity(&digests(32, 32)), Sensitivity::Sensitive);
    }

    /// Contract: fewer than 32 seeds is not evaluated, even when every digest is equal. Oracle:
    /// the verdict at the boundary (31 vs 32). Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn fewer_than_thirty_two_seeds_is_not_evaluated() {
        assert_eq!(sensitivity(&digests(1, 31)), Sensitivity::NotEvaluated);
        assert_eq!(sensitivity(&digests(1, 0)), Sensitivity::NotEvaluated);
        assert_eq!(sensitivity(&digests(1, SENSITIVITY_MIN_SEEDS)), Sensitivity::Insensitive);
    }

    /// Contract: a scenario whose events do not depend on the seed but whose row offsets do (every
    /// event time moves with the seed) has 32 distinct full digests and one semantic digest, so
    /// the sensitivity gate fails it; the same scenario with a seed-dependent event detail passes.
    /// Oracle: the digests and the gate verdict over 32 synthetic seeds. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_scenario_whose_rows_move_but_whose_events_do_not_fails_the_sensitivity_gate() {
        let trace = |seed: u64, detail: &str| {
            [
                event(seed * 1_000, EventOrigin::Driver, "row-begin", "0"),
                event(seed * 1_000 + 7, EventOrigin::Scenario, "applied", detail),
                event(seed * 1_000 + 9, EventOrigin::Driver, "row-end", "0"),
                event(seed * 1_000 + 11, EventOrigin::Scenario, "final-state", "s"),
            ]
        };
        let seeds = 0..SENSITIVITY_MIN_SEEDS as u64;

        let rows_only: Vec<[TraceEvent; 4]> = seeds.clone().map(|s| trace(s, "a")).collect();
        let semantic: Vec<TraceDigest> = rows_only.iter().map(|t| semantic_digest(t)).collect();
        let full: std::collections::BTreeSet<TraceDigest> =
            rows_only.iter().map(|t| full_digest(t)).collect();
        assert_eq!(full.len(), SENSITIVITY_MIN_SEEDS, "the row offsets move every full digest");
        assert_eq!(sensitivity(&semantic), Sensitivity::Insensitive, "events ignore the seed");

        let seed_shaped: Vec<TraceDigest> =
            seeds.map(|s| semantic_digest(&trace(s, &format!("a{}", s % 2)))).collect();
        assert_eq!(sensitivity(&seed_shaped), Sensitivity::Sensitive, "events follow the seed");
    }

    /// Contract: a trace digest prints and parses as 64 lowercase hex characters and nothing
    /// else. Oracle: the round trip and the rejections. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_trace_digest_prints_as_sixty_four_lowercase_hex_characters_and_parses_back() {
        let mut bytes = [0_u8; 32];
        bytes[0] = 0xab;
        bytes[31] = 0x0f;
        let digest = TraceDigest(bytes);

        let text = digest.to_string();

        assert_eq!(text.len(), 64);
        assert!(text.starts_with("ab"), "most significant byte first; got {text}");
        assert!(text.ends_with("0f"), "zero-padded; got {text}");
        assert_eq!(text.parse::<TraceDigest>(), Ok(digest));
        assert!(text.to_uppercase().parse::<TraceDigest>().is_err(), "uppercase is rejected");
        assert!(text[..63].parse::<TraceDigest>().is_err(), "a short digest is rejected");
        assert!(format!("{text}0").parse::<TraceDigest>().is_err(), "a long digest is rejected");
        assert!("zz".repeat(32).parse::<TraceDigest>().is_err(), "non-hex is rejected");
    }
}
