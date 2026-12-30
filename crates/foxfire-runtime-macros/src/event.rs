use proc_macro2::TokenStream;
use quote::quote;
use syn::{DeriveInput, Error, Result};

use crate::{docs, named_attr};

pub(super) fn expand(input: &DeriveInput) -> Result<TokenStream> {
    let ident = &input.ident;
    let name = named_attr(&input.attrs, "event")?
        .ok_or_else(|| Error::new(ident.span(), "missing #[event(name = \"...\")]"))?;
    let description = docs(&input.attrs);
    let (implementation, args, bounds) = input.generics.split_for_impl();
    Ok(quote! {
        impl #implementation ::foxfire_runtime::EventType for #ident #args #bounds {
            const NAME: &'static str = #name;
            const DESCRIPTION: &'static str = #description;
        }
    })
}
