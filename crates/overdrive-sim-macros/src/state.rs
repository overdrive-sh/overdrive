//! `#[derive(SpecState)]`: a fieldless enum whose variants are the projection's arguments.

use proc_macro2::TokenStream;
use quote::quote;
use syn::punctuated::Punctuated;
use syn::{Data, DeriveInput, Error, Fields, Lit, Token, Variant};

pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(
            &input.ident,
            "`#[derive(SpecState)]` applies to fieldless enums only",
        ));
    };
    if data.variants.is_empty() {
        return Err(Error::new_spanned(
            &input.ident,
            "`#[derive(SpecState)]` needs at least one variant, each with `#[spec(args(<literal>, ...))]`",
        ));
    }
    let mut arms = Vec::new();
    let mut arity: Option<(usize, &Variant)> = None;
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(Error::new_spanned(
                variant,
                format!(
                    "variant `{}` has fields: `#[derive(SpecState)]` applies to fieldless enums only",
                    variant.ident
                ),
            ));
        }
        let args = read_args(variant)?;
        match arity {
            Some((expected, first)) if expected != args.len() => {
                return Err(Error::new_spanned(
                    variant,
                    format!(
                        "`SpecState` variants must carry the same number of arguments: `{}` has {} but `{}` has {}",
                        first.ident,
                        expected,
                        variant.ident,
                        args.len()
                    ),
                ));
            }
            Some(_) => {}
            None => arity = Some((args.len(), variant)),
        }
        let name = &variant.ident;
        arms.push(quote! { Self::#name => ::std::vec![#(#args),*] });
    }
    let ident = &input.ident;
    let count = arity.map_or(0, |(count, _)| count);
    let args = quote! { match self { #(#arms),* } };
    Ok(quote! {
        impl ::overdrive_sim::spec::SpecState for #ident {
            const ARITY: usize = #count;

            fn args(&self) -> ::std::vec::Vec<::overdrive_sim::spec::Arg> {
                #args
            }
        }
    })
}

/// The `Arg` expressions of the variant's `#[spec(args(<literal>, ...))]`.
fn read_args(variant: &Variant) -> syn::Result<Vec<TokenStream>> {
    let name = &variant.ident;
    let mut specs = variant.attrs.iter().filter(|attr| attr.path().is_ident("spec"));
    let Some(attr) = specs.next() else {
        return Err(Error::new_spanned(
            name,
            format!("variant `{name}` has no `#[spec(args(<literal>, ...))]`"),
        ));
    };
    if let Some(extra) = specs.next() {
        return Err(Error::new_spanned(
            extra,
            format!("variant `{name}` has more than one `#[spec(...)]`: give it one `args(...)`"),
        ));
    }
    let mut args = None;
    attr.parse_nested_meta(|meta| {
        if !meta.path.is_ident("args") || args.is_some() {
            return Err(
                meta.error(format!("variant `{name}`: expected a single `args(<literal>, ...)`"))
            );
        }
        let content;
        syn::parenthesized!(content in meta.input);
        let literals = Punctuated::<Lit, Token![,]>::parse_terminated(&content)?;
        args = Some(literals.iter().map(argument).collect::<syn::Result<Vec<_>>>()?);
        Ok(())
    })?;
    args.ok_or_else(|| {
        Error::new_spanned(attr, format!("variant `{name}` has no `args(<literal>, ...)`"))
    })
}

fn argument(literal: &Lit) -> syn::Result<TokenStream> {
    match literal {
        Lit::Bool(flag) => Ok(quote! { ::overdrive_sim::spec::Arg::Bool(#flag) }),
        Lit::Int(number) => {
            let value: u64 = number.base10_parse()?;
            Ok(quote! { ::overdrive_sim::spec::Arg::Int(#value) })
        }
        other => Err(Error::new_spanned(
            other,
            "a `SpecState` argument is `true`, `false` or an integer literal",
        )),
    }
}
