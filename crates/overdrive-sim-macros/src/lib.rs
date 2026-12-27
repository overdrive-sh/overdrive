//! The derives that bind a DST effect vocabulary to a Quint spec (ADR-0422).
//!
//! `SpecEffect` reads the `.qnt` file named by its `#[spec(file = ...)]` while it expands and
//! checks every action, wrapper, projection and bound it names against the file's text; `SpecSelect`
//! and `SpecState` describe the data an effect carries. The expansions name `::overdrive_sim::spec`.
//! This crate links nothing from `overdrive-*`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use syn::{DeriveInput, parse_macro_input};

mod effect;
mod qnt;
mod select;
mod state;

type Expansion = fn(&DeriveInput) -> syn::Result<TokenStream2>;

fn expand(input: TokenStream, expansion: Expansion) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expansion(&input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Implements `overdrive_sim::spec::SpecEffect` for an enum from its `#[spec(...)]` attributes.
#[proc_macro_derive(SpecEffect, attributes(spec))]
pub fn derive_spec_effect(input: TokenStream) -> TokenStream {
    expand(input, effect::expand)
}

/// Implements `overdrive_sim::spec::SpecSelect` for a fieldless enum.
#[proc_macro_derive(SpecSelect, attributes(spec))]
pub fn derive_spec_select(input: TokenStream) -> TokenStream {
    expand(input, select::expand)
}

/// Implements `overdrive_sim::spec::SpecState` for a fieldless enum.
#[proc_macro_derive(SpecState, attributes(spec))]
pub fn derive_spec_state(input: TokenStream) -> TokenStream {
    expand(input, state::expand)
}
