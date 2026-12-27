//! Compile-fail fixture `module_missing`: `owner` is not a module declared in the owner file the trace file imports it from (M2).
//!
//! One cause only; every other part of the binding is valid.
#![allow(dead_code)]
//!
//! Bound to the fixture-only `qnt/module_missing_fixture.qnt` (a trace file importing
//! `absent_owner` from `qnt/wrapper_owner.qnt`, which declares no such module): the real
//! trace files import owners that exist, so this cause has no real-spec producer.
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
    file = "crates/overdrive-sim/tests/compile_fail/qnt/module_missing_fixture.qnt",
    owner = "absent_owner",
    trace = "module_missing_trace",
    start = "start_trace",
    projection = "wrapper_projects",
    state = Reading
)]
pub enum Effect {
    #[spec(action = "Solo", args(a))]
    Soloed { a: u32 },
}

fn main() {}
