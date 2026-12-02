//! `#[native_module("gallery/native")]`: the UI set of an app's crate
//! (`nsh.json` `"rust"`), which the workspace nsh generates for the app
//! (`nsh-cli` `rust_app.rs`) finds by a fixed name.

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{quote, quote_spanned};
use syn::{
    Attribute, FnArg, Item, ItemFn, ItemMod, LitStr, ReturnType, ext::IdentExt, spanned::Spanned,
};

/// The entry the generated workspace calls
/// (`app_<package>::__nsh_native_module()`); keep in sync with
/// `rust_app.rs`.
const ENTRY: &str = "__nsh_native_module";

/// The public function that makes the set, at the crate's root, for tests
/// and other Rust code (`my_app_native::registry()`, as
/// `nsh_base::registry()`).
const PUBLIC: &str = "registry";

/// The hidden module of the parts of a set made from a module: a function
/// per part that calls it, by the part's name, which nsh's generated web
/// runtime gates one by one (`app::__nsh_native_parts::charts`), so a gate
/// links only its part's code; keep in sync with `rust_app.rs`. It is made
/// in the module, where the parts are visible whatever their visibility,
/// and re-exported at the crate's root.
const PARTS: &str = "__nsh_native_parts";

/// The helper attribute that marks a part in the module.
const PART: &str = "part";

pub(crate) fn expand(specifier: LitStr, item: Item) -> syn::Result<TokenStream2> {
    check_specifier(&specifier.value()).map_err(|e| syn::Error::new(specifier.span(), e))?;
    match item {
        Item::Fn(item) => expand_fn(specifier, item),
        Item::Mod(item) => expand_mod(specifier, item),
        other => Err(syn::Error::new(
            other.span(),
            "`#[native_module]` goes on `fn native(registry: &mut Registry)` or on an inline module of such functions marked `#[part]`",
        )),
    }
}

/// Checks that `sig` is `fn name(registry: &mut Registry)`: not const,
/// async or generic, one parameter, no result.
fn check_signature(sig: &syn::Signature) -> syn::Result<()> {
    if let Some(token) = sig
        .constness
        .map(|t| t.span())
        .or(sig.asyncness.map(|t| t.span()))
    {
        return Err(syn::Error::new(
            token,
            "`#[native_module]` takes a plain `fn(registry: &mut Registry)`",
        ));
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return Err(syn::Error::new(
            sig.generics.span(),
            "`#[native_module]`'s function is not generic",
        ));
    }
    let mut inputs = sig.inputs.iter();
    match (inputs.next(), inputs.next()) {
        (Some(FnArg::Typed(_)), None) => {}
        (Some(FnArg::Receiver(r)), _) => {
            return Err(syn::Error::new(
                r.span(),
                "`#[native_module]` goes on a free function: `fn native(registry: &mut Registry)`",
            ));
        }
        _ => {
            return Err(syn::Error::new(
                sig.inputs.span(),
                "`#[native_module]`'s function takes one parameter: `registry: &mut Registry`",
            ));
        }
    }
    if let ReturnType::Type(_, ty) = &sig.output {
        return Err(syn::Error::new(
            ty.span(),
            "`#[native_module]`'s function returns nothing: it registers into `registry`",
        ));
    }
    Ok(())
}

/// The set of one function: one part, the whole set.
fn expand_fn(specifier: LitStr, item: ItemFn) -> syn::Result<TokenStream2> {
    check_signature(&item.sig)?;
    let ident = &item.sig.ident;
    let calls = quote!(#ident(&mut registry););
    let doc = format!(
        " The crate's UI set: what TSX imports as `{}` (`#[native_module]` on `{ident}`), as \
         `nsh` serves it: what tests run next to nsh's own sets (`nsh_base::registry()`).",
        specifier.value()
    );
    let entries = entries(&specifier, &doc, calls);
    Ok(quote! {
        #item
        #entries
    })
}

/// The set of a module: one part per function of it marked `#[part]`, in
/// order, registered with `Registry::part` under its name (`r#type`:
/// `type`). Besides the entries of [`expand_fn`], it makes [`PARTS`].
fn expand_mod(specifier: LitStr, mut item: ItemMod) -> syn::Result<TokenStream2> {
    let Some((_, content)) = &mut item.content else {
        return Err(syn::Error::new(
            item.span(),
            "`#[native_module]` goes on an inline module (`mod native { ... }`), whose functions marked `#[part]` are the set's parts",
        ));
    };
    let module = item.ident.clone();
    let span = Span::call_site();
    let ui = quote!(::nsh_core::element);
    let parts_mod = syn::Ident::new(PARTS, span);
    // Each part: its function, its name and the `cfg`s it is under, which
    // what is made for it copies.
    let mut parts = Vec::new();
    for inner in content.iter_mut() {
        let attrs = match inner {
            Item::Fn(f) => &mut f.attrs,
            Item::Const(i) => &mut i.attrs,
            Item::Static(i) => &mut i.attrs,
            Item::Struct(i) => &mut i.attrs,
            Item::Enum(i) => &mut i.attrs,
            Item::Mod(i) => &mut i.attrs,
            Item::Impl(i) => &mut i.attrs,
            Item::Type(i) => &mut i.attrs,
            Item::Use(i) => &mut i.attrs,
            _ => continue,
        };
        let Some(at) = attrs.iter().position(|a| a.path().is_ident(PART)) else {
            continue;
        };
        let attr = attrs.remove(at);
        attr.meta.require_path_only().map_err(|_| {
            syn::Error::new(
                attr.span(),
                "`#[part]` takes no arguments: the part is named after its function",
            )
        })?;
        let Item::Fn(f) = inner else {
            return Err(syn::Error::new(
                attr.span(),
                "`#[part]` goes on a function of the module: `fn name(registry: &mut Registry)`",
            ));
        };
        check_part(&f.sig)?;
        let cfgs: Vec<Attribute> = f
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
            .cloned()
            .collect();
        parts.push((f.sig.ident.clone(), cfgs));
    }
    if parts.is_empty() {
        return Err(syn::Error::new(
            item.span(),
            "`#[native_module]`'s module has no part: mark each `fn name(registry: &mut Registry)` that is one `#[part]`",
        ));
    }
    let calls: Vec<TokenStream2> = parts
        .iter()
        .map(|(ident, cfgs)| {
            let name = ident.unraw().to_string();
            quote!(#(#cfgs)* registry.part(#name, #module::#parts_mod::#ident);)
        })
        .collect();
    let wrappers = parts.iter().map(|(ident, cfgs)| {
        let doc = format!(
            " Registers the part `{}` of the crate's UI set.",
            ident.unraw()
        );
        quote! {
            #[doc = #doc]
            #(#cfgs)*
            #[inline]
            pub fn #ident(registry: &mut #ui::Registry) {
                super::#ident(registry)
            }
        }
    });
    content.push(syn::parse_quote! {
        /// The parts of the crate's UI set, each on its own: nsh's generated
        /// web runtime gates them one by one (`#[native_module]`).
        #[doc(hidden)]
        pub mod #parts_mod {
            #(#wrappers)*
        }
    });
    let calls = quote!(#(#calls)*);
    let doc = format!(
        " The crate's UI set: what TSX imports as `{}` (`#[native_module]` on `mod {module}`, \
         every part), as `nsh` serves it: what tests run next to nsh's own sets \
         (`nsh_base::registry()`).",
        specifier.value()
    );
    let entries = entries(&specifier, &doc, calls);
    Ok(quote! {
        #item
        #entries

        #[doc(hidden)]
        pub use #module::#parts_mod;
    })
}

/// Checks that a part's `sig` is `fn name(registry: &mut Registry)`, as
/// [`check_signature`], and a safe Rust function besides.
fn check_part(sig: &syn::Signature) -> syn::Result<()> {
    if let Some(span) = sig
        .unsafety
        .map(|t| t.span())
        .or(sig.abi.as_ref().map(|a| a.span()))
        .or(sig.variadic.as_ref().map(|v| v.span()))
    {
        return Err(syn::Error::new(
            span,
            "`#[native_module]` takes a plain `fn(registry: &mut Registry)`",
        ));
    }
    check_signature(sig)
}

/// What both forms make: `registry()`, the entry nsh's generated workspace
/// calls, and the check that they are at the crate's root. `calls`
/// registers the set into `registry`.
fn entries(specifier: &LitStr, doc: &str, calls: TokenStream2) -> TokenStream2 {
    // Spanned at the attribute: a second `#[native_module]` in the crate
    // fails as "the name `__nsh_native_module` is defined multiple times"
    // there.
    let span = Span::call_site();
    let entry = syn::Ident::new(ENTRY, span);
    let ui = quote!(::nsh_core::element);
    // The generated workspace calls `app_<package>::__nsh_native_module`,
    // so the entry has to be at the crate's root. A glob in a block shadows
    // the names of the module around it: in a module of its own,
    // `crate::*` finds the entry when it is at the root, the fallback says
    // where it goes when not.
    let at_root = quote_spanned! {span=>
        const _: () = {
            mod __nsh_native_module_at_root {
                #[allow(unused_imports)]
                use #ui::__private::native_module_not_at_root as #entry;

                #[allow(dead_code)]
                fn check() -> #ui::Registry {
                    #[allow(unused_imports)]
                    use crate::*;
                    #entry()
                }
            }
        };
    };
    let public = syn::Ident::new(PUBLIC, span);
    quote! {
        #[doc = #doc]
        pub fn #public() -> #ui::Registry {
            let mut registry = #ui::Registry::ui_set(#specifier);
            #calls
            registry
        }

        /// The app's UI set, which nsh's generated workspace calls
        /// (`#[native_module]`).
        #[doc(hidden)]
        pub fn #entry() -> #ui::Registry {
            #public()
        }

        #at_root
    }
}

/// Whether `specifier` is one an import can name the set by: a bare
/// specifier (`gallery/native`, `@acme/ui/forms`), not a path or URL, and
/// not nsh's own (`nsh`, `nsh/...`).
fn check_specifier(specifier: &str) -> Result<(), String> {
    let wanted = "a bare import specifier such as \"my-app/native\" or \"@acme/ui\"";
    if specifier.is_empty() {
        return Err(format!("the specifier is empty: {wanted}"));
    }
    if specifier == "nsh" || specifier.starts_with("nsh/") {
        return Err(format!(
            "`{specifier}` is nsh's own: the app's set needs a specifier of its own ({wanted})"
        ));
    }
    if specifier.starts_with('.') {
        return Err(format!(
            "`{specifier}` is a relative path: it must be {wanted}"
        ));
    }
    let segments: Vec<_> = specifier.split('/').collect();
    let scoped = specifier.starts_with('@');
    if scoped && segments.len() < 2 {
        return Err(format!(
            "`{specifier}`: a scoped specifier names a package (`@scope/name`)"
        ));
    }
    for (i, segment) in segments.iter().enumerate() {
        let name = if i == 0 && scoped {
            &segment[1..]
        } else {
            segment
        };
        if name.is_empty() || name == "." || name == ".." {
            return Err(format!("`{specifier}` is not {wanted}"));
        }
        if let Some(c) = name
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~')))
        {
            return Err(format!("`{specifier}` has `{c}`: it must be {wanted}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::{Item, check_specifier, expand};

    /// The error `#[native_module("app/ui")]` on `item` gives, if any.
    fn error(item: Item) -> Option<String> {
        expand(parse_quote!("app/ui"), item)
            .err()
            .map(|e| e.to_string())
    }

    // What the module form makes is tested as it runs, in
    // `tests/macros/native_module.rs`; here are its errors.

    #[test]
    fn a_part_has_the_signature_of_the_set_s_function() {
        for (part, wanted) in [
            (
                parse_quote!(
                    fn part(registry: &mut Registry) -> bool {
                        true
                    }
                ),
                "returns nothing",
            ),
            (
                parse_quote!(
                    fn part(registry: &mut Registry, more: u8) {}
                ),
                "takes one parameter",
            ),
            (
                parse_quote!(
                    fn part() {}
                ),
                "takes one parameter",
            ),
            (
                parse_quote!(
                    async fn part(registry: &mut Registry) {}
                ),
                "a plain `fn(registry: &mut Registry)`",
            ),
            (
                parse_quote!(
                    const fn part(registry: &mut Registry) {}
                ),
                "a plain `fn(registry: &mut Registry)`",
            ),
            (
                parse_quote!(
                    unsafe fn part(registry: &mut Registry) {}
                ),
                "a plain `fn(registry: &mut Registry)`",
            ),
            (
                parse_quote!(
                    extern "C" fn part(registry: &mut Registry) {}
                ),
                "a plain `fn(registry: &mut Registry)`",
            ),
            (
                parse_quote!(
                    unsafe extern "C" fn part(registry: &mut Registry, ...) {}
                ),
                "a plain `fn(registry: &mut Registry)`",
            ),
            (
                parse_quote!(
                    fn part<R>(registry: &mut R) {}
                ),
                "is not generic",
            ),
        ] {
            let part: syn::ItemFn = part;
            let e = error(parse_quote!(
                mod native {
                    #[part]
                    #part
                }
            ))
            .unwrap_or_else(|| panic!("no error for {}", quote::quote!(#part)));
            assert!(e.contains(wanted), "{e}");
        }
    }

    /// A function not marked `#[part]` is the module's own, of any shape
    /// and visibility.
    #[test]
    fn only_a_function_marked_part_is_a_part() {
        assert_eq!(
            error(parse_quote!(
                mod native {
                    #[part]
                    fn button(registry: &mut Registry) {
                        helper(registry);
                    }

                    pub fn helper(registry: &mut Registry) -> usize {
                        0
                    }

                    pub async fn load(url: &str) {}
                }
            )),
            None
        );
    }

    #[test]
    fn a_module_has_a_part_and_its_items_inline() {
        for (item, wanted) in [
            (
                parse_quote!(
                    mod native {
                        pub fn helper(registry: &mut Registry) {}
                    }
                ),
                "has no part",
            ),
            (
                parse_quote!(
                    mod native;
                ),
                "an inline module",
            ),
            (
                parse_quote!(
                    struct Native;
                ),
                "or on an inline module",
            ),
            (
                parse_quote!(
                    mod native {
                        #[part]
                        struct Button;
                    }
                ),
                "`#[part]` goes on a function",
            ),
            (
                parse_quote!(
                    mod native {
                        #[part(name = "b")]
                        fn button(registry: &mut Registry) {}
                    }
                ),
                "`#[part]` takes no arguments",
            ),
        ] {
            let e = error(item).unwrap();
            assert!(e.contains(wanted), "{e}");
        }
    }

    #[test]
    fn specifiers_are_bare_and_not_nshs() {
        for ok in [
            "gallery/native",
            "app",
            "@acme/ui",
            "@acme/ui/forms",
            "my-app_2/v1.0",
        ] {
            assert_eq!(check_specifier(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            "nsh",
            "nsh/base",
            "nsh/base/mobile",
            "./native",
            "../native",
            "/native",
            "app/",
            "app//native",
            "app/../x",
            "@acme",
            "@/ui",
            "https://x.io/a",
            "app native",
            "app\\native",
            ".hidden",
        ] {
            assert!(check_specifier(bad).is_err(), "{bad:?}");
        }
    }
}
