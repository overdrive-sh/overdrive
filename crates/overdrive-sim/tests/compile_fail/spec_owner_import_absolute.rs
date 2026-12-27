//! Compile-fail fixture `owner_import_absolute`: the trace file imports `owner` from a path that is not relative (M15).
//!
//! One cause only; every other part of the binding is valid.
#![allow(dead_code)]
//!
//! Bound to the fixture-only `qnt/owner_import_absolute_fixture.qnt`: the real trace
//! files all import their owner once by a relative path, so this cause has no
//! real-spec producer.
use overdrive_sim::spec::{SpecEffect, SpecState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecState)]
pub enum Reading {
    #[spec(args(0))]
    Zero,
    #[spec(args(1))]
    One,
}

#[derive(Clone, Debug, PartialEq, SpecEffect)]
#[spec(
    file = "crates/overdrive-sim/tests/compile_fail/qnt/owner_import_absolute_fixture.qnt",
    owner = "wrapper_owner",
    trace = "owner_import_absolute_trace",
    start = "start_trace",
    projection = "wrapper_projects",
    state = Reading
)]
pub enum Effect {
    #[spec(action = "Solo", args(a))]
    Soloed { a: u32 },
}

fn main() {}
