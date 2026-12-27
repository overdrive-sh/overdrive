//! Compile-fail fixture `select_no_variants`: a `SpecSelect` enum with no variants (M12).
//!
//! One cause only.
#![allow(dead_code)]
use overdrive_sim::spec::SpecSelect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecSelect)]
pub enum LaunchClaim {}

fn main() {}
