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
//!
//! An `impl` block marked `#[ts_class(name = "Name")]` inside the module
//! becomes a host class: the function marked `#[ts_constructor]` (returning
//! the type or a `Result` of it) creates objects with `new Name(...)`, and
//! every `pub fn` taking `&self` or `&mut self` becomes a method. `&str`
//! parameters of class members are copied into a `String`.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{quote, quote_spanned};
use syn::{
    parse::Parser, parse_macro_input, punctuated::Punctuated, spanned::Spanned, Attribute, Expr,
    FnArg, ImplItem, Item, ItemFn, ItemImpl, ItemMod, Lit, Meta, Pat, ReturnType, Token, Type,
};

/// Turns an inline module into a ts-lite host module; see the crate docs.
#[proc_macro_attribute]
pub fn ts_module(args: TokenStream, input: TokenStream) -> TokenStream {
    expand_module_attr(args, input, true)
}

/// Like [`ts_module`], but targets `tsl_native` by default (re-exported as
/// `tsl_native::ts_module`).
#[proc_macro_attribute]
pub fn native_module(args: TokenStream, input: TokenStream) -> TokenStream {
    expand_module_attr(args, input, false)
}

fn expand_module_attr(args: TokenStream, input: TokenStream, default_static: bool) -> TokenStream {
    let (name, krate) = match parse_args(args.into()) {
        Ok((Some(name), krate)) => (name, krate),
        Ok((None, _)) => {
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
    match expand_module(name, krate, default_static, module) {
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

/// Marks an `impl` block of a `#[ts_module]` module as a host class.
#[proc_macro_attribute]
pub fn ts_class(_args: TokenStream, input: TokenStream) -> TokenStream {
    let item: Tokens = input.into();
    let mut out = syn::Error::new(
        Span::call_site(),
        "`#[ts_class]` must be used inside a `#[ts_module]` module",
    )
    .to_compile_error();
    out.extend(item);
    out.into()
}

/// Marks the constructor of a `#[ts_class]` host class.
#[proc_macro_attribute]
pub fn ts_constructor(_args: TokenStream, input: TokenStream) -> TokenStream {
    let item: Tokens = input.into();
    let mut out = syn::Error::new(
        Span::call_site(),
        "`#[ts_constructor]` must be used inside a `#[ts_class]` impl block",
    )
    .to_compile_error();
    out.extend(item);
    out.into()
}

/// Parses `name = "..."` (or nothing).
fn parse_name(args: Tokens) -> syn::Result<Option<String>> {
    let (name, krate) = parse_args(args)?;
    if krate.is_some() {
        return Err(syn::Error::new(
            Span::call_site(),
            "`crate` is not allowed here",
        ));
    }
    Ok(name)
}

/// Parses `name = "..."` and `crate = "..."`.
fn parse_args(args: Tokens) -> syn::Result<(Option<String>, Option<syn::Path>)> {
    let metas = Punctuated::<Meta, Token![,]>::parse_terminated.parse2(args)?;
    let mut name = None;
    let mut krate = None;
    for meta in metas {
        let (key, value) = match &meta {
            Meta::NameValue(nv) => match &nv.value {
                Expr::Lit(l) => match &l.lit {
                    Lit::Str(s) => (&nv.path, s),
                    other => return Err(syn::Error::new(other.span(), "expected a string")),
                },
                other => return Err(syn::Error::new(other.span(), "expected a string")),
            },
            other => return Err(syn::Error::new(other.span(), "unknown argument")),
        };
        if key.is_ident("name") {
            name = Some(value.value());
        } else if key.is_ident("crate") {
            krate = Some(syn::parse_str::<syn::Path>(&value.value())?);
        } else {
            return Err(syn::Error::new(key.span(), "unknown argument"));
        }
    }
    Ok((name, krate))
}

fn expand_module(
    name: String,
    krate: Option<syn::Path>,
    default_static: bool,
    mut module: ItemMod,
) -> syn::Result<Tokens> {
    // The crate providing the host API: `ts_lite` (direct VM API) or
    // `tsl_native` (stable ABI extension SDK); both offer the same `__private`
    // API.
    let is_static = match &krate {
        Some(p) => p.is_ident("ts_lite"),
        None => default_static,
    };
    let k = match krate {
        Some(p) => quote! { ::#p },
        None if default_static => quote! { ::ts_lite },
        None => quote! { ::tsl_native },
    };
    let Some((_, items)) = &mut module.content else {
        return Err(syn::Error::new(
            module.span(),
            "`#[ts_module]` needs an inline module (`mod name { ... }`)",
        ));
    };
    let mut funcs = Vec::new();
    for item in items.iter_mut() {
        if let Item::Impl(imp) = item {
            if let Some(pos) = imp.attrs.iter().position(|a| a.path().is_ident("ts_class")) {
                let attr = imp.attrs.remove(pos);
                let name = match &attr.meta {
                    Meta::List(l) => parse_name(l.tokens.clone())?,
                    _ => None,
                };
                let Some(name) = name else {
                    return Err(syn::Error::new(
                        attr.span(),
                        "expected `#[ts_class(name = \"Name\")]`",
                    ));
                };
                if !is_static {
                    return Err(syn::Error::new(
                        attr.span(),
                        "host classes are only supported with static linking for now",
                    ));
                }
                funcs.push(expand_class(imp, &name)?);
            }
            continue;
        }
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
        funcs.push(expand_fn(&k, f, ts_name)?);
    }
    let doc = format!("The `{name}` host module.");
    items.push(syn::parse2(quote! {
        #[doc = #doc]
        pub fn module() -> #k::HostModule {
            #k::HostModule::new(#name) #(#funcs)*
        }
    })?);
    Ok(quote! { #module })
}

/// `.raw_func(...)` / `.raw_async_func(...)` (and names and docs) for one
/// function.
fn expand_fn(k: &Tokens, f: &ItemFn, ts_name: Option<String>) -> syn::Result<Tokens> {
    let rust_name = &f.sig.ident;
    let ts_name = ts_name.unwrap_or_else(|| camel_case(&rust_name.to_string()));
    let is_async = f.sig.asyncness.is_some();
    if !f.sig.generics.params.is_empty() {
        return Err(syn::Error::new(
            f.sig.span(),
            "`#[ts_fn]` functions cannot be generic",
        ));
    }
    let mut types = Vec::new();
    let mut names = Vec::new();
    let mut args = Vec::new();
    let mut lets = Vec::new();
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
            if is_async {
                return Err(syn::Error::new(
                    ty.span(),
                    "`async #[ts_fn]` cannot take `&mut HostCx`",
                ));
            }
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
        let v = syn::Ident::new(&format!("__a{index}"), Span::call_site());
        if let Some((elem, is_mut)) = slice_elem(ty) {
            if is_async {
                return Err(syn::Error::new(
                    ty.span(),
                    "`async #[ts_fn]` cannot borrow slices; use `Vec<T>` instead",
                ));
            }
            types.push(quote_spanned! {ty.span()=> #k::__private::slice_ty::<#elem>() });
            let helper = if is_mut {
                quote! { slice_arg }
            } else {
                quote! { slice_arg_ref }
            };
            lets.push(quote_spanned! {ty.span()=>
                // SAFETY: the argument is an array of the VM's heap, which
                // is not collected while the host function runs.
                let #v = unsafe { #k::__private::#helper::<#elem>(&mut *__cx, __args[#index]) };
            });
        } else if is_str_ref(ty) {
            if is_async {
                return Err(syn::Error::new(
                    ty.span(),
                    "`async #[ts_fn]` cannot borrow `&str`; use `String` instead",
                ));
            }
            types.push(quote! { #k::__private::str_ty() });
            lets.push(quote_spanned! {ty.span()=>
                // SAFETY: the argument is a string of the VM's heap, which
                // is not collected while the host function runs.
                let #v = unsafe { #k::__private::str_arg(&mut *__cx, __args[#index]) };
                let #v: &str = &#v;
            });
        } else {
            types.push(quote_spanned! {ty.span()=> #k::__private::ty::<#ty>() });
            lets.push(quote_spanned! {ty.span()=>
                let #v = #k::__private::arg::<#ty>(&mut *__cx, __args[#index]);
            });
        }
        args.push(quote! { #v });
        index += 1;
    }
    let ret = match &f.sig.output {
        ReturnType::Default => quote! { () },
        ReturnType::Type(_, t) => quote! { #t },
    };
    let doc = doc_text(&f.attrs);
    let doc = doc.map(|d| quote! { .with_doc(#d) });
    if is_async {
        let fulfill_idx = index;
        let reject_idx = index + 1;
        Ok(quote! {
            .raw_async_func(
                #ts_name,
                &[#(#types),*],
                #k::__private::ret_ty::<#ret>(),
                |__cx: &mut #k::HostCx<'_>, __args: &[#k::Raw]| {
                    #(#lets)*
                    let __fut = #rust_name(#(#args),*);
                    #k::__private::start_async(&mut *__cx, __fut, __args[#fulfill_idx], __args[#reject_idx])
                },
            )
            .with_param_names(&[#(#names),*])
            #doc
        })
    } else {
        Ok(quote! {
            .raw_func(
                #ts_name,
                &[#(#types),*],
                #k::__private::ret_ty::<#ret>(),
                |__cx: &mut #k::HostCx<'_>, __args: &[#k::Raw]| {
                    #(#lets)*
                    let __r: #ret = #rust_name(#(#args),*);
                    #k::__private::ret(&mut *__cx, __r)
                },
            )
            .with_param_names(&[#(#names),*])
            #doc
        })
    }
}

/// `.class(...)` for an `impl` block.
fn expand_class(imp: &mut ItemImpl, name: &str) -> syn::Result<Tokens> {
    if !imp.generics.params.is_empty() || imp.trait_.is_some() {
        return Err(syn::Error::new(
            imp.span(),
            "`#[ts_class]` needs an inherent impl of a non-generic type",
        ));
    }
    let self_ty = &imp.self_ty;
    let mut members = Vec::new();
    let mut has_ctor = false;
    for item in imp.items.iter_mut() {
        let ImplItem::Fn(f) = item else { continue };
        let ctor = match f
            .attrs
            .iter()
            .position(|a| a.path().is_ident("ts_constructor"))
        {
            Some(pos) => {
                f.attrs.remove(pos);
                true
            }
            None => false,
        };
        let receiver = f.sig.receiver().is_some();
        let public = matches!(f.vis, syn::Visibility::Public(_));
        if !ctor && !(receiver && public) {
            continue;
        }
        if ctor && (receiver || has_ctor) {
            return Err(syn::Error::new(
                f.sig.span(),
                "a class has one constructor, without `self`",
            ));
        }
        has_ctor |= ctor;
        // Closure parameters: `&str` arrives as a `String`.
        let mut params = Vec::new();
        let mut call_args = Vec::new();
        let mut names = Vec::new();
        for (i, input) in f.sig.inputs.iter().enumerate() {
            let FnArg::Typed(arg) = input else { continue };
            let v = syn::Ident::new(&format!("__a{i}"), arg.span());
            let ty = &*arg.ty;
            if is_str_ref(ty) {
                params.push(quote! { #v: ::std::string::String });
                call_args.push(quote! { &#v });
            } else {
                params.push(quote! { #v: #ty });
                call_args.push(quote! { #v });
            }
            names.push(match &*arg.pat {
                Pat::Ident(p) => camel_case(p.ident.to_string().trim_start_matches('_')),
                _ => format!("arg{i}"),
            });
        }
        let rust_name = &f.sig.ident;
        let doc = doc_text(&f.attrs).map(|d| quote! { .with_doc(#d) });
        if ctor {
            members.push(quote! {
                .constructor(move |#(#params),*| <#self_ty>::#rust_name(#(#call_args),*))
                .with_param_names(&[#(#names),*])
                #doc
            });
        } else {
            let ts_name = camel_case(&rust_name.to_string());
            members.push(quote! {
                .method(#ts_name, move |__this: &mut #self_ty, #(#params),*| {
                    __this.#rust_name(#(#call_args),*)
                })
                .with_param_names(&[#(#names),*])
                #doc
            });
        }
    }
    Ok(quote! {
        .class(::ts_lite::HostClass::<#self_ty>::new(#name) #(#members)*)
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

/// `(T, is_mut)` of `&[T]` or `&mut [T]`.
fn slice_elem(ty: &Type) -> Option<(&Type, bool)> {
    match ty {
        Type::Reference(r) => match &*r.elem {
            Type::Slice(s) => Some((&s.elem, r.mutability.is_some())),
            _ => None,
        },
        _ => None,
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

/// Derives `ts_lite::TsValue` for a Rust struct with named fields (design doc
/// 6.3), mapping fields by `camelCase` name (or `#[ts(rename = "...")]`) to/from
/// a TypeScript `Record<string, any>` object.
#[proc_macro_derive(TsValue, attributes(ts))]
pub fn derive_ts_value(input: TokenStream) -> TokenStream {
    let item = parse_macro_input!(input as syn::DeriveInput);
    match expand_derive_ts_value(item) {
        Ok(tokens) => tokens.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

fn expand_derive_ts_value(item: syn::DeriveInput) -> syn::Result<Tokens> {
    let name = &item.ident;
    let syn::Data::Struct(data) = &item.data else {
        return Err(syn::Error::new(
            item.ident.span(),
            "`#[derive(TsValue)]` only supports structs with named fields",
        ));
    };
    let syn::Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(
            item.ident.span(),
            "`#[derive(TsValue)]` only supports structs with named fields",
        ));
    };
    let mut to_entries = Vec::new();
    let mut from_fields = Vec::new();
    for f in &fields.named {
        let ident = f.ident.as_ref().expect("named field");
        let ty = &f.ty;
        let mut ts_name = camel_case(&ident.to_string());
        for attr in &f.attrs {
            if attr.path().is_ident("ts") {
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("rename") {
                        let lit: syn::LitStr = meta.value()?.parse()?;
                        ts_name = lit.value();
                        Ok(())
                    } else {
                        Err(meta.error("expected `#[ts(rename = \"...\")]`"))
                    }
                })?;
            }
        }
        to_entries.push(quote! {
            (#ts_name, ::ts_lite::__derive::to_any_raw::<#ty>(self.#ident, heap))
        });
        from_fields.push(quote! {
            #ident: ::ts_lite::__derive::from_any_raw::<#ty>(
                ::ts_lite::__derive::read_struct_field(raw, #ts_name)
            )
        });
    }
    Ok(quote! {
        impl ::ts_lite::TsValue for #name {
            fn ts_type() -> ::ts_lite::Type {
                ::ts_lite::__derive::struct_ts_type()
            }

            fn to_raw(self, heap: &mut ::ts_lite::__derive::Heap) -> ::ts_lite::Raw {
                let entries = [
                    #(#to_entries),*
                ];
                ::ts_lite::__derive::alloc_struct_dict(heap, &entries)
            }

            fn from_raw(raw: ::ts_lite::Raw) -> Self {
                Self {
                    #(#from_fields),*
                }
            }
        }
    })
}
