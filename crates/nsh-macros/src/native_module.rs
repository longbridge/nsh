//! `#[native_module("gallery/native")]`: the UI set of an app's crate
//! (`nsh.json` `"rust"`), which the workspace nsh generates for the app
//! (`nsh-cli` `rust_app.rs`) finds by a fixed name.

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{quote, quote_spanned};
use syn::{FnArg, Item, ItemFn, ItemMod, LitStr, ReturnType, Visibility, spanned::Spanned};

/// The entry the generated workspace calls
/// (`app_<package>::__nsh_native_module()`); keep in sync with
/// `rust_app.rs`.
const ENTRY: &str = "__nsh_native_module";

/// The public function that makes the set, at the crate's root, for tests
/// and other Rust code (`my_app_native::registry()`, as
/// `nsh_base::registry()`).
const PUBLIC: &str = "registry";

/// The hidden module of the parts of a set made from a module: each part's
/// function, by its name, which nsh's generated web runtime gates one by
/// one (`app::__nsh_native_parts::charts`); keep in sync with `rust_app.rs`.
const PARTS: &str = "__nsh_native_parts";

/// The hidden function that lists the parts of a set made from a module,
/// `(name, function)` in order, for nsh's describe program; keep in sync
/// with `rust_app.rs`.
const PART_TABLE: &str = "__nsh_native_part_table";

pub(crate) fn expand(specifier: LitStr, item: Item) -> syn::Result<TokenStream2> {
    check_specifier(&specifier.value()).map_err(|e| syn::Error::new(specifier.span(), e))?;
    match item {
        Item::Fn(item) => expand_fn(specifier, item),
        Item::Mod(item) => expand_mod(specifier, item),
        other => Err(syn::Error::new(
            other.span(),
            "`#[native_module]` goes on `fn native(registry: &mut Registry)` or on an inline module of such functions, one per part",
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

/// The set of a module: one part per `pub fn` of it, in order. Besides the
/// entries of [`expand_fn`], it makes [`PARTS`], which re-exports each
/// part's function so that generated code can name one part alone (a web
/// runtime's gate links only its part's code), and [`PART_TABLE`].
fn expand_mod(specifier: LitStr, item: ItemMod) -> syn::Result<TokenStream2> {
    let Some((_, content)) = &item.content else {
        return Err(syn::Error::new(
            item.span(),
            "`#[native_module]` goes on an inline module (`mod native { ... }`), whose `pub fn`s are the set's parts",
        ));
    };
    let module = &item.ident;
    let mut parts = Vec::new();
    for inner in content {
        if let Item::Fn(f) = inner
            && matches!(f.vis, Visibility::Public(_))
        {
            check_signature(&f.sig)?;
            parts.push(f.sig.ident.clone());
        }
    }
    if parts.is_empty() {
        return Err(syn::Error::new(
            item.span(),
            "`#[native_module]`'s module has no part: each `pub fn name(registry: &mut Registry)` in it is one",
        ));
    }
    let span = Span::call_site();
    let ui = quote!(::nsh_core::element);
    let calls = quote!(#(#module::#parts(&mut registry);)*);
    let doc = format!(
        " The crate's UI set: what TSX imports as `{}` (`#[native_module]` on `mod {module}`, \
         every part), as `nsh` serves it: what tests run next to nsh's own sets \
         (`nsh_base::registry()`).",
        specifier.value()
    );
    let entries = entries(&specifier, &doc, calls);
    let parts_mod = syn::Ident::new(PARTS, span);
    let table = syn::Ident::new(PART_TABLE, span);
    let names: Vec<String> = parts.iter().map(|p| p.to_string()).collect();
    Ok(quote! {
        #item
        #entries

        /// The parts of the crate's UI set, each on its own: nsh's generated
        /// web runtime gates them one by one (`#[native_module]`).
        #[doc(hidden)]
        pub mod #parts_mod {
            pub use super::#module::{#(#parts),*};
        }

        /// The parts of the crate's UI set by name, in order, for nsh's
        /// describe program (`#[native_module]`).
        #[doc(hidden)]
        pub fn #table() -> ::std::vec::Vec<(&'static str, fn(&mut #ui::Registry))> {
            ::std::vec![#((#names, #module::#parts as fn(&mut #ui::Registry))),*]
        }
    })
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

    /// What `#[native_module("app/ui")]` on `item` makes, or its error.
    fn expanded(item: Item) -> Result<String, String> {
        expand(parse_quote!("app/ui"), item)
            .map(|code| code.to_string())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn a_module_makes_a_part_of_each_public_function() {
        let code = expanded(parse_quote! {
            mod native {
                use super::*;

                pub fn button(registry: &mut Registry) {
                    registry.register::<Button>();
                    helper(registry);
                }

                /// A helper of any shape: not public, not a part.
                fn helper(registry: &mut Registry) -> usize {
                    0
                }

                pub(crate) fn shared() {}

                pub struct Button;

                pub fn dialog(registry: &mut Registry) {}
            }
        })
        .unwrap();
        // The whole set calls every part, in order.
        assert!(
            code.contains(
                "native :: button (& mut registry) ; native :: dialog (& mut registry) ;"
            ),
            "{code}"
        );
        assert!(
            code.contains(
                "pub mod __nsh_native_parts { pub use super :: native :: { button , dialog } ; }"
            ),
            "{code}"
        );
        assert!(
            code.contains("(\"button\" , native :: button as fn"),
            "{code}"
        );
        assert!(
            code.contains("(\"dialog\" , native :: dialog as fn"),
            "{code}"
        );
        for helper in [
            "\"helper\"",
            "\"shared\"",
            "native :: helper (",
            "native :: shared (",
        ] {
            assert!(!code.contains(helper), "{helper} in {code}");
        }
    }

    #[test]
    fn a_function_makes_no_parts() {
        let code = expanded(parse_quote! {
            fn native(registry: &mut Registry) {}
        })
        .unwrap();
        assert!(code.contains("native (& mut registry) ;"), "{code}");
        assert!(!code.contains("__nsh_native_parts"), "{code}");
        assert!(!code.contains("__nsh_native_part_table"), "{code}");
    }

    #[test]
    fn a_part_has_the_signature_of_the_set_s_function() {
        for (part, error) in [
            (
                parse_quote!(
                    pub fn part(registry: &mut Registry) -> bool {
                        true
                    }
                ),
                "returns nothing",
            ),
            (
                parse_quote!(
                    pub fn part(registry: &mut Registry, more: u8) {}
                ),
                "takes one parameter",
            ),
            (
                parse_quote!(
                    pub fn part() {}
                ),
                "takes one parameter",
            ),
            (
                parse_quote!(
                    pub async fn part(registry: &mut Registry) {}
                ),
                "a plain `fn(registry: &mut Registry)`",
            ),
            (
                parse_quote!(
                    pub const fn part(registry: &mut Registry) {}
                ),
                "a plain `fn(registry: &mut Registry)`",
            ),
            (
                parse_quote!(
                    pub fn part<R>(registry: &mut R) {}
                ),
                "is not generic",
            ),
        ] {
            let part: syn::ItemFn = part;
            let e = expanded(parse_quote!(
                mod native {
                    #part
                }
            ))
            .unwrap_err();
            assert!(e.contains(error), "{e}");
        }
    }

    #[test]
    fn a_module_has_a_part_and_its_items_inline() {
        let e = expanded(parse_quote!(
            mod native {
                fn helper(registry: &mut Registry) {}
            }
        ))
        .unwrap_err();
        assert!(e.contains("has no part"), "{e}");
        let e = expanded(parse_quote!(
            mod native;
        ))
        .unwrap_err();
        assert!(e.contains("an inline module"), "{e}");
        let e = expanded(parse_quote!(
            struct Native;
        ))
        .unwrap_err();
        assert!(e.contains("or on an inline module"), "{e}");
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
