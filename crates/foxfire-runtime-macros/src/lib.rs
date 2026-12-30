//! Authoring attributes re-exported by `foxfire_runtime::prelude`.
mod block;
mod block_impl;
mod event;

use heck::{ToSnakeCase, ToUpperCamelCase};
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::{
    Attribute, Error, Expr, FnArg, Ident, Lit, LitStr, Meta, Pat, Result, Signature, Type, parse_macro_input, parse_str,
};

/// Declare a portable block, its typed requests, client and host interface.
/// `#[method(name = "...")]` overrides only the method's wire name.
#[proc_macro_attribute]
pub fn block(args: TokenStream, item: TokenStream) -> TokenStream {
    expand(block::expand(args.into(), parse_macro_input!(item)))
}

/// Bind an inherent implementation to the named block's handler trait.
#[proc_macro_attribute]
pub fn block_impl(args: TokenStream, item: TokenStream) -> TokenStream {
    expand(block_impl::expand(parse_macro_input!(args), parse_macro_input!(item)))
}

/// Declare an event payload with an explicit `#[event(name = "...")]` wire name.
#[proc_macro_derive(BlockEvent, attributes(event))]
pub fn derive_event(item: TokenStream) -> TokenStream {
    expand(event::expand(&parse_macro_input!(item)))
}

fn expand(result: Result<Tokens>) -> TokenStream {
    result.unwrap_or_else(Error::into_compile_error).into()
}

fn docs(attrs: &[Attribute]) -> String {
    let mut lines = Vec::new();
    for attr in attrs {
        if attr.path().is_ident("doc")
            && let Meta::NameValue(pair) = &attr.meta
            && let Expr::Lit(expr) = &pair.value
            && let Lit::Str(text) = &expr.lit
        {
            lines.push(text.value().trim().to_owned());
        }
    }
    lines.join("\n")
}

fn wire_name(name: LitStr) -> Result<LitStr> {
    if name.value().trim().is_empty() {
        return Err(Error::new_spanned(name, "wire name must not be empty"));
    }
    Ok(name)
}

fn named_attr(attrs: &[Attribute], kind: &str) -> Result<Option<LitStr>> {
    let mut name = None;
    for attr in attrs.iter().filter(|a| a.path().is_ident(kind)) {
        let expected = format!("expected one {kind} name");
        if name.is_some() {
            return Err(Error::new_spanned(attr, expected));
        }
        attr.parse_nested_meta(|meta| {
            if !meta.path.is_ident("name") || name.is_some() {
                return Err(meta.error(&expected));
            }
            name = Some(wire_name(meta.value()?.parse()?)?);
            Ok(())
        })?;
        if name.is_none() {
            return Err(Error::new_spanned(attr, expected));
        }
    }
    Ok(name)
}

fn handler_signature(handler: &Ident, request: &Tokens, cx: &Ident) -> Tokens {
    quote! {
        fn #handler<'a>(&'a mut self, request: #request, #cx: &'a mut ::foxfire_runtime::Context<Self>)
            -> ::foxfire_runtime::prelude::BoxFuture<'a, ::core::result::Result<
                <#request as ::foxfire_runtime::Method>::Output,
                <#request as ::foxfire_runtime::Method>::Error>>
    }
}

fn api_name(name: &Ident) -> Ident {
    format_ident!("{}_api", name.unraw().to_string().to_snake_case(), span = name.span())
}

fn request_name(name: &Ident) -> Result<Ident> {
    let text = name.unraw().to_string().to_upper_camel_case();
    let mut ident = parse_str::<Ident>(&text).map_err(|_| Error::new(name.span(), "invalid generated request name"))?;
    ident.set_span(name.span());
    Ok(ident)
}

fn check_signature(sig: &Signature) -> Result<()> {
    if sig.constness.is_some()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
    {
        return Err(Error::new_spanned(sig, "expected a non-generic, safe Rust method"));
    }
    Ok(())
}

fn argument(input: &FnArg) -> Result<(&Ident, &Type)> {
    if let FnArg::Typed(arg) = input
        && let Pat::Ident(pat) = &*arg.pat
        && pat.by_ref.is_none()
        && pat.subpat.is_none()
    {
        return Ok((&pat.ident, &arg.ty));
    }
    Err(Error::new_spanned(input, "expected a named argument, not a receiver or pattern"))
}
