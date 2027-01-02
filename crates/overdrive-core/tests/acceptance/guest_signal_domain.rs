//! The accepted domain of a signal the guest reports (feature `restart-history-across-replacement`,
//! D18, ADR-0444; feature-delta section 3.4c "Accepted domain (X-2)"): a validated `u8` accepting
//! exactly `1..=64`, whose `Display`, `FromStr` and serde forms are exact inverses over the domain
//! and which refuses every other text, including `0`, `65`, a signed or non-numeric field.
//!
//! CONTRACT_SHAPE: pure-function (proptest). `GuestSignal` is final in the scaffold (its domain is a
//! pinned wire contract), so every property here is a GUARD. The wire line that carries it
//! (`EXIT <exited|signaled> <n> <none|term|kill>`) needs `BeaconMessage::Exit`'s in-place layout
//! change and is authored under `pending_owner_api/exit_wire.rs`.
//!
//! The one validating constructor is `TryFrom<u8>`; its error is `OutOfRange(n)` with the number, and
//! the parse error of non-numeric text is `NotANumber`, which carries no text (feature-delta
//! section 3.7.7).
//!
//! Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use overdrive_core::traits::exit_report::{GuestSignal, GuestSignalError};
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

proptest! {
    #![proptest_config(config())]

    /// Every signal in `1..=64` round-trips through its text and through serde, and prints as its
    /// canonical decimal.
    #[test]
    fn a_guest_signal_in_the_domain_round_trips_through_display_and_serde(n in 1u8..=64) {
        let signal: GuestSignal = n.to_string().parse().expect("in the domain");
        prop_assert_eq!(signal.get(), n);
        prop_assert_eq!(signal.to_string(), n.to_string());
        let json = serde_json::to_string(&signal).expect("serialises");
        prop_assert_eq!(&json, &n.to_string());
        let back: GuestSignal = serde_json::from_str(&json).expect("deserialises");
        prop_assert_eq!(back, signal);
    }

    /// Every number outside `1..=64` is refused: `FromStr` and serde both, so the wire never
    /// yields a signal the kernel cannot deliver.
    #[test]
    fn a_number_outside_one_to_sixty_four_is_not_a_guest_signal(n in prop_oneof![Just(0u16), 65u16..=999]) {
        prop_assert!(n.to_string().parse::<GuestSignal>().is_err(), "{n} parsed");
        prop_assert!(serde_json::from_str::<GuestSignal>(&n.to_string()).is_err(), "{n} deserialised");
    }

    /// A signed, spaced, non-numeric or empty field is not a signal.
    #[test]
    fn a_non_numeric_or_signed_field_is_not_a_guest_signal(
        text in prop_oneof![
            Just(String::new()),
            "[+-][0-9]{1,2}",
            "[ \t][0-9]{1,2}",
            "[0-9]{1,2}[ \t]",
            "[a-zA-Z]{1,6}",
            "[0-9]{1,2}[a-z]{1,2}",
        ]
    ) {
        prop_assert!(text.parse::<GuestSignal>().is_err(), "`{text}` parsed");
    }

    /// `TryFrom<u8>` accepts exactly `1..=64`, names the refused number, and `get` returns the
    /// number it was built from.
    #[test]
    fn the_one_validating_constructor_accepts_the_domain_and_names_a_refused_number(n in any::<u8>()) {
        match GuestSignal::try_from(n) {
            Ok(signal) => {
                prop_assert!((1..=64).contains(&n), "{n} was accepted");
                prop_assert_eq!(signal.get(), n);
            }
            Err(error) => {
                prop_assert!(!(1..=64).contains(&n), "{n} was refused");
                prop_assert_eq!(error, GuestSignalError::OutOfRange(u64::from(n)));
            }
        }
    }

    /// Non-numeric text is refused as `NotANumber`, and the error never echoes the text, because the
    /// text is authored by the guest. An out-of-range number is `OutOfRange` with the parsed number.
    #[test]
    fn a_refusal_of_text_never_echoes_the_text(text in "[A-Z]{8}", n in 65u64..=9_999) {
        let error = text.parse::<GuestSignal>().expect_err("not a number");
        prop_assert_eq!(&error, &GuestSignalError::NotANumber);
        prop_assert!(!error.to_string().contains(&text), "the error echoes the guest's text");
        prop_assert_eq!(
            n.to_string().parse::<GuestSignal>().expect_err("outside the domain"),
            GuestSignalError::OutOfRange(n)
        );
    }
}
