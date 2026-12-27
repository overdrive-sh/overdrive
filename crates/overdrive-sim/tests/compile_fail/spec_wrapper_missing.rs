//! Compile-fail fixture `wrapper_missing`: `OpStop` is an owner action with no `t_OpStop` wrapper in `vol_trace` (M14).
//!
//! One cause only; every other part of the binding is valid against the real
//! volume spec.
#![allow(dead_code)]
use overdrive_sim::spec::{SpecEffect, SpecState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecState)]
pub enum Claim {
    #[spec(args(false, false))]
    NotFound,
    #[spec(args(true, false))]
    Free,
    #[spec(args(true, true))]
    Held,
}

#[derive(Clone, Debug, PartialEq, SpecEffect)]
#[spec(
    file = "specs/quint/node-local-volume/node_volume.qnt",
    owner = "node_volume",
    trace = "vol_trace",
    start = "start_trace",
    projection = "vol_projects",
    state = Claim,
    ordinal(bound = "TRACE_NA"),
    budget(bound = "TRACE_FB")
)]
pub enum Effect {
    #[spec(action = "OpStop")]
    Stopped,
}

fn main() {}
