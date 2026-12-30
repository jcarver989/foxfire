use std::collections::HashSet;

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::visit_mut::{self, VisitMut};
use syn::{
    Error, GenericArgument, Ident, ItemTrait, LitInt, LitStr, Path, PathArguments, Result, ReturnType, Token,
    TraitItem, Type, Visibility, meta, parenthesized, parse_quote,
};

use crate::{api_name, argument, check_signature, docs, handler_signature, named_attr, request_name, wire_name};

struct Options {
    name: LitStr,
    version: u32,
    config: Type,
    state: Type,
    events: Vec<Type>,
}

impl Options {
    fn parse(args: TokenStream) -> Result<Self> {
        let (mut name, mut version) = (None, None);
        let (mut config, mut state, mut events) = (None, None, None);
        meta::parser(|meta| {
            let Some(key) = meta.path.get_ident() else { return Err(meta.error("expected a block option")) };
            match key.to_string().as_str() {
                "name" if name.is_none() => name = Some(wire_name(meta.value()?.parse()?)?),
                "state" if state.is_none() => state = Some(meta.value()?.parse()?),
                "config" if config.is_none() => config = Some(meta.value()?.parse()?),
                "version" if version.is_none() => {
                    let number: LitInt = meta.value()?.parse()?;
                    let value = number.base10_parse()?;
                    if value == 0 {
                        return Err(Error::new_spanned(number, "version must be positive"));
                    }
                    version = Some(value);
                }
                "events" if events.is_none() => {
                    let content;
                    parenthesized!(content in meta.input);
                    events = Some(Punctuated::<Type, Token![,]>::parse_terminated(&content)?.into_iter().collect());
                }
                _ => return Err(meta.error("unknown or duplicate block option")),
            }
            Ok(())
        })
        .parse2(args)?;
        let (Some(name), Some(version), Some(config), Some(state)) = (name, version, config, state) else {
            return Err(Error::new(Span::call_site(), "expected name, version, config and state"));
        };
        Ok(Self { name, version, config, state, events: events.unwrap_or_default() })
    }
}

struct Method<'a> {
    name: &'a Ident,
    wire: LitStr,
    request: Ident,
    description: String,
    arguments: Vec<(&'a Ident, &'a Type)>,
    output: &'a Type,
    error: &'a Type,
}

impl<'a> Method<'a> {
    fn parse(item: &'a TraitItem) -> Result<Self> {
        let TraitItem::Fn(method) = item else {
            return Err(Error::new_spanned(item, "expected a method declaration"));
        };
        let sig = &method.sig;
        check_signature(sig)?;
        if sig.asyncness.is_some() || method.default.is_some() {
            return Err(Error::new_spanned(item, "block methods cannot be async or have bodies"));
        }
        for attr in &method.attrs {
            if !attr.path().is_ident("doc") && !attr.path().is_ident("method") {
                return Err(Error::new_spanned(attr, "unsupported block method attribute"));
            }
        }
        let name = &sig.ident;
        let rust_name = name.unraw().to_string();
        if matches!(rust_name.as_str(), "id" | "call" | "state" | "events" | "watch" | "close" | "clone") {
            return Err(Error::new_spanned(name, "method shadows a block handle operation"));
        }
        let wire = named_attr(&method.attrs, "method")?.unwrap_or_else(|| LitStr::new(&rust_name, name.span()));
        let mut field_names = HashSet::new();
        let mut arguments = Vec::new();
        for input in &sig.inputs {
            let (field, ty) = argument(input)?;
            if !field_names.insert(field_name(field)) {
                return Err(Error::new_spanned(field, "duplicate camelCase request field"));
            }
            check_owned(ty)?;
            arguments.push((field, ty));
        }
        let (output, error) = result_types(&sig.output)?;
        check_owned(output)?;
        check_owned(error)?;
        let request = request_name(name)?;
        let description = docs(&method.attrs);
        Ok(Self { name, wire, request, description, arguments, output, error })
    }
}

// Serde's camelCase field rule capitalizes after underscores, not at digit boundaries.
fn field_name(field: &Ident) -> String {
    let mut name = String::new();
    for part in field.unraw().to_string().split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            name.push(if name.is_empty() { first.to_ascii_lowercase() } else { first.to_ascii_uppercase() });
            name.push_str(chars.as_str());
        }
    }
    name
}

fn result_types(output: &ReturnType) -> Result<(&Type, &Type)> {
    if let ReturnType::Type(_, ty) = output
        && let Type::Path(path) = &**ty
        && let Some(segment) = path.path.segments.last()
        && segment.ident == "Result"
        && let PathArguments::AngleBracketed(params) = &segment.arguments
        && params.args.len() == 2
        && let (GenericArgument::Type(ok), GenericArgument::Type(err)) = (&params.args[0], &params.args[1])
    {
        return Ok((ok, err));
    }
    Err(Error::new_spanned(output, "expected Result<Output, Error>"))
}

fn check_owned(ty: &Type) -> Result<()> {
    struct Owned(Result<()>);
    impl<'a> Visit<'a> for Owned {
        fn visit_type(&mut self, ty: &'a Type) {
            if matches!(ty, Type::Reference(_) | Type::ImplTrait(_) | Type::Infer(_))
                || matches!(ty, Type::Path(p) if p.path.segments.iter().any(|s| s.ident == "Self" || s.ident == "Context"))
            {
                self.0 =
                    Err(Error::new_spanned(ty, "expected an owned portable payload, not Self, Context or a borrow"));
            } else {
                visit::visit_type(self, ty);
            }
        }
    }
    let mut owned = Owned(Ok(()));
    owned.visit_type(ty);
    owned.0
}

// Request fields are emitted one module below the contract. Keep relative paths
// and payloads that share a name with a generated request in the original scope.
struct RequestScope<'a>(HashSet<&'a Ident>);

impl VisitMut for RequestScope<'_> {
    fn visit_path_mut(&mut self, path: &mut Path) {
        visit_mut::visit_path_mut(self, path);
        if path.leading_colon.is_none()
            && let Some(first) = path.segments.first_mut()
        {
            if first.ident == "self" {
                first.ident = Ident::new("super", first.ident.span());
            } else if first.ident == "super" || self.0.contains(&first.ident) {
                path.segments.insert(0, parse_quote!(super));
            }
        }
    }
}

pub(super) fn expand(args: TokenStream, item: ItemTrait) -> Result<TokenStream> {
    let Options { name, version, config, state, events } = Options::parse(args)?;
    if !item.generics.params.is_empty()
        || item.generics.where_clause.is_some()
        || !item.supertraits.is_empty()
        || item.unsafety.is_some()
        || item.auto_token.is_some()
    {
        return Err(Error::new_spanned(item, "expected a plain, non-generic block trait"));
    }
    let block = &item.ident;
    let api = api_name(block);
    let vis = &item.vis;
    let description = docs(&item.attrs);
    let methods = item.items.iter().map(Method::parse).collect::<Result<Vec<_>>>()?;
    let module = request_module(vis, &api, &methods)?;
    let requests = methods.iter().map(|m| &m.request).collect::<Vec<_>>();
    let wires = methods.iter().map(|m| &m.wire).collect::<Vec<_>>();
    let outputs = methods.iter().map(|m| m.output);
    let errors = methods.iter().map(|m| m.error);
    let descriptions = methods.iter().map(|m| &m.description);
    let client = cfg!(feature = "client").then(|| {
        let ext = format_ident!("{block}Ext");
        let mut declarations = TokenStream::new();
        let mut calls = TokenStream::new();
        for Method { name, arguments, output, error, request, description, .. } in &methods {
            let params = arguments.iter().map(|(name, ty)| quote!(#name: #ty)).collect::<Vec<_>>();
            let fields = arguments.iter().map(|(name, _)| name);
            let result = quote!(::core::result::Result<#output, ::foxfire_runtime::CallError<#error>>);
            declarations.extend(quote! {
                #[doc = #description]
                fn #name(&self, #(#params),*) -> impl ::core::future::Future<Output = #result>;
            });
            calls.extend(quote! {
                async fn #name(&self, #(#params),*) -> #result {
                    self.call(#api::#request { #(#fields),* }).await
                }
            });
        }
        quote! {
            #vis trait #ext { #declarations }
            impl #ext for ::foxfire_runtime::BlockHandle<#block> { #calls }
        }
    });
    let host = cfg!(feature = "host").then(|| {
        let handler = format_ident!("{block}Handler");
        let mut handlers = TokenStream::new();
        let mut bindings = TokenStream::new();
        for Method { name, request, .. } in &methods {
            let method = format_ident!("handle_{name}");
            let signature = handler_signature(&method, &quote!(#api::#request), &format_ident!("cx"));
            handlers.extend(quote!(#signature;));
            bindings.extend(quote!(.method::<#api::#request>(T::#method)));
        }
        quote! {
            #[cfg(not(target_arch = "wasm32"))]
            #vis trait #handler: ::foxfire_runtime::Instance<Contract = #block> { #handlers }
            #[cfg(not(target_arch = "wasm32"))]
            impl #block {
                #vis fn bind<T: #handler>(factory: ::foxfire_runtime::Factory<T>) -> ::foxfire_runtime::Definition<T> {
                    ::foxfire_runtime::Definition::new(factory) #bindings
                }
            }
        }
    });
    Ok(quote! {
        #[doc = #description]
        #vis struct #block;
        #module
        #(impl ::foxfire_runtime::Method for #api::#requests {
            type Block = #block;
            type Output = #outputs;
            type Error = #errors;
            const NAME: &'static str = #wires;
        })*
        #(impl ::foxfire_runtime::Emits<#events> for #block {})*
        const _: () = ::foxfire_runtime::__private::check_names(&[#(#wires,)* #(<#events as ::foxfire_runtime::EventType>::NAME),*]);
        impl ::foxfire_runtime::Block for #block {
            const NAME: &'static str = #name;
            const VERSION: u32 = #version;
            type Config = #config;
            type State = #state;
            fn api() -> ::foxfire_runtime::Api<Self> {
                ::foxfire_runtime::Api::new(#description)
                    #(.method::<#api::#requests>(#descriptions))*
                    #(.event::<#events>())*
            }
        }
        #client
        #host
    })
}

fn request_module(vis: &Visibility, api: &Ident, methods: &[Method<'_>]) -> Result<TokenStream> {
    let mut names = HashSet::new();
    let mut requests = HashSet::new();
    for method in methods {
        if !names.insert(method.wire.value()) {
            return Err(Error::new_spanned(&method.wire, "duplicate wire name"));
        }
        if !requests.insert(&method.request) {
            return Err(Error::new_spanned(method.name, "generated request name collision"));
        }
    }
    // The request module introduces one more level for relative visibility paths.
    let request_vis = match vis {
        Visibility::Inherited => quote!(pub(super)),
        Visibility::Restricted(scope) if scope.path.is_ident("self") => quote!(pub(super)),
        Visibility::Restricted(scope) if scope.path.segments[0].ident == "super" => {
            let path = &scope.path;
            quote!(pub(in super::#path))
        }
        _ => quote!(#vis),
    };
    let mut scope = RequestScope(requests);
    let structs = methods.iter().map(|Method { request, arguments, .. }| {
        let fields = arguments.iter().map(|(name, ty)| {
            let mut ty = (**ty).clone();
            scope.visit_type_mut(&mut ty);
            quote!(#request_vis #name: #ty)
        });
        quote! {
            #[derive(
                ::foxfire_runtime::__private::serde::Serialize,
                ::foxfire_runtime::__private::serde::Deserialize,
                ::foxfire_runtime::__private::schemars::JsonSchema
            )]
            #[serde(crate = "::foxfire_runtime::__private::serde", rename_all = "camelCase", deny_unknown_fields)]
            #[schemars(crate = "::foxfire_runtime::__private::schemars")]
            #request_vis struct #request { #(#fields),* }
        }
    });
    Ok(quote! {
        #vis mod #api {
            #[allow(unused_imports)]
            use super::*;
            #(#structs)*
        }
    })
}
