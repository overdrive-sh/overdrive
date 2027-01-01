//! The guest's exit line (feature `restart-history-across-replacement`, D18, ADR-0444; feature-delta
//! section 3.4c "Wire" and "Accepted domain"): `EXIT <exited|signaled> <n> <none|term|kill>`, its
//! `Display` / `FromStr` round trip over every `(GuestEnd, StopDelivery)`, the accepted domain
//! (`code` in `0..=255`, `signal` in `1..=64`) and the rejection of every other line, which the
//! host reads as no report.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `tests/acceptance.rs`: it needs `BeaconMessage::Exit { end: GuestEnd, stop:
//! StopDelivery }` (the in-place replacement of `Exit { status: i32 }`), whose `Display` and
//! `FromStr` are the wire. The activating step moves this file up one directory, adds its `mod` line
//! and runs it RED first.
//!
//! CONTRACT_SHAPE: pure-function (proptest). Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use overdrive_core::traits::exit_report::{GuestEnd, GuestSignal, StopDelivery};
use overdrive_core::vm::beacon::BeaconMessage;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn stop_word(stop: StopDelivery) -> &'static str {
    match stop {
        StopDelivery::NotDelivered => "none",
        StopDelivery::TermDelivered => "term",
        StopDelivery::KillDelivered => "kill",
    }
}

fn stop() -> impl Strategy<Value = StopDelivery> {
    prop::sample::select(vec![
        StopDelivery::NotDelivered,
        StopDelivery::TermDelivered,
        StopDelivery::KillDelivered,
    ])
}

fn end() -> impl Strategy<Value = GuestEnd> {
    prop_oneof![
        any::<u8>().prop_map(|code| GuestEnd::Exited { code }),
        (1u8..=64).prop_map(|n| GuestEnd::Signaled {
            signal: n.to_string().parse::<GuestSignal>().expect("in the domain")
        }),
    ]
}

proptest! {
    #![proptest_config(config())]

    /// The line is exactly the pinned text, and parsing it returns the message: `Display` and
    /// `FromStr` are exact inverses over every `(GuestEnd, StopDelivery)`.
    #[test]
    fn the_exit_line_round_trips_over_every_end_and_delivery(end in end(), stop in stop()) {
        let message = BeaconMessage::Exit { end, stop };
        let expected = match end {
            GuestEnd::Exited { code } => format!("EXIT exited {code} {}", stop_word(stop)),
            GuestEnd::Signaled { signal } => format!("EXIT signaled {signal} {}", stop_word(stop)),
        };
        prop_assert_eq!(message.to_string(), expected.clone());
        prop_assert_eq!(expected.parse::<BeaconMessage>().expect("parses"), message);
    }

    /// A code above 255, a signal of 0 or above 64, and every malformed line are not an exit
    /// report: the parse fails, so the host reads the line as no report.
    #[test]
    fn an_out_of_domain_or_malformed_exit_line_is_not_a_report(
        line in prop_oneof![
            (256u32..=100_000, stop()).prop_map(|(c, s)| format!("EXIT exited {c} {}", stop_word(s))),
            (prop_oneof![Just(0u32), 65u32..=1_000], stop())
                .prop_map(|(n, s)| format!("EXIT signaled {n} {}", stop_word(s))),
            (any::<u8>()).prop_map(|c| format!("EXIT exited {c} maybe")),
            (any::<u8>()).prop_map(|c| format!("EXIT exited -{c} none")),
            (any::<u8>()).prop_map(|c| format!("EXIT exited {c}")),
            (any::<u8>()).prop_map(|c| format!("EXIT {c}")),
            Just("EXIT".to_owned()),
            Just("EXIT exited x none".to_owned()),
            Just("EXIT exited 0 none extra".to_owned()),
            Just("EXIT killed 9 none".to_owned()),
        ]
    ) {
        prop_assert!(line.parse::<BeaconMessage>().is_err(), "`{line}` parsed");
    }
}

/// The boundary values of the domain are accepted: code 0 and 255, signal 1 and 64.
#[test]
fn the_boundary_of_the_domain_is_accepted() {
    for line in ["EXIT exited 0 none", "EXIT exited 255 kill", "EXIT signaled 1 none", "EXIT signaled 64 term"] {
        line.parse::<BeaconMessage>().unwrap_or_else(|e| panic!("`{line}` refused: {e}"));
    }
}
