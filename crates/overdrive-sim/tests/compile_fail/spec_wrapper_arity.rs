//! Compile-fail fixture `wrapper_arity`: `t_Pair` declares one parameter where `Pair` declares two (M14).
//!
//! One cause only; every other part of the binding is valid against the
//! fixture-only spec files.
#![allow(dead_code)]
//!
//! Bound to the fixture-only `qnt/wrapper_fixture.qnt` (a trace file importing `qnt/wrapper_owner.qnt`): the real specs'
//! wrappers are all correct, so this cause has no real-spec producer.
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
    file = "crates/overdrive-sim/tests/compile_fail/qnt/wrapper_fixture.qnt",
    owner = "wrapper_owner",
    trace = "wrapper_trace",
    start = "start_trace",
    projection = "wrapper_projects",
    state = Reading
)]
pub enum Effect {
    #[spec(action = "Pair", args(a, b))]
    Paired { a: u32, b: u32 },
}

fn main() {}
