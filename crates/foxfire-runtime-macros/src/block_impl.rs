use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Error, Ident, ImplItem, ItemImpl, Path, Result, Signature, Type};

use crate::{api_name, argument, check_signature, handler_signature, request_name};

pub(super) fn expand(mut contract: Path, item: ItemImpl) -> Result<TokenStream> {
    if item.trait_.is_some() || !item.generics.params.is_empty() || item.generics.where_clause.is_some() {
        return Err(Error::new_spanned(item, "expected a non-generic inherent impl"));
    }
    let mut api = contract.clone();
    let name = &mut contract.segments.last_mut().expect("nonempty path").ident;
    api.segments.last_mut().expect("nonempty path").ident = api_name(name);
    *name = format_ident!("{name}Handler");
    let actor = &item.self_ty;
    let mut handlers = TokenStream::new();
    for member in &item.items {
        let ImplItem::Fn(method) = member else {
            return Err(Error::new_spanned(member, "only contract methods are allowed here"));
        };
        handlers.extend(adapter(&method.sig, &api)?);
    }
    Ok(quote! {
        #item
        impl #contract for #actor { #handlers }
    })
}

fn adapter(sig: &Signature, api: &Path) -> Result<TokenStream> {
    check_signature(sig)?;
    if !sig.receiver().is_some_and(|r| r.reference.is_some() && r.colon_token.is_none()) {
        return Err(Error::new_spanned(sig, "expected &self or &mut self"));
    }
    let method = &sig.ident;
    let handler = format_ident!("handle_{method}");
    let request = request_name(method)?;
    let mut fields = Vec::new();
    let mut context = None;
    let cx = Ident::new("__cx", Span::mixed_site());
    for (index, input) in sig.inputs.iter().enumerate().skip(1) {
        let (name, ty) = argument(input)?;
        if let Type::Reference(reference) = ty {
            if index + 1 != sig.inputs.len()
                || reference.mutability.is_none()
                || !matches!(&*reference.elem, Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Context"))
            {
                return Err(Error::new_spanned(ty, "only a trailing &mut Context<Self> may be borrowed"));
            }
            context = Some(&cx);
        } else {
            fields.push(name);
        }
    }
    let wait = sig.asyncness.map(|_| quote!(.await));
    let signature = handler_signature(&handler, &quote!(#api::#request), &cx);
    Ok(quote! {
        #signature {
            ::std::boxed::Box::pin(async move {
                let #api::#request { #(#fields),* } = request;
                self.#method(#(#fields,)* #context)#wait
            })
        }
    })
}
