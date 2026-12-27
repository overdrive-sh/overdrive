//! Compile-fail fixture `state_shape`: `SpecState` variants carry differing argument counts (M13).
//!
//! One cause only; every other part of the binding is valid against the real
//! volume spec.
#![allow(dead_code)]
use overdrive_sim::spec::SpecState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecState)]
pub enum Claim {
    #[spec(args(false, false))]
    NotFound,
    #[spec(args(true))]
    Free,
}

fn main() {}
