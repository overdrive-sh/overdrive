//! `#[derive(SpecEffect)]`: an effect vocabulary bound to a Quint spec.
//!
//! The derive reads the spec file while it expands and checks every name the attributes use
//! against the file's text (feature `dst-seed-exploration`, "What the derives reject"); a
//! failed check is a compile error, never a guess.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use proc_macro2::TokenStream;
use quote::quote;
use syn::meta::ParseNestedMeta;
use syn::{Attribute, Data, DeriveInput, Error, Fields, Ident, LitStr, Type, Variant};

use crate::qnt::{Decl, Kind, Module, Spec, WrapperFault};

/// The enum-level `#[spec(...)]`.
struct Binding {
    file: LitStr,
    owner: LitStr,
    trace: LitStr,
    start: LitStr,
    projection: LitStr,
    state: Type,
    derivation: Option<Type>,
    ordinal: Option<LitStr>,
    budget: Option<LitStr>,
    bounds: Vec<LitStr>,
}

/// The keys of the enum-level `#[spec(...)]` as they are read, before the required ones are
/// checked.
#[derive(Default)]
struct Keys {
    file: Option<LitStr>,
    owner: Option<LitStr>,
    trace: Option<LitStr>,
    start: Option<LitStr>,
    projection: Option<LitStr>,
    state: Option<Type>,
    derivation: Option<Type>,
    ordinal: Option<LitStr>,
    budget: Option<LitStr>,
    bounds: Option<Vec<LitStr>>,
}

fn key_of(meta: &ParseNestedMeta<'_>) -> String {
    meta.path.get_ident().map(ToString::to_string).unwrap_or_default()
}

/// Store `value` in `slot`; a key given twice is an error.
fn put<T>(slot: &mut Option<T>, value: T, meta: &ParseNestedMeta<'_>) -> syn::Result<()> {
    if slot.is_some() {
        return Err(meta.error(format!("duplicate key `{}` in `#[spec(...)]`", key_of(meta))));
    }
    *slot = Some(value);
    Ok(())
}

impl Keys {
    fn read(&mut self, meta: &ParseNestedMeta<'_>) -> syn::Result<()> {
        let key = key_of(meta);
        match key.as_str() {
            "file" => put(&mut self.file, meta.value()?.parse()?, meta),
            "owner" => put(&mut self.owner, meta.value()?.parse()?, meta),
            "trace" => put(&mut self.trace, meta.value()?.parse()?, meta),
            "start" => put(&mut self.start, meta.value()?.parse()?, meta),
            "projection" => put(&mut self.projection, meta.value()?.parse()?, meta),
            "state" => put(&mut self.state, meta.value()?.parse()?, meta),
            "derivation" => put(&mut self.derivation, meta.value()?.parse()?, meta),
            "ordinal" => put(&mut self.ordinal, read_bound(meta)?, meta),
            "budget" => put(&mut self.budget, read_bound(meta)?, meta),
            "bounds" => put(&mut self.bounds, read_bounds(meta)?, meta),
            _ => Err(meta.error(format!("unknown key `{key}` in `#[spec(...)]`"))),
        }
    }

    fn finish(self, attr: &Attribute) -> syn::Result<Binding> {
        fn require<T>(slot: Option<T>, key: &str, attr: &Attribute) -> syn::Result<T> {
            slot.ok_or_else(|| {
                Error::new_spanned(attr, format!("`#[spec(...)]` requires the key `{key}`"))
            })
        }
        Ok(Binding {
            file: require(self.file, "file", attr)?,
            owner: require(self.owner, "owner", attr)?,
            trace: require(self.trace, "trace", attr)?,
            start: require(self.start, "start", attr)?,
            projection: require(self.projection, "projection", attr)?,
            state: require(self.state, "state", attr)?,
            derivation: self.derivation,
            ordinal: self.ordinal,
            budget: self.budget,
            bounds: self.bounds.unwrap_or_default(),
        })
    }
}

/// `ordinal(bound = "<val>")` and `budget(bound = "<val>")`.
fn read_bound(meta: &ParseNestedMeta<'_>) -> syn::Result<LitStr> {
    let key = key_of(meta);
    let mut bound = None;
    meta.parse_nested_meta(|inner| {
        if !inner.path.is_ident("bound") {
            return Err(inner.error(format!("`{key}(...)` takes only `bound = \"<val>\"`")));
        }
        put(&mut bound, inner.value()?.parse()?, &inner)
    })?;
    bound.ok_or_else(|| meta.error(format!("`{key}(...)` requires `bound = \"<val>\"`")))
}

/// `bounds("<val>", ...)`.
fn read_bounds(meta: &ParseNestedMeta<'_>) -> syn::Result<Vec<LitStr>> {
    let content;
    syn::parenthesized!(content in meta.input);
    let names = content.parse_terminated(<LitStr as syn::parse::Parse>::parse, syn::Token![,])?;
    Ok(names.into_iter().collect())
}

fn read_binding(input: &DeriveInput) -> syn::Result<Binding> {
    let mut specs = input.attrs.iter().filter(|attr| attr.path().is_ident("spec"));
    let Some(attr) = specs.next() else {
        return Err(Error::new_spanned(
            &input.ident,
            "`#[derive(SpecEffect)]` requires an enum-level `#[spec(file = ..., owner = ..., ...)]`",
        ));
    };
    if let Some(extra) = specs.next() {
        return Err(Error::new_spanned(
            extra,
            "duplicate `#[spec(...)]`: the enum has exactly one binding attribute",
        ));
    }
    let mut keys = Keys::default();
    attr.parse_nested_meta(|meta| keys.read(&meta))?;
    keys.finish(attr)
}

/// The spec file as the derive reads it.
struct Source {
    file: String,
    absolute: PathBuf,
    owner: Module,
    trace: Module,
}

fn repository_root() -> Result<PathBuf, String> {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| {
        "`CARGO_MANIFEST_DIR` is not set, so `file` cannot be resolved".to_owned()
    })?;
    PathBuf::from(manifest)
        .ancestors()
        .find(|dir| dir.join("specs/quint").is_dir())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            "no `specs/quint` directory above the compiling crate's manifest directory, so \
             `file` cannot be resolved"
                .to_owned()
        })
}

fn module_named(spec: &Spec, name: &LitStr, key: &str, file: &str) -> syn::Result<Module> {
    spec.module(&name.value()).cloned().ok_or_else(|| {
        Error::new_spanned(
            name,
            format!("`{key}` names module `{}`, which is not declared in `{file}`", name.value()),
        )
    })
}

fn load(binding: &Binding) -> syn::Result<Source> {
    let file = binding.file.value();
    let root = repository_root().map_err(|reason| Error::new_spanned(&binding.file, reason))?;
    let absolute = root.join(&file);
    let text = std::fs::read_to_string(&absolute).map_err(|error| {
        let reason = if error.kind() == std::io::ErrorKind::NotFound {
            "no such file under the repository root".to_owned()
        } else {
            error.kind().to_string()
        };
        Error::new_spanned(
            &binding.file,
            format!("spec file `{file}` named by `file` cannot be read: {reason}"),
        )
    })?;
    let spec = Spec::read(&text).map_err(|reason| {
        Error::new_spanned(
            &binding.file,
            format!("spec file `{file}` cannot be read by the derive: {reason}"),
        )
    })?;
    Ok(Source {
        owner: module_named(&spec, &binding.owner, "owner", &file)?,
        trace: module_named(&spec, &binding.trace, "trace", &file)?,
        file,
        absolute,
    })
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Source {
    /// The value of the `val` the bound `name` names, looked up in `trace` then `owner`.
    fn bound(&self, name: &LitStr, key: &str) -> syn::Result<u64> {
        let wanted = name.value();
        let found = [&self.trace, &self.owner]
            .into_iter()
            .find_map(|module| module.find(Kind::Val, &wanted).map(|decl| (module, decl)));
        let Some((module, decl)) = found else {
            return Err(Error::new_spanned(
                name,
                format!(
                    "`{key}` names `{wanted}`, which is not a `val` declared in module `{}` or `{}` of `{}`",
                    self.trace.name, self.owner.name, self.file
                ),
            ));
        };
        decl.integer().ok_or_else(|| {
            Error::new_spanned(
                name,
                format!(
                    "`{key}` names `{wanted}`, a `val` of module `{}` of `{}` whose body `{}` is not an integer literal",
                    module.name,
                    self.file,
                    one_line(&decl.body)
                ),
            )
        })
    }

    /// `name` called with `arguments` arguments is an action `owner` declares.
    fn owner_action(&self, variant: &Ident, name: &LitStr, arguments: usize) -> syn::Result<&Decl> {
        let wanted = name.value();
        let Some(action) = self.owner.find(Kind::Action, &wanted) else {
            return Err(Error::new_spanned(
                name,
                format!(
                    "variant `{variant}`: `action = \"{wanted}\"` names no action declared in module `{}` of `{}`",
                    self.owner.name, self.file
                ),
            ));
        };
        if action.params.len() != arguments {
            return Err(Error::new_spanned(
                name,
                format!(
                    "variant `{variant}`: action `{wanted}` declares {} parameter(s) in module `{}` of `{}` but is called with {arguments} argument(s)",
                    action.params.len(),
                    self.owner.name,
                    self.file
                ),
            ));
        }
        Ok(action)
    }

    /// The wrapper `t_<Name>` of an owner action is declared in `trace` and performs the action.
    fn check_wrapper(&self, variant: &Ident, name: &LitStr, action: &Decl) -> syn::Result<()> {
        let wanted = name.value();
        let (trace, file) = (&self.trace.name, &self.file);
        let reason = match self.trace.wrapper_fault(action) {
            None => return Ok(()),
            Some(WrapperFault::Missing) => {
                format!(
                    "variant `{variant}`: action `{wanted}` has no wrapper `t_{wanted}` in module `{trace}` of `{file}`"
                )
            }
            Some(WrapperFault::Arity { wrapper, owner }) => format!(
                "variant `{variant}`: wrapper `t_{wanted}` of module `{trace}` in `{file}` declares {wrapper} parameter(s) where `{wanted}` declares {owner}"
            ),
            Some(WrapperFault::MultiLine) => format!(
                "variant `{variant}`: wrapper `t_{wanted}` of module `{trace}` in `{file}` spans lines: the derive reads one-line wrappers only"
            ),
            Some(WrapperFault::Body) => format!(
                "variant `{variant}`: wrapper `t_{wanted}` of module `{trace}` in `{file}` is not the call of `{wanted}` on its own parameters in order"
            ),
        };
        Err(Error::new_spanned(name, reason))
    }
}

/// One `action = "<action>"` of a variant.
struct ActionRef {
    name: LitStr,
    args: Vec<Ident>,
    budget: bool,
}

/// A variant's `select = <field>`.
struct Select {
    field: Ident,
    args: Vec<Ident>,
}

enum Form {
    Actions(Vec<ActionRef>),
    Select(Select),
    Derived,
}

/// The keys of one `#[spec(...)]` of a variant.
#[derive(Default)]
struct Part {
    action: Option<LitStr>,
    select: Option<Ident>,
    args: Option<Vec<Ident>>,
    budget: bool,
    derived: bool,
}

impl Part {
    fn read(&mut self, meta: &ParseNestedMeta<'_>, variant: &Ident) -> syn::Result<()> {
        let key = key_of(meta);
        match key.as_str() {
            "action" => put(&mut self.action, meta.value()?.parse()?, meta),
            "select" => put(&mut self.select, meta.value()?.parse()?, meta),
            "args" => put(&mut self.args, read_idents(meta)?, meta),
            "budget" => {
                self.budget = true;
                Ok(())
            }
            "derived" => {
                self.derived = true;
                Ok(())
            }
            _ => {
                Err(meta
                    .error(format!("variant `{variant}`: unknown key `{key}` in `#[spec(...)]`")))
            }
        }
    }

    /// The form this attribute alone declares, with the names of the keys it combined when the
    /// grammar does not allow the combination.
    fn classify(self) -> Result<Form, Vec<&'static str>> {
        let args = self.args.unwrap_or_default();
        match (self.action, self.select, self.derived) {
            (Some(name), None, false) => {
                Ok(Form::Actions(vec![ActionRef { name, args, budget: self.budget }]))
            }
            (None, Some(field), false) if !self.budget => Ok(Form::Select(Select { field, args })),
            (None, None, true) if args.is_empty() && !self.budget => Ok(Form::Derived),
            (action, select, derived) => {
                let mut present = Vec::new();
                present.extend(action.map(|_| "action"));
                present.extend(select.map(|_| "select"));
                present.extend(derived.then_some("derived"));
                present.extend(self.budget.then_some("budget"));
                Err(present)
            }
        }
    }
}

/// `args(<field>, ...)`.
fn read_idents(meta: &ParseNestedMeta<'_>) -> syn::Result<Vec<Ident>> {
    let mut idents = Vec::new();
    meta.parse_nested_meta(|inner| {
        let ident = inner.path.get_ident().cloned();
        idents.push(ident.ok_or_else(|| inner.error("expected a field name"))?);
        Ok(())
    })?;
    Ok(idents)
}

fn read_form(variant: &Variant) -> syn::Result<Form> {
    let name = &variant.ident;
    let unmapped = || {
        format!(
            "variant `{name}` has no `#[spec(...)]` form: expected `action = \"<action>\"`, `select = <field>` or `derived`"
        )
    };
    let mut forms = Vec::new();
    for attr in variant.attrs.iter().filter(|attr| attr.path().is_ident("spec")) {
        let mut part = Part::default();
        attr.parse_nested_meta(|meta| part.read(&meta, name))?;
        match part.classify() {
            Ok(form) => forms.push(form),
            Err(present) if present.is_empty() => {
                return Err(Error::new_spanned(attr, unmapped()));
            }
            Err(present) => return Err(Error::new_spanned(attr, mixed(name, &present))),
        }
    }
    combine(name, forms, &unmapped())
}

fn mixed(name: &Ident, present: &[&str]) -> String {
    format!(
        "variant `{name}` mixes the forms `{}`: a variant has `action` forms, one `select`, or `derived`",
        present.join("`, `")
    )
}

const fn label(form: &Form) -> &'static str {
    match form {
        Form::Actions(_) => "action",
        Form::Select(_) => "select",
        Form::Derived => "derived",
    }
}

/// The forms of all of a variant's attributes as one.
fn combine(name: &Ident, forms: Vec<Form>, unmapped: &str) -> syn::Result<Form> {
    let mut actions = Vec::new();
    let mut single = None;
    let mut present = Vec::new();
    for form in forms {
        match form {
            Form::Actions(mut refs) => {
                if actions.is_empty() {
                    present.push("action");
                }
                actions.append(&mut refs);
            }
            other => {
                present.push(label(&other));
                single = Some(other);
            }
        }
    }
    match (actions.is_empty(), single) {
        (true, None) => Err(Error::new_spanned(name, unmapped)),
        (false, None) => Ok(Form::Actions(actions)),
        (true, Some(form)) if present.len() == 1 => Ok(form),
        _ => Err(Error::new_spanned(name, mixed(name, &present))),
    }
}

/// The integer values of the binding's bounds.
struct Bounds {
    ordinal: Option<(LitStr, u64)>,
    budget: Option<(LitStr, u64)>,
    others: Vec<(LitStr, u64)>,
}

impl Bounds {
    fn resolve(binding: &Binding, source: &Source) -> syn::Result<Self> {
        let named = |name: &LitStr, key: &str| source.bound(name, key).map(|v| (name.clone(), v));
        Ok(Self {
            ordinal: binding.ordinal.as_ref().map(|n| named(n, "ordinal")).transpose()?,
            budget: binding.budget.as_ref().map(|n| named(n, "budget")).transpose()?,
            others: binding
                .bounds
                .iter()
                .map(|name| named(name, "bounds"))
                .collect::<syn::Result<_>>()?,
        })
    }
}

fn bound_tokens((name, value): &(LitStr, u64)) -> TokenStream {
    quote! { ::overdrive_sim::spec::SpecBound { name: #name, value: #value } }
}

fn optional_bound(bound: Option<&(LitStr, u64)>) -> TokenStream {
    bound.map_or_else(
        || quote! { ::core::option::Option::None },
        |entry| {
            let bound = bound_tokens(entry);
            quote! { ::core::option::Option::Some(#bound) }
        },
    )
}

/// Check `start` and `projection` against `trace`; returns the projection's parameter count.
fn projection_arity(binding: &Binding, source: &Source) -> syn::Result<usize> {
    let (trace, file) = (&source.trace.name, &source.file);
    let start = &binding.start;
    let Some(action) = source.trace.find(Kind::Action, &start.value()) else {
        return Err(Error::new_spanned(
            start,
            format!(
                "`start` names action `{}`, which is not declared in module `{trace}` of `{file}`",
                start.value()
            ),
        ));
    };
    if !action.params.is_empty() {
        return Err(Error::new_spanned(
            start,
            format!(
                "action `{}` declares {} parameter(s) in module `{trace}` of `{file}` but a run calls it with 0 arguments",
                action.name,
                action.params.len()
            ),
        ));
    }
    let projection = &binding.projection;
    source
        .trace
        .find(Kind::Def, &projection.value())
        .map(|def| def.params.len())
        .ok_or_else(|| {
            Error::new_spanned(
                projection,
                format!(
                    "`projection` names `{}`, which is not a `def` declared in module `{trace}` of `{file}`",
                    projection.value()
                ),
            )
        })
}

/// The type of `field` when it is a field of the variant.
fn named_fields(variant: &Variant) -> BTreeMap<String, &Type> {
    match &variant.fields {
        Fields::Named(named) => named
            .named
            .iter()
            .filter_map(|field| field.ident.as_ref().map(|ident| (ident.to_string(), &field.ty)))
            .collect(),
        _ => BTreeMap::new(),
    }
}

/// The `Arg` expression of the field `field`, bound by reference in the arm.
fn argument(variant: &Ident, field: &Ident, ty: &Type) -> syn::Result<TokenStream> {
    let primitive = match ty {
        Type::Path(path) if path.qself.is_none() => path.path.get_ident().map(ToString::to_string),
        _ => None,
    };
    match primitive.as_deref() {
        Some("u64") => Ok(quote! { ::overdrive_sim::spec::Arg::Int(*#field) }),
        Some("u8" | "u16" | "u32") => {
            Ok(quote! { ::overdrive_sim::spec::Arg::Int(::core::primitive::u64::from(*#field)) })
        }
        Some("bool") => Ok(quote! { ::overdrive_sim::spec::Arg::Bool(*#field) }),
        _ => Err(Error::new_spanned(
            field,
            format!(
                "variant `{variant}`: `args({field})` names a field of type `{}`; an argument is a `u8`, `u16`, `u32`, `u64` or `bool`",
                quote!(#ty)
            ),
        )),
    }
}

fn arguments(
    variant: &Variant,
    fields: &BTreeMap<String, &Type>,
    args: &[Ident],
) -> syn::Result<Vec<TokenStream>> {
    args.iter()
        .map(|field| {
            let ty = fields.get(&field.to_string()).ok_or_else(|| {
                Error::new_spanned(
                    field,
                    format!(
                        "variant `{}`: `args({field})` names no field of the variant",
                        variant.ident
                    ),
                )
            })?;
            argument(&variant.ident, field, ty)
        })
        .collect()
}

/// The field names a match arm binds, once each, in order.
fn bindings<'a>(names: impl IntoIterator<Item = &'a Ident>) -> Vec<&'a Ident> {
    let mut seen = Vec::new();
    for name in names {
        if !seen.contains(&name) {
            seen.push(name);
        }
    }
    seen
}

/// A variant's `select = <field>` use, checked by an assertion in the expansion.
#[derive(Clone)]
struct SelectUse {
    variant: Ident,
    field: Ident,
    ty: Type,
    arguments: usize,
}

/// A variant's match arm of `calls`, and its select use when it has one.
struct Plan {
    arm: TokenStream,
    select: Option<SelectUse>,
}

struct Context<'a> {
    binding: &'a Binding,
    source: &'a Source,
    bounds: &'a Bounds,
}

impl Context<'_> {
    fn plan(&self, variant: &Variant) -> syn::Result<Plan> {
        let name = &variant.ident;
        match read_form(variant)? {
            Form::Derived if self.binding.derivation.is_some() => Ok(Plan {
                arm: quote! { Self::#name { .. } => ::core::option::Option::None },
                select: None,
            }),
            Form::Derived => Err(Error::new_spanned(
                name,
                format!(
                    "variant `{name}` is `derived` but the binding names no `derivation = <Type>`: the default `Stateless` derives no actions for it"
                ),
            )),
            Form::Actions(refs) => self.plan_actions(variant, &refs),
            Form::Select(select) => Self::plan_select(variant, &select),
        }
    }

    fn plan_actions(&self, variant: &Variant, refs: &[ActionRef]) -> syn::Result<Plan> {
        let name = &variant.ident;
        let fields = named_fields(variant);
        let mut calls = Vec::new();
        for call in refs {
            let action_name = call.name.value();
            if call.budget && self.bounds.budget.is_none() {
                return Err(Error::new_spanned(
                    &call.name,
                    format!(
                        "variant `{name}`: `budget` on action `{action_name}` needs `budget(bound = \"<val>\")` in the binding of `{}`",
                        self.source.file
                    ),
                ));
            }
            let action = self.source.owner_action(name, &call.name, call.args.len())?;
            self.source.check_wrapper(name, &call.name, action)?;
            let args = arguments(variant, &fields, &call.args)?;
            let (action_literal, budget) = (&call.name, call.budget);
            calls.push(quote! {
                ::overdrive_sim::spec::ActionCall {
                    name: #action_literal,
                    args: ::std::vec![#(#args),*],
                    budget: #budget,
                }
            });
        }
        let bound = bindings(refs.iter().flat_map(|call| &call.args));
        let arm = quote! {
            Self::#name { #(#bound,)* .. } => ::core::option::Option::Some(::std::vec![#(#calls),*])
        };
        Ok(Plan { arm, select: None })
    }

    fn plan_select(variant: &Variant, select: &Select) -> syn::Result<Plan> {
        let name = &variant.ident;
        let fields = named_fields(variant);
        let Some(ty) = fields.get(&select.field.to_string()) else {
            return Err(Error::new_spanned(
                &select.field,
                format!(
                    "variant `{name}`: `select = {}` names no field of the variant",
                    select.field
                ),
            ));
        };
        let args = arguments(variant, &fields, &select.args)?;
        let field = &select.field;
        let bound = bindings(std::iter::once(field).chain(&select.args));
        let arm = quote! {
            Self::#name { #(#bound,)* .. } => ::core::option::Option::Some(
                ::overdrive_sim::spec::SpecSelect::selected(#field)
                    .iter()
                    .map(|selected| ::overdrive_sim::spec::ActionCall {
                        name: selected.name,
                        args: if selected.bare {
                            ::std::vec::Vec::new()
                        } else {
                            ::std::vec![#(#args),*]
                        },
                        budget: selected.budget,
                    })
                    .collect(),
            )
        };
        let select_use = SelectUse {
            variant: name.clone(),
            field: field.clone(),
            ty: (*ty).clone(),
            arguments: select.args.len(),
        };
        Ok(Plan { arm, select: Some(select_use) })
    }

    /// Constant assertions that every action a selected type names is declared by `owner` with
    /// the arguments it is called with, has a valid wrapper in `trace`, and, when it draws on the
    /// budget, that the binding has a budget bound. A `SpecSelect` type carries no spec, so the
    /// check runs where the type is selected.
    fn select_assertions(&self, uses: &[SelectUse]) -> TokenStream {
        if uses.is_empty() {
            return TokenStream::new();
        }
        let source = self.source;
        let table: Vec<TokenStream> = source
            .owner
            .actions()
            .filter(|action| source.trace.wrapper_fault(action).is_none())
            .map(|action| {
                let (name, count) = (&action.name, action.params.len());
                quote! { (#name, #count) }
            })
            .collect();
        let budgeted = self.bounds.budget.is_some();
        let assertions = uses.iter().map(|used| {
            let (ty, arguments) = (&used.ty, used.arguments);
            let (variant, field) = (&used.variant, &used.field);
            let declared = format!(
                "variant `{variant}`: `select = {field}` names an action that is not declared in module `{}` of `{}` with the arguments it is called with, or that has no valid wrapper `t_<Name>` in module `{}`",
                source.owner.name, source.file, source.trace.name
            );
            let unbound = format!(
                "variant `{variant}`: `select = {field}` names a `budget` action but the binding of `{}` has no `budget(bound = \"<val>\")`",
                source.file
            );
            quote! {
                ::core::assert!(
                    declared_all(<#ty as ::overdrive_sim::spec::SpecSelect>::ACTIONS, #arguments),
                    #declared
                );
                ::core::assert!(
                    #budgeted || unbudgeted(<#ty as ::overdrive_sim::spec::SpecSelect>::ACTIONS),
                    #unbound
                );
            }
        });
        quote! {
            const OWNER: &[(&str, usize)] = &[#(#table),*];
            const fn same(left: &str, right: &str) -> bool {
                let (left, right) = (left.as_bytes(), right.as_bytes());
                if left.len() != right.len() {
                    return false;
                }
                let mut at = 0;
                while at < left.len() {
                    if left[at] != right[at] {
                        return false;
                    }
                    at += 1;
                }
                true
            }
            const fn declared(name: &str, arguments: usize) -> bool {
                let mut at = 0;
                while at < OWNER.len() {
                    if same(OWNER[at].0, name) && OWNER[at].1 == arguments {
                        return true;
                    }
                    at += 1;
                }
                false
            }
            const fn declared_all(
                actions: &[::overdrive_sim::spec::SelectedAction],
                parent: usize,
            ) -> bool {
                let mut at = 0;
                while at < actions.len() {
                    let arguments = if actions[at].bare { 0 } else { parent };
                    if !declared(actions[at].name, arguments) {
                        return false;
                    }
                    at += 1;
                }
                true
            }
            const fn unbudgeted(actions: &[::overdrive_sim::spec::SelectedAction]) -> bool {
                let mut at = 0;
                while at < actions.len() {
                    if actions[at].budget {
                        return false;
                    }
                    at += 1;
                }
                true
            }
            #(#assertions)*
        }
    }
}

pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(
            &input.ident,
            "`#[derive(SpecEffect)]` applies to enums only",
        ));
    };
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &input.generics,
            "`#[derive(SpecEffect)]` does not support generic enums",
        ));
    }
    let binding = read_binding(input)?;
    let source = load(&binding)?;
    let bounds = Bounds::resolve(&binding, &source)?;
    let arity = projection_arity(&binding, &source)?;
    let context = Context { binding: &binding, source: &source, bounds: &bounds };
    let plans = data
        .variants
        .iter()
        .map(|variant| context.plan(variant))
        .collect::<syn::Result<Vec<_>>>()?;
    let uses: Vec<SelectUse> =
        plans.iter().filter_map(|plan| plan.select.as_ref()).cloned().collect();
    let select_assertions = context.select_assertions(&uses);
    let arms: Vec<&TokenStream> = plans.iter().map(|plan| &plan.arm).collect();
    let calls = if arms.is_empty() {
        quote! { match *self {} }
    } else {
        quote! { match self { #(#arms),* } }
    };

    let ident = &input.ident;
    let derivation = binding
        .derivation
        .as_ref()
        .map_or_else(|| quote! { ::overdrive_sim::spec::Stateless }, |ty| quote! { #ty });
    let state = &binding.state;
    let absolute = source.absolute.to_str().ok_or_else(|| {
        Error::new_spanned(&binding.file, "the spec file's path is not valid UTF-8")
    })?;
    let (file, owner, trace) = (&binding.file, &binding.owner, &binding.trace);
    let (start, projection) = (&binding.start, &binding.projection);
    let ordinal = optional_bound(bounds.ordinal.as_ref());
    let budget = optional_bound(bounds.budget.as_ref());
    let others: Vec<TokenStream> = bounds.others.iter().map(bound_tokens).collect();
    let mismatch = format!(
        "the projection `{}` of module `{}` in `{}` takes {arity} parameter(s), which differs from `PROJECTION_ARITY` of the binding's derivation",
        binding.projection.value(),
        source.trace.name,
        source.file
    );
    Ok(quote! {
        const _: () = {
            // The spec's bytes are part of the expansion: editing the file recompiles the crate
            // and re-runs every check above.
            const _: &[u8] = ::core::include_bytes!(#absolute);
            ::core::assert!(
                <#derivation as ::overdrive_sim::spec::ActionDerivation<#ident>>::PROJECTION_ARITY == #arity,
                #mismatch
            );
            #select_assertions
        };

        impl ::overdrive_sim::spec::SpecEffect for #ident {
            type State = #state;
            type Derivation = #derivation;
            const BINDING: &'static ::overdrive_sim::spec::SpecBinding =
                &::overdrive_sim::spec::SpecBinding {
                    file: #file,
                    owner: #owner,
                    trace: #trace,
                    start: #start,
                    projection: #projection,
                    ordinal: #ordinal,
                    budget: #budget,
                    bounds: &[#(#others),*],
                };

            fn calls(
                &self,
            ) -> ::core::option::Option<::std::vec::Vec<::overdrive_sim::spec::ActionCall>> {
                #calls
            }
        }
    })
}
