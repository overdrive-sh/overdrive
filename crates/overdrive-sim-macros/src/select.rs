//! `#[derive(SpecSelect)]`: a fieldless enum whose variant picks the actions an effect performs.

use proc_macro2::TokenStream;
use quote::quote;
use syn::meta::ParseNestedMeta;
use syn::{Data, DeriveInput, Error, Fields, Ident, LitStr, Token, Variant, parenthesized};

/// One `then("<action>" [, budget] [, bare])` of a variant.
struct Selected {
    name: LitStr,
    budget: bool,
    bare: bool,
}

impl Selected {
    fn tokens(&self) -> TokenStream {
        let (name, budget, bare) = (&self.name, self.budget, self.bare);
        quote! { ::overdrive_sim::spec::SelectedAction { name: #name, budget: #budget, bare: #bare } }
    }
}

pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(
            &input.ident,
            "`#[derive(SpecSelect)]` applies to fieldless enums only",
        ));
    };
    if data.variants.is_empty() {
        return Err(Error::new_spanned(
            &input.ident,
            "`#[derive(SpecSelect)]` needs at least one variant, each with a `#[spec(...)]` form",
        ));
    }
    let mut arms = Vec::new();
    let mut every = Vec::new();
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(Error::new_spanned(
                variant,
                format!(
                    "variant `{}` has fields: `#[derive(SpecSelect)]` applies to fieldless enums only",
                    variant.ident
                ),
            ));
        }
        let entries: Vec<TokenStream> = read_form(variant)?.iter().map(Selected::tokens).collect();
        let name = &variant.ident;
        arms.push(quote! { Self::#name => &[#(#entries),*] });
        every.extend(entries);
    }
    let ident = &input.ident;
    let selected = quote! { match self { #(#arms),* } };
    Ok(quote! {
        impl ::overdrive_sim::spec::SpecSelect for #ident {
            const ACTIONS: &'static [::overdrive_sim::spec::SelectedAction] = &[#(#every),*];

            fn selected(&self) -> &'static [::overdrive_sim::spec::SelectedAction] {
                #selected
            }
        }
    })
}

fn read_form(variant: &Variant) -> syn::Result<Vec<Selected>> {
    let name = &variant.ident;
    let mut specs = variant.attrs.iter().filter(|attr| attr.path().is_ident("spec"));
    let Some(attr) = specs.next() else {
        return Err(Error::new_spanned(
            name,
            format!(
                "variant `{name}` has no `#[spec(...)]` form: expected `then(\"<action>\", ...)` or `none`"
            ),
        ));
    };
    if let Some(extra) = specs.next() {
        return Err(Error::new_spanned(
            extra,
            format!("variant `{name}` has more than one `#[spec(...)]`: give it one form"),
        ));
    }
    let mut actions = Vec::new();
    let mut none = false;
    attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("none") {
            none = true;
            Ok(())
        } else if meta.path.is_ident("then") {
            actions.push(read_then(&meta)?);
            Ok(())
        } else {
            Err(meta.error(format!(
                "variant `{name}`: unknown form, expected `then(\"<action>\", ...)` or `none`"
            )))
        }
    })?;
    if none && !actions.is_empty() {
        return Err(Error::new_spanned(
            attr,
            format!("variant `{name}`: `none` cannot be combined with `then(...)`"),
        ));
    }
    if !none && actions.is_empty() {
        return Err(Error::new_spanned(
            attr,
            format!("variant `{name}` has no form: expected `then(\"<action>\", ...)` or `none`"),
        ));
    }
    Ok(actions)
}

fn read_then(meta: &ParseNestedMeta<'_>) -> syn::Result<Selected> {
    let content;
    parenthesized!(content in meta.input);
    let mut selected = Selected { name: content.parse()?, budget: false, bare: false };
    while content.parse::<Option<Token![,]>>()?.is_some() && !content.is_empty() {
        let flag: Ident = content.parse()?;
        match flag.to_string().as_str() {
            "budget" => selected.budget = true,
            "bare" => selected.bare = true,
            other => {
                return Err(Error::new_spanned(
                    &flag,
                    format!("unknown flag `{other}` of `then(...)`: expected `budget` or `bare`"),
                ));
            }
        }
    }
    Ok(selected)
}
