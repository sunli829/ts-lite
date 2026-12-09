//! Procedural macros for ts-lite host modules (design doc 6.2).
//!
//! ```ignore
//! #[ts_module(name = "host:math")]
//! mod math {
//!     /// Limits `x` to `lo..=hi`.
//!     #[ts_fn]
//!     pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
//!         x.max(lo).min(hi)
//!     }
//!
//!     #[ts_fn(name = "len")]
//!     pub fn byte_length(s: &str) -> i32 {
//!         s.len() as i32
//!     }
//! }
//!
//! vm.register_module(math::module())?;
//! ```
//!
//! `#[ts_module]` adds `pub fn module() -> ts_lite::HostModule` to the
//! module, with every function marked `#[ts_fn]`. TypeScript names are the
//! `camelCase` form of the Rust names unless given with `name = "..."`.
//! Parameters are `&str` (borrowed from the VM, no copy), any
//! `ts_lite::TsValue`, or a first `&mut HostCx` for the call context; the
//! result is any `ts_lite::HostResult`. Doc comments and parameter names
//! go into the module's TypeScript declarations.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{quote, quote_spanned};
use syn::{
    parse::Parser, parse_macro_input, punctuated::Punctuated, spanned::Spanned, Attribute, Expr,
    FnArg, Item, ItemFn, ItemMod, Lit, Meta, Pat, ReturnType, Token, Type,
};

/// Turns an inline module into a ts-lite host module; see the crate docs.
#[proc_macro_attribute]
pub fn ts_module(args: TokenStream, input: TokenStream) -> TokenStream {
    let args = match parse_name(args.into()) {
        Ok(Some(name)) => name,
        Ok(None) => {
            return syn::Error::new(
                Span::call_site(),
                "expected `#[ts_module(name = \"module-name\")]`",
            )
            .to_compile_error()
            .into()
        }
        Err(e) => return e.to_compile_error().into(),
    };
    let module = parse_macro_input!(input as ItemMod);
    match expand_module(args, module) {
        Ok(t) => t.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

/// Marks a function of a `#[ts_module]` module as exported to TypeScript;
/// `#[ts_fn(name = "...")]` sets its TypeScript name.
#[proc_macro_attribute]
pub fn ts_fn(_args: TokenStream, input: TokenStream) -> TokenStream {
    // Only meaningful inside `#[ts_module]`, which removes it.
    let f = parse_macro_input!(input as ItemFn);
    syn::Error::new(
        f.sig.ident.span(),
        "`#[ts_fn]` must be used inside a `#[ts_module]` module",
    )
    .to_compile_error()
    .into()
}

/// Parses `name = "..."` (or nothing).
fn parse_name(args: Tokens) -> syn::Result<Option<String>> {
    let metas = Punctuated::<Meta, Token![,]>::parse_terminated.parse2(args)?;
    let mut name = None;
    for meta in metas {
        match &meta {
            Meta::NameValue(nv) if nv.path.is_ident("name") => match &nv.value {
                Expr::Lit(l) => match &l.lit {
                    Lit::Str(s) => name = Some(s.value()),
                    other => return Err(syn::Error::new(other.span(), "expected a string")),
                },
                other => return Err(syn::Error::new(other.span(), "expected a string")),
            },
            other => return Err(syn::Error::new(other.span(), "unknown argument")),
        }
    }
    Ok(name)
}

fn expand_module(name: String, mut module: ItemMod) -> syn::Result<Tokens> {
    let Some((_, items)) = &mut module.content else {
        return Err(syn::Error::new(
            module.span(),
            "`#[ts_module]` needs an inline module (`mod name { ... }`)",
        ));
    };
    let mut funcs = Vec::new();
    for item in items.iter_mut() {
        let Item::Fn(f) = item else { continue };
        let Some(pos) = f.attrs.iter().position(|a| a.path().is_ident("ts_fn")) else {
            continue;
        };
        let attr = f.attrs.remove(pos);
        let ts_name = match &attr.meta {
            Meta::Path(_) => None,
            Meta::List(l) => parse_name(l.tokens.clone())?,
            Meta::NameValue(nv) => {
                return Err(syn::Error::new(
                    nv.span(),
                    "expected `#[ts_fn(name = \"...\")]`",
                ))
            }
        };
        funcs.push(expand_fn(f, ts_name)?);
    }
    let doc = format!("The `{name}` host module.");
    items.push(syn::parse2(quote! {
        #[doc = #doc]
        pub fn module() -> ::ts_lite::HostModule {
            ::ts_lite::HostModule::new(#name) #(#funcs)*
        }
    })?);
    Ok(quote! { #module })
}

/// `.raw_func(...)` (and names and docs) for one function.
fn expand_fn(f: &ItemFn, ts_name: Option<String>) -> syn::Result<Tokens> {
    let rust_name = &f.sig.ident;
    let ts_name = ts_name.unwrap_or_else(|| camel_case(&rust_name.to_string()));
    if !f.sig.generics.params.is_empty() || f.sig.asyncness.is_some() {
        return Err(syn::Error::new(
            f.sig.span(),
            "`#[ts_fn]` functions cannot be generic or `async`",
        ));
    }
    let mut types = Vec::new();
    let mut names = Vec::new();
    let mut args = Vec::new();
    let mut index = 0usize;
    for (i, input) in f.sig.inputs.iter().enumerate() {
        let FnArg::Typed(arg) = input else {
            return Err(syn::Error::new(
                input.span(),
                "`self` is not supported here",
            ));
        };
        let ty = &*arg.ty;
        if is_host_cx(ty) {
            if i != 0 {
                return Err(syn::Error::new(
                    ty.span(),
                    "`&mut HostCx` must be the first parameter",
                ));
            }
            args.push(quote! { &mut *__cx });
            continue;
        }
        let name = match &*arg.pat {
            Pat::Ident(p) => p.ident.to_string(),
            _ => format!("arg{index}"),
        };
        names.push(camel_case(name.trim_start_matches('_')));
        if is_str_ref(ty) {
            types.push(quote! { ::ts_lite::Type::Str });
            args.push(quote_spanned! {ty.span()=>
                // SAFETY: the argument is a string of the VM's heap, which
                // is not collected while the host function runs.
                unsafe { ::ts_lite::__private::str_arg(__args[#index]) }
            });
        } else {
            types.push(quote_spanned! {ty.span()=> <#ty as ::ts_lite::TsValue>::ts_type() });
            args.push(quote_spanned! {ty.span()=>
                <#ty as ::ts_lite::TsValue>::from_raw(__args[#index])
            });
        }
        index += 1;
    }
    let ret = match &f.sig.output {
        ReturnType::Default => quote! { () },
        ReturnType::Type(_, t) => quote! { #t },
    };
    let doc = doc_text(&f.attrs);
    let doc = doc.map(|d| quote! { .with_doc(#d) });
    Ok(quote! {
        .raw_func(
            #ts_name,
            &[#(#types),*],
            <#ret as ::ts_lite::HostResult>::ts_type(),
            |__cx: &mut ::ts_lite::HostCx<'_>, __args: &[::ts_lite::Raw]| {
                let __r: #ret = #rust_name(#(#args),*);
                ::ts_lite::HostResult::into_result(__r, __cx.heap())
            },
        )
        .with_param_names(&[#(#names),*])
        #doc
    })
}

/// `&mut HostCx` (with any path or lifetime).
fn is_host_cx(ty: &Type) -> bool {
    match ty {
        Type::Reference(r) if r.mutability.is_some() => match &*r.elem {
            Type::Path(p) => p.path.segments.last().is_some_and(|s| s.ident == "HostCx"),
            _ => false,
        },
        _ => false,
    }
}

/// `&str`.
fn is_str_ref(ty: &Type) -> bool {
    match ty {
        Type::Reference(r) if r.mutability.is_none() => {
            matches!(&*r.elem, Type::Path(p) if p.path.is_ident("str"))
        }
        _ => false,
    }
}

/// The text of `///` doc comments.
fn doc_text(attrs: &[Attribute]) -> Option<String> {
    let lines: Vec<String> = attrs
        .iter()
        .filter_map(|a| match &a.meta {
            Meta::NameValue(nv) if nv.path.is_ident("doc") => match &nv.value {
                Expr::Lit(l) => match &l.lit {
                    Lit::Str(s) => Some(s.value().trim().to_string()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// `read_config` -> `readConfig`.
fn camel_case(s: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in s.chars() {
        if c == '_' {
            upper = !out.is_empty();
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}
