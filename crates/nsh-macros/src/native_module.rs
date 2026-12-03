//! `#[native_module("gallery/native")]`: the UI set of an app's crate
//! (`nsh.json` `"rust"`), which the workspace nsh generates for the app
//! (`nsh-cli` `rust_app.rs`) finds by a fixed name.

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{quote, quote_spanned};
use syn::{FnArg, Item, ItemFn, LitStr, ReturnType, ext::IdentExt, spanned::Spanned};

/// The entry the generated workspace calls
/// (`app_<package>::__nsh_native_module()`); keep in sync with
/// `rust_app.rs`.
const ENTRY: &str = "__nsh_native_module";

/// The public function that makes the set, at the crate's root, for tests
/// and other Rust code (`my_app_native::registry()`, as
/// `nsh_base::registry()`).
const PUBLIC: &str = "registry";

/// The hidden module of the parts of a set ([`expand_fn`]): a function per
/// part, by the part's name, which nsh's generated web runtime gates one by
/// one (`app::__nsh_native_parts::Button`), so a gate links only its part's
/// code; keep in sync with `rust_app.rs`.
const PARTS: &str = "__nsh_native_parts";

pub(crate) fn expand(specifier: LitStr, item: Item) -> syn::Result<TokenStream2> {
    check_specifier(&specifier.value()).map_err(|e| syn::Error::new(specifier.span(), e))?;
    match item {
        Item::Fn(item) => expand_fn(specifier, item),
        other => Err(syn::Error::new(
            other.span(),
            "`#[native_module]` goes on `fn native(registry: &mut Registry)`",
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

/// The set of one function. Each statement of its body that only
/// registers components on its parameter (`registry.register::<Button>();`,
/// `registry.register::<A>().register::<B>();`) becomes a hidden part per
/// component, and the rest of the body one more part, `__set`, which keeps
/// the statements' order: nsh's generated web runtime gates each part on
/// its own (`app::__nsh_native_parts::Button`), so a TSX app links only
/// the components it imports. A component registered any other way (in a
/// loop, a block, a helper function, under an attribute) is in `__set`,
/// linked whenever the app imports the set. Native runners link it all.
fn expand_fn(specifier: LitStr, item: ItemFn) -> syn::Result<TokenStream2> {
    check_signature(&item.sig)?;
    let ident = &item.sig.ident;
    let doc = format!(
        " The crate's UI set: what TSX imports as `{}` (`#[native_module]` on `{ident}`), as \
         `nsh` serves it: what tests run next to nsh's own sets (`nsh_base::registry()`).",
        specifier.value()
    );
    let Some(split) = split_body(&item) else {
        let calls = quote!(#ident(&mut registry););
        let entries = entries(&specifier, &doc, calls);
        return Ok(quote! {
            #item
            #entries
        });
    };
    let span = Span::call_site();
    let ui = quote!(::nsh_core::element);
    let parts_mod = syn::Ident::new(PARTS, span);
    let Split {
        param,
        uses,
        rest,
        components,
    } = split;
    let mut names: Vec<String> = Vec::new();
    let mut fns = Vec::new();
    let mut wrappers = Vec::new();
    let mut calls = Vec::new();
    let set_fn = syn::Ident::new("__nsh_native_part___set", span);
    fns.push(quote! {
        #[doc(hidden)]
        #[allow(unused_variables, unused_mut, unused_imports, non_snake_case, reason = "made by `#[native_module]`")]
        fn #set_fn(#param: &mut #ui::Registry) {
            #(#uses)*
            #(#rest)*
        }
    });
    wrappers.push(quote! {
        #[inline]
        pub fn __set(registry: &mut #ui::Registry) {
            super::#set_fn(registry)
        }
    });
    calls.push(
        quote!(#ui::__private::native_module_part(&mut registry, "__set", #parts_mod::__set);),
    );
    for ty in &components {
        let base = type_name(ty);
        let mut name = base.clone();
        let mut n = 1;
        while names.contains(&name) || name == "__set" {
            n += 1;
            name = format!("{base}_{n}");
        }
        names.push(name.clone());
        let wrapper = syn::Ident::new_raw(&name, span);
        let inner = syn::Ident::new(&format!("__nsh_native_part_{name}"), span);
        fns.push(quote! {
            #[doc(hidden)]
            #[allow(unused_imports, non_snake_case, reason = "made by `#[native_module]`")]
            fn #inner(#param: &mut #ui::Registry) {
                #(#uses)*
                #param.register::<#ty>();
            }
        });
        wrappers.push(quote! {
            #[inline]
            #[allow(non_snake_case, reason = "named after its component")]
            pub fn #wrapper(registry: &mut #ui::Registry) {
                super::#inner(registry)
            }
        });
        calls.push(
            quote!(#ui::__private::native_module_part(&mut registry, #name, #parts_mod::#wrapper);),
        );
    }
    let calls = quote! {
        #ui::__private::native_module_parts(&mut registry);
        #(#calls)*
    };
    let entries = entries(&specifier, &doc, calls);
    Ok(quote! {
        #item
        #(#fns)*

        /// The parts of the crate's UI set, each on its own: nsh's generated
        /// web runtime gates them one by one (`#[native_module]`).
        #[doc(hidden)]
        pub mod #parts_mod {
            #(#wrappers)*
        }

        #entries
    })
}

/// A body [`split_body`] splits: its parameter, its `use`s (each part
/// repeats them), its statements left for `__set` and the components it
/// registers directly, in order.
struct Split {
    param: syn::Ident,
    uses: Vec<syn::Stmt>,
    rest: Vec<syn::Stmt>,
    components: Vec<syn::Type>,
}

/// Splits `item`'s body ([`expand_fn`]), or none when it registers no
/// component directly or its parameter is not a plain name.
fn split_body(item: &ItemFn) -> Option<Split> {
    let Some(FnArg::Typed(arg)) = item.sig.inputs.first() else {
        return None;
    };
    let syn::Pat::Ident(pat) = &*arg.pat else {
        return None;
    };
    if pat.by_ref.is_some() || pat.subpat.is_some() {
        return None;
    }
    let param = pat.ident.clone();
    let mut uses = Vec::new();
    let mut rest = Vec::new();
    let mut components = Vec::new();
    for stmt in &item.block.stmts {
        if let syn::Stmt::Item(Item::Use(u)) = stmt {
            uses.push(stmt.clone());
            rest.push(syn::Stmt::Item(Item::Use(u.clone())));
            continue;
        }
        match registrations(stmt, &param) {
            Some(types) => components.extend(types),
            None => rest.push(stmt.clone()),
        }
    }
    // `rest` repeats the uses: drop them from `uses` there.
    rest.retain(|s| !matches!(s, syn::Stmt::Item(Item::Use(_))));
    if components.is_empty() {
        return None;
    }
    Some(Split {
        param,
        uses,
        rest,
        components,
    })
}

/// The components `stmt` registers when that is all it does:
/// `param.register::<A>().register::<B>();`, without attributes.
fn registrations(stmt: &syn::Stmt, param: &syn::Ident) -> Option<Vec<syn::Type>> {
    let syn::Stmt::Expr(expr, Some(_)) = stmt else {
        return None;
    };
    let mut types = Vec::new();
    let mut expr = expr;
    loop {
        match expr {
            syn::Expr::MethodCall(call)
                if call.attrs.is_empty() && call.method == "register" && call.args.is_empty() =>
            {
                let turbofish = call.turbofish.as_ref()?;
                if turbofish.args.len() != 1 {
                    return None;
                }
                let syn::GenericArgument::Type(ty) = turbofish.args.first()? else {
                    return None;
                };
                types.push(ty.clone());
                expr = &call.receiver;
            }
            syn::Expr::Path(path)
                if path.attrs.is_empty() && path.qself.is_none() && path.path.is_ident(param) =>
            {
                types.reverse();
                return Some(types);
            }
            _ => return None,
        }
    }
}

/// The name of the part of component `ty`: its type's last name, ASCII
/// (a gate in the web runtime is named after it), else `component`.
fn type_name(ty: &syn::Type) -> String {
    let name = match ty {
        syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.unraw().to_string()),
        _ => None,
    };
    name.filter(|n| n.is_ascii())
        .unwrap_or_else(|| "component".to_owned())
}

/// What every set makes: `registry()`, the entry nsh's generated workspace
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

    use super::{check_specifier, split_body};

    /// The components `item` is split into, and how many statements are
    /// left for `__set`.
    fn split(item: syn::ItemFn) -> Option<(Vec<String>, usize)> {
        split_body(&item).map(|s| {
            (
                s.components
                    .iter()
                    .map(|t| quote::quote!(#t).to_string().replace(' ', ""))
                    .collect(),
                s.rest.len(),
            )
        })
    }

    #[test]
    fn each_direct_registration_is_a_part() {
        assert_eq!(
            split(parse_quote!(
                fn native(registry: &mut Registry) {
                    use crate::ui::*;
                    registry.tokens_from(TOKENS);
                    registry.register::<Button>().register::<ui::DatePicker>();
                    registry.register::<Badge>();
                    registry.setup(|| ());
                }
            )),
            Some((
                vec!["Button".into(), "ui::DatePicker".into(), "Badge".into()],
                2
            ))
        );
    }

    /// A registration the macro does not see as one stays in `__set`.
    #[test]
    fn other_registrations_stay_in_the_set() {
        assert_eq!(
            split(parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<Button>();
                    r.register::<Chart>().setup(|| ());
                    #[cfg(feature = "maps")]
                    r.register::<Map>();
                    for f in ALL {
                        f(r);
                    }
                    other.register::<Badge>();
                }
            )),
            Some((vec!["Button".into()], 4))
        );
        assert_eq!(
            split(parse_quote!(
                fn native(registry: &mut Registry) {
                    registry.setup(|| ());
                }
            )),
            None
        );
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
