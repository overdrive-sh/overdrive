//! Compile-fail fixture `variant_mixed_attribute`: one `#[spec(...)]` mixes the `action` and `derived` forms (M7).
//!
//! One cause only; every other part of the binding is valid against the real
//! volume spec. `variant_mixed` covers the same rule across two attributes.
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

/// A named derivation, so the default-`Stateless` check cannot also fire.
#[derive(Default)]
pub struct Scripted;

#[derive(Clone, Debug, PartialEq, SpecEffect)]
#[spec(
    file = "specs/quint/node-local-volume/vol_trace.qnt",
    owner = "node_volume",
    trace = "vol_trace",
    start = "start_trace",
    projection = "vol_projects",
    state = Claim,
    derivation = Scripted,
    ordinal(bound = "TRACE_NA"),
    budget(bound = "TRACE_FB")
)]
pub enum Effect {
    #[spec(action = "Declare", derived)]
    Both,
}

fn main() {}
