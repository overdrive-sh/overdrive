//! Compile-fail fixture `select_shape`: a `SpecSelect` variant carries no `#[spec]` form (M12).
//!
//! One cause only; every other part of the binding is valid against the real
//! volume spec.
#![allow(dead_code)]
use overdrive_sim::spec::SpecSelect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecSelect)]
pub enum LaunchClaim {
    #[spec(then("LaunchCheck"))]
    Free,
    #[spec(none)]
    HeldDead,
    Unmapped,
}

fn main() {}
