//! Compile-fail fixture `state_no_variants`: a `SpecState` enum with no variants (M13).
//!
//! One cause only.
#![allow(dead_code)]
use overdrive_sim::spec::SpecState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecState)]
pub enum Claim {}

fn main() {}
