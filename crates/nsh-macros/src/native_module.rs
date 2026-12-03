//! `#[native_module("gallery/native")]`: the UI set of an app's crate
//! (`nsh.json` `"rust"`), which the workspace nsh generates for the app
//! (`nsh-cli` `rust_app.rs`) finds by a fixed name.

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote, quote_spanned};
use syn::{FnArg, ItemFn, LitStr, ReturnType, spanned::Spanned};

/// The entry the generated workspace calls
/// (`app_<package>::__nsh_native_module()`); keep in sync with
/// `rust_app.rs`.
const ENTRY: &str = "__nsh_native_module";

/// The public function that makes the set, at the crate's root, for tests
/// and other Rust code (`my_app_native::registry()`, as
/// `nsh_base::registry()`).
const PUBLIC: &str = "registry";

pub(crate) fn expand(specifier: LitStr, item: ItemFn) -> syn::Result<TokenStream2> {
    check_specifier(&specifier.value()).map_err(|e| syn::Error::new(specifier.span(), e))?;
    let sig = &item.sig;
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
    let ident = &sig.ident;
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
    let parts = parts(&item, &ui);
    let public = syn::Ident::new(PUBLIC, span);
    let doc = format!(
        " The crate's UI set: what TSX imports as `{}` (`#[native_module]` on `{ident}`), as \
         `nsh` serves it: what tests run next to nsh's own sets (`nsh_base::registry()`).",
        specifier.value()
    );
    Ok(quote! {
        #item

        #[doc = #doc]
        pub fn #public() -> #ui::Registry {
            let mut registry = #ui::Registry::ui_set(#specifier);
            #ident(&mut registry);
            registry
        }

        /// The app's UI set, which nsh's generated workspace calls
        /// (`#[native_module]`).
        #[doc(hidden)]
        pub fn #entry() -> #ui::Registry {
            #public()
        }

        #parts

        #at_root
    })
}

/// The entry that lists the set's parts on the web (`rust_app.rs` calls
/// it next to [`ENTRY`]); keep in sync with `rust_app.rs`.
const PARTS: &str = "__nsh_native_module_parts";

/// The prefix of the function of each part (`__nsh_native_module_part_button`)
/// and the function of the base part, at the crate's root; keep in sync
/// with `rust_app.rs`.
const PART_FN: &str = "__nsh_native_module_part_";
const BASE_FN: &str = "__nsh_native_module_base";

/// The methods of `Registry` a part of its own registers: each call of one
/// in the function's chains is a part on the web. `view` is `register`'s
/// new name: both split, so a crate on either side of the rename keeps
/// its parts.
const PART_METHODS: &[&str] = &["register", "view", "module", "class"];

/// `__nsh_native_module_parts()`: the set in parts, which an app's web
/// runtime registers one gate each, so it links only those the app uses
/// (`nsh-cli` `web.rs`). The function's body is split when it is only
/// chains of calls on its parameter (`registry.register::<A>().module::<B>();`):
/// each `register` (or `view`), `module` and `class` call with only a type
/// (`::<Button>()`) is a part named by the type (`button`), and the other
/// calls make the base part (`""`), in their order. Any other body is the
/// base part alone: the set whole, as on native targets, which register
/// [`PUBLIC`]'s set.
fn parts(item: &ItemFn, ui: &TokenStream2) -> TokenStream2 {
    let entry = syn::Ident::new(PARTS, Span::call_site());
    let Some(Split { param, base, parts }) = split(item) else {
        let ident = &item.sig.ident;
        return quote! {
            /// The set in parts, for an app's web runtime (`#[native_module]`):
            /// one, the set whole.
            #[doc(hidden)]
            pub fn #entry() -> &'static [#ui::__private::NativeModulePart] {
                fn base(registry: &mut #ui::Registry) {
                    #ident(registry)
                }
                const PARTS: &[#ui::__private::NativeModulePart] = &[("", base)];
                PARTS
            }
        };
    };
    let base_fn = syn::Ident::new(BASE_FN, Span::call_site());
    let names: Vec<&str> = parts.iter().map(|(name, _)| name.as_str()).collect();
    let fns: Vec<syn::Ident> = names
        .iter()
        .map(|name| format_ident!("{PART_FN}{name}"))
        .collect();
    let calls = parts.iter().map(|(_, call)| call);
    // Each part a function of its own, next to the function it comes from
    // (the crate's root): the gate of the part in an app's web runtime
    // names it, and what the runtime does not name is not linked.
    quote! {
        /// What every app that imports the set registers on the web
        /// (`#[native_module]`).
        #[doc(hidden)]
        #[allow(unused_variables)]
        pub fn #base_fn(#param: &mut #ui::Registry) {
            #(#param #base;)*
        }

        #(
            /// A part of the set on the web (`#[native_module]`).
            #[doc(hidden)]
            pub fn #fns(#param: &mut #ui::Registry) {
                #param #calls;
            }
        )*

        /// The set in parts, for an app's web runtime (`#[native_module]`).
        #[doc(hidden)]
        pub fn #entry() -> &'static [#ui::__private::NativeModulePart] {
            const PARTS: &[#ui::__private::NativeModulePart] =
                &[("", #base_fn), #((#names, #fns)),*];
            PARTS
        }
    }
}

/// A body split into parts ([`split`]): each call as `.method::<T>(args)`.
struct Split {
    /// The function's parameter, which every call is on.
    param: syn::Ident,
    /// The calls of the base part.
    base: Vec<TokenStream2>,
    /// The other parts: name, call.
    parts: Vec<(String, TokenStream2)>,
}

/// `item`'s body in parts, when it is only chains of calls on its
/// parameter.
fn split(item: &ItemFn) -> Option<Split> {
    let param = match item.sig.inputs.first()? {
        FnArg::Typed(typed) => match &*typed.pat {
            syn::Pat::Ident(p)
                if p.attrs.is_empty() && p.by_ref.is_none() && p.subpat.is_none() =>
            {
                p.ident.clone()
            }
            _ => return None,
        },
        FnArg::Receiver(_) => return None,
    };
    let mut base = Vec::new();
    let mut parts: Vec<(String, TokenStream2)> = Vec::new();
    for stmt in &item.block.stmts {
        let syn::Stmt::Expr(expr, _) = stmt else {
            return None;
        };
        let mut calls = Vec::new();
        let mut at = expr;
        while let syn::Expr::MethodCall(call) = at {
            if !call.attrs.is_empty() {
                return None;
            }
            calls.push(call);
            at = &call.receiver;
        }
        match at {
            syn::Expr::Path(path)
                if path.attrs.is_empty() && path.qself.is_none() && path.path.is_ident(&param) => {}
            _ => return None,
        }
        if calls.is_empty() {
            return None;
        }
        for call in calls.into_iter().rev() {
            let method = &call.method;
            let turbofish = &call.turbofish;
            let args = &call.args;
            let tokens = quote!(.#method #turbofish (#args));
            match part_name(call) {
                Some(name) => {
                    let mut unique = name.clone();
                    let mut n = 1;
                    while parts.iter().any(|(taken, _)| *taken == unique) {
                        n += 1;
                        unique = format!("{name}_{n}");
                    }
                    parts.push((unique, tokens));
                }
                None => base.push(tokens),
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(Split { param, base, parts })
}

/// The name of the part `call` registers on its own (`register::<AlertDialog>()`:
/// `alert_dialog`), if it is one of [`PART_METHODS`] with only a type.
fn part_name(call: &syn::ExprMethodCall) -> Option<String> {
    if !call.args.is_empty() || !PART_METHODS.iter().any(|m| call.method == m) {
        return None;
    }
    let turbofish = call.turbofish.as_ref()?;
    let mut args = turbofish.args.iter();
    let (Some(syn::GenericArgument::Type(syn::Type::Path(ty))), None) = (args.next(), args.next())
    else {
        return None;
    };
    if ty.qself.is_some() {
        return None;
    }
    Some(snake_case(&ty.path.segments.last()?.ident.to_string()))
}

/// `name` (`AlertDialog`, `HTTPClient`) in snake case (`alert_dialog`,
/// `http_client`): the name of a part.
fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            let after_lower =
                i > 0 && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit());
            let before_lower = i > 0
                && chars[i - 1].is_uppercase()
                && chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if (after_lower || before_lower) && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out.trim_matches('_').to_owned()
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
    use super::{check_specifier, snake_case, split};

    /// The base calls and the parts (name, call) [`split`] makes of `item`,
    /// as text.
    struct Text {
        base: Vec<String>,
        parts: Vec<(String, String)>,
    }

    fn parts_of(item: syn::ItemFn) -> Option<Text> {
        let split = split(&item)?;
        Some(Text {
            base: split.base.iter().map(ToString::to_string).collect(),
            parts: split
                .parts
                .into_iter()
                .map(|(n, c)| (n, c.to_string()))
                .collect(),
        })
    }

    #[test]
    fn a_chain_is_a_part_per_registration_and_a_base_of_the_rest() {
        let Text { base, parts } = parts_of(syn::parse_quote! {
            fn native(registry: &mut Registry) {
                registry
                    .register::<AlertDialog>()
                    .reexport(&["x"], &[])
                    .module::<foundation::labels::Labels>()
                    .class::<Account>();
                registry.assets(assets!());
                registry.register::<components::toast::Toaster>();
            }
        })
        .unwrap();
        assert_eq!(
            base,
            [". reexport (& [\"x\"] , & [])", ". assets (assets ! ())"]
        );
        let names: Vec<&str> = parts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["alert_dialog", "labels", "account", "toaster"]);
        assert_eq!(
            parts[1].1,
            ". module :: < foundation :: labels :: Labels > ()"
        );
    }

    #[test]
    fn a_view_is_a_part_as_a_registration_is() {
        let Text { base, parts } = parts_of(syn::parse_quote! {
            fn native(registry: &mut Registry) {
                registry.view::<AlertDialog>().module::<Theme>().class::<Tally>();
            }
        })
        .unwrap();
        assert!(base.is_empty());
        let names: Vec<&str> = parts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["alert_dialog", "theme", "tally"]);
        assert_eq!(parts[0].1, ". view :: < AlertDialog > ()");
    }

    #[test]
    fn parts_of_the_same_name_are_numbered() {
        let Text { parts, .. } = parts_of(syn::parse_quote! {
            fn native(r: &mut Registry) {
                r.module::<a::Toasts>().module::<b::Toasts>().register::<Toasts>();
            }
        })
        .unwrap();
        let names: Vec<&str> = parts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["toasts", "toasts_2", "toasts_3"]);
    }

    #[test]
    fn other_bodies_are_not_split() {
        for item in [
            // Not only chains on the parameter.
            syn::parse_quote! {
                fn native(registry: &mut Registry) {
                    let r = registry;
                    r.register::<A>();
                }
            },
            syn::parse_quote! {
                fn native(registry: &mut Registry) {
                    registry.register::<A>();
                    helper(registry);
                }
            },
            syn::parse_quote! {
                fn native(registry: &mut Registry) {
                    for _ in 0..1 { registry.register::<A>(); }
                }
            },
            // Statements under `#[cfg]`.
            syn::parse_quote! {
                fn native(registry: &mut Registry) {
                    #[cfg(feature = "a")]
                    registry.register::<A>();
                }
            },
            syn::parse_quote! {
                fn native(registry: &mut Registry) {
                    #[cfg(feature = "a")]
                    {
                        registry.register::<A>();
                    }
                }
            },
            // Nothing a part of its own registers.
            syn::parse_quote! {
                fn native(registry: &mut Registry) {
                    registry.assets(assets!());
                }
            },
            syn::parse_quote! {
                fn native(registry: &mut Registry) {}
            },
            // A pattern, not a name.
            syn::parse_quote! {
                fn native(_: &mut Registry) {}
            },
        ] {
            let text = quote::ToTokens::to_token_stream(&item).to_string();
            assert!(parts_of(item).is_none(), "{text}");
        }
    }

    #[test]
    fn a_registration_with_arguments_or_without_a_type_is_the_bases() {
        let Text { base, parts } = parts_of(syn::parse_quote! {
            fn native(registry: &mut Registry) {
                registry.register::<A>().module::<B, C>().class::<<D as E>::F>();
            }
        })
        .unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(base.len(), 2);
    }

    #[test]
    fn part_names_are_snake_case() {
        for (name, snake) in [
            ("AlertDialog", "alert_dialog"),
            ("Button", "button"),
            ("HTTPClient", "http_client"),
            ("Tab2Strip", "tab2_strip"),
            ("snake_already", "snake_already"),
            ("OTPInput", "otp_input"),
        ] {
            assert_eq!(snake_case(name), snake, "{name}");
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
