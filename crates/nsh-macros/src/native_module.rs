//! `#[native_module("gallery/native")]`: the UI set of an app's crate
//! (`nsh.json` `"rust"`), which the workspace nsh generates for the app
//! (`nsh-cli` `rust_app.rs`) finds by a fixed name.

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{quote, quote_spanned};
use syn::{
    FnArg, Item, ItemFn, LitStr, ReturnType,
    ext::IdentExt,
    spanned::Spanned,
    visit::{self, Visit},
};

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

/// The set of one function. Each statement of its body that registers on
/// its parameter through a chain of the registry's own methods
/// (`registry.register::<Button>();`, `registry.register::<A>().module::<M>();`)
/// gives each component it registers a hidden part of its own, and the
/// rest of the body (the chains' other calls among it, in order) one
/// more part, `__set`, which any import of the set keeps: nsh's generated
/// web runtime gates each part on its own (`app::__nsh_native_parts::Button`),
/// so a TSX app links only the components it imports. A component
/// registered any other way (in a loop, a block, a helper function, under
/// an attribute) is in `__set`. A body the split could change the meaning
/// of ([`split_body`]) is one part, linked whole. Native runners link it
/// all.
fn expand_fn(specifier: LitStr, mut item: ItemFn) -> syn::Result<TokenStream2> {
    check_signature(&item.sig)?;
    let ident = item.sig.ident.clone();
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
    // `registry()` runs the parts, not the function, which is left for
    // other Rust code to call.
    item.attrs.push(syn::parse_quote!(
        #[allow(dead_code, reason = "`#[native_module]` registers the set by its parts")]
    ));
    let span = Span::call_site();
    let ui = quote!(::nsh_core::element);
    let parts_mod = syn::Ident::new(PARTS, span);
    let Split {
        param,
        uses,
        rest,
        components,
    } = split;
    // Each part repeats the body's `use`s, which some parts do not need.
    let unused_imports = (!uses.is_empty()).then(|| quote!(unused_imports,));
    let mut names: Vec<String> = Vec::new();
    let mut fns = Vec::new();
    let mut wrappers = Vec::new();
    let mut calls = Vec::new();
    if !rest.is_empty() {
        let set_fn = syn::Ident::new("__nsh_native_part___set", span);
        // The user's own code in it warns in the function it was taken from.
        let unused_param =
            (!rest.iter().any(|s| mentions(quote!(#s), &param))).then(|| quote!(unused_variables,));
        let allow = (unused_imports.is_some() || unused_param.is_some()).then(|| {
            quote!(#[allow(#unused_imports #unused_param reason = "made by `#[native_module]`")])
        });
        fns.push(quote! {
            #[doc(hidden)]
            #allow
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
        calls.push(quote!(#ui::__private::native_module_rest(&mut registry, #parts_mod::__set);));
    }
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
            #[allow(#unused_imports non_snake_case, reason = "made by `#[native_module]`")]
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

/// The methods of the registry that register into it and return it
/// (`Registry`'s, and those nsh's crates add to it): a statement of a
/// chain of them on the parameter is split ([`chain`]), and the body
/// calls no other method on the parameter ([`Check`]). Keep in sync
/// with `Registry`.
const CHAIN: &[&str] = &[
    "register",
    "module",
    "class",
    "reexport",
    "submodule",
    "native_values",
    "assets",
    "assets_for",
    "tokens_from",
    "scrollbars_from",
    "setup",
    "gpu_renderer_source",
    "fake",
    // `nsh_gpu::GpuRegistry`, `nsh_base`'s `RichExtensionRegistry`.
    "gpu_renderer",
    "rich_extension",
];

/// The macros a split body may call outside closures: the standard
/// library's and `log`'s, and nsh's `assets!`, which expand to an
/// expression that neither leaves the function nor declares what later
/// statements use. Any other could ([`Check`]).
const SAFE_MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "format",
    "format_args",
    "print",
    "println",
    "eprint",
    "eprintln",
    "dbg",
    "vec",
    "concat",
    "stringify",
    "include_str",
    "include_bytes",
    "env",
    "option_env",
    "line",
    "column",
    "file",
    "module_path",
    "cfg",
    "matches",
    "panic",
    "unreachable",
    "todo",
    "unimplemented",
    "trace",
    "debug",
    "info",
    "warn",
    "error",
    "log",
    "assets",
    "asset",
];

/// Splits `item`'s body ([`expand_fn`]), or none when it registers no
/// component directly, or when the split could change what it does
/// ([`registry()`](PUBLIC) runs `__set` first, then the components): its
/// parameter is not a plain name, a statement leaves the body early or
/// rebinds the parameter, it declares an item other than a `use` (the
/// parts could not name it), or it calls a macro or reads the registry
/// in a way [`Check`] cannot see through.
fn split_body(item: &ItemFn) -> Option<Split> {
    let Some(FnArg::Typed(arg)) = item.sig.inputs.first() else {
        return None;
    };
    let syn::Pat::Ident(pat) = &*arg.pat else {
        return None;
    };
    if pat.by_ref.is_some() || pat.mutability.is_some() || pat.subpat.is_some() {
        return None;
    }
    let param = pat.ident.clone();
    let mut check = Check::new(&param);
    let mut uses = Vec::new();
    let mut rest = Vec::new();
    let mut components = Vec::new();
    for stmt in &item.block.stmts {
        match stmt {
            syn::Stmt::Item(Item::Use(_)) => {
                uses.push(stmt.clone());
                continue;
            }
            syn::Stmt::Item(_) => return None,
            syn::Stmt::Local(local) if binds(&local.pat, &param) => return None,
            _ => {}
        }
        check.visit_stmt(stmt);
        if check.unsplittable {
            return None;
        }
        match chain(stmt, &param) {
            Some(links) => {
                for link in links {
                    match link {
                        Link::Component(ty) => components.push(ty),
                        Link::Call(stmt) => rest.push(stmt),
                    }
                }
            }
            None => rest.push(stmt.clone()),
        }
    }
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

/// A call of a chain on the parameter ([`chain`]).
enum Link {
    /// `.register::<C>()`: a part of its own.
    Component(syn::Type),
    /// Any other, on the parameter: `registry.module::<M>();`, for `__set`.
    Call(syn::Stmt),
}

/// The calls of `stmt`, in order, when it is a chain of the registry's
/// own methods ([`CHAIN`]) on `param` that registers a component:
/// `param.register::<A>().module::<M>().register::<B>();`, without
/// attributes.
fn chain(stmt: &syn::Stmt, param: &syn::Ident) -> Option<Vec<Link>> {
    let syn::Stmt::Expr(expr, Some(semi)) = stmt else {
        return None;
    };
    let mut links = Vec::new();
    let mut expr = expr;
    loop {
        match expr {
            syn::Expr::MethodCall(call)
                if call.attrs.is_empty() && CHAIN.iter().any(|m| call.method == m) =>
            {
                if call.method == "register" {
                    let turbofish = call.turbofish.as_ref()?;
                    let mut args = turbofish.args.iter();
                    let (Some(syn::GenericArgument::Type(ty)), None) = (args.next(), args.next())
                    else {
                        return None;
                    };
                    if !call.args.is_empty() {
                        return None;
                    }
                    links.push(Link::Component(ty.clone()));
                } else {
                    let mut call = call.clone();
                    call.receiver = Box::new(syn::parse_quote!(#param));
                    links.push(Link::Call(syn::Stmt::Expr(
                        syn::Expr::MethodCall(call),
                        Some(*semi),
                    )));
                }
                expr = &call.receiver;
            }
            syn::Expr::Path(path)
                if path.attrs.is_empty() && path.qself.is_none() && path.path.is_ident(param) =>
            {
                if !links.iter().any(|l| matches!(l, Link::Component(_))) {
                    return None;
                }
                links.reverse();
                return Some(links);
            }
            _ => return None,
        }
    }
}

/// Whether pattern `pat` binds `name`.
fn binds(pat: &syn::Pat, name: &syn::Ident) -> bool {
    struct Binds<'a>(&'a syn::Ident, bool);
    impl<'ast> Visit<'ast> for Binds<'_> {
        fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
            self.1 |= pat.ident == *self.0;
            visit::visit_pat_ident(self, pat);
        }
    }
    let mut binds = Binds(name, false);
    binds.visit_pat(pat);
    binds.1
}

/// Whether `tokens` name `ident` anywhere.
fn mentions(tokens: TokenStream2, ident: &syn::Ident) -> bool {
    tokens.into_iter().any(|t| match t {
        proc_macro2::TokenTree::Ident(i) => i == *ident,
        proc_macro2::TokenTree::Group(g) => mentions(g.stream(), ident),
        _ => false,
    })
}

/// Finds what in a body makes splitting it unsafe ([`split_body`]): a
/// `return` or `?` that leaves the body (one in a closure or an `async`
/// block leaves that), a `break` or `continue` outside a loop, a macro
/// other than [`SAFE_MACROS`] outside closures, or one that names the
/// parameter, a call on the parameter of a method other than the
/// registry's own ([`CHAIN`]: it may read what the parts register after
/// it), and an assignment, swap or replacement of what the parameter
/// points to.
struct Check<'a> {
    param: &'a syn::Ident,
    /// The closures and `async` or `const` blocks around what is visited:
    /// what leaves them does not leave the body.
    inner: usize,
    /// The loops and labeled blocks around it.
    loops: usize,
    unsplittable: bool,
}

impl<'a> Check<'a> {
    fn new(param: &'a syn::Ident) -> Self {
        Self {
            param,
            inner: 0,
            loops: 0,
            unsplittable: false,
        }
    }

    /// Whether `expr` is the parameter, or a chain of [`CHAIN`] on it
    /// (which returns it).
    fn rooted(&self, expr: &syn::Expr) -> bool {
        match expr {
            syn::Expr::Path(p) => p.qself.is_none() && p.path.is_ident(self.param),
            syn::Expr::MethodCall(c) => {
                CHAIN.iter().any(|m| c.method == m) && self.rooted(&c.receiver)
            }
            syn::Expr::Paren(p) => self.rooted(&p.expr),
            syn::Expr::Reference(r) => self.rooted(&r.expr),
            syn::Expr::Unary(u) => self.rooted(&u.expr),
            _ => false,
        }
    }

    fn nested(&mut self, visit: impl FnOnce(&mut Self)) {
        let loops = std::mem::take(&mut self.loops);
        self.inner += 1;
        visit(self);
        self.inner -= 1;
        self.loops = loops;
    }

    fn in_loop(&mut self, visit: impl FnOnce(&mut Self)) {
        self.loops += 1;
        visit(self);
        self.loops -= 1;
    }
}

impl<'ast> Visit<'ast> for Check<'_> {
    fn visit_expr_closure(&mut self, e: &'ast syn::ExprClosure) {
        self.nested(|c| visit::visit_expr_closure(c, e));
    }

    fn visit_expr_async(&mut self, e: &'ast syn::ExprAsync) {
        self.nested(|c| visit::visit_expr_async(c, e));
    }

    fn visit_expr_const(&mut self, e: &'ast syn::ExprConst) {
        self.nested(|c| visit::visit_expr_const(c, e));
    }

    // An item in a block is that block's: what it does is its own.
    fn visit_item(&mut self, _: &'ast Item) {}

    fn visit_expr_return(&mut self, e: &'ast syn::ExprReturn) {
        self.unsplittable |= self.inner == 0;
        visit::visit_expr_return(self, e);
    }

    fn visit_expr_try(&mut self, e: &'ast syn::ExprTry) {
        self.unsplittable |= self.inner == 0;
        visit::visit_expr_try(self, e);
    }

    fn visit_expr_break(&mut self, e: &'ast syn::ExprBreak) {
        self.unsplittable |= self.loops == 0;
        visit::visit_expr_break(self, e);
    }

    fn visit_expr_continue(&mut self, e: &'ast syn::ExprContinue) {
        self.unsplittable |= self.loops == 0;
        visit::visit_expr_continue(self, e);
    }

    fn visit_expr_loop(&mut self, e: &'ast syn::ExprLoop) {
        self.in_loop(|c| visit::visit_expr_loop(c, e));
    }

    fn visit_expr_while(&mut self, e: &'ast syn::ExprWhile) {
        self.in_loop(|c| visit::visit_expr_while(c, e));
    }

    fn visit_expr_for_loop(&mut self, e: &'ast syn::ExprForLoop) {
        self.in_loop(|c| visit::visit_expr_for_loop(c, e));
    }

    fn visit_expr_block(&mut self, e: &'ast syn::ExprBlock) {
        if e.label.is_some() {
            self.in_loop(|c| visit::visit_expr_block(c, e));
        } else {
            visit::visit_expr_block(self, e);
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let safe = mac
            .path
            .segments
            .last()
            .is_some_and(|s| SAFE_MACROS.iter().any(|m| s.ident == m));
        self.unsplittable |= (self.inner == 0 && !safe) || mentions(mac.tokens.clone(), self.param);
        visit::visit_macro(self, mac);
    }

    fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
        self.unsplittable |= self.rooted(&e.receiver) && !CHAIN.iter().any(|m| e.method == m);
        visit::visit_expr_method_call(self, e);
    }

    fn visit_expr_assign(&mut self, e: &'ast syn::ExprAssign) {
        let left = &e.left;
        self.unsplittable |= mentions(quote!(#left), self.param);
        visit::visit_expr_assign(self, e);
    }

    fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
        let replaces = match &*e.func {
            syn::Expr::Path(p) => p
                .path
                .segments
                .last()
                .is_some_and(|s| ["swap", "replace", "take"].iter().any(|m| s.ident == m)),
            _ => false,
        };
        self.unsplittable |= replaces && e.args.iter().any(|a| mentions(quote!(#a), self.param));
        visit::visit_expr_call(self, e);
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

    use super::{check_specifier, split_body, type_name};

    /// The parts `item` is split into: its components' names, and whether
    /// it has `__set`; none when it is not split.
    fn split(item: syn::ItemFn) -> Option<(Vec<String>, bool)> {
        split_body(&item).map(|s| {
            (
                s.components.iter().map(type_name).collect(),
                !s.rest.is_empty(),
            )
        })
    }

    #[test]
    fn each_component_of_a_chain_on_the_parameter_is_a_part() {
        assert_eq!(
            split(parse_quote!(
                fn native(registry: &mut Registry) {
                    use crate::ui::*;
                    registry.register::<Button>().register::<ui::DatePicker>();
                    registry.register::<Badge>();
                }
            )),
            Some((
                vec!["Button".into(), "DatePicker".into(), "Badge".into()],
                false
            ))
        );
        // The chain's other calls are `__set`'s.
        let item: syn::ItemFn = parse_quote!(
            fn native(r: &mut Registry) {
                r.tokens_from(TOKENS)
                    .register::<Button>()
                    .module::<Labels>()
                    .register::<Chart>()
                    .gpu_renderer("scene", Scene::new);
                r.setup(|| ());
            }
        );
        let split = split_body(&item).unwrap();
        assert_eq!(split.components.len(), 2);
        let rest: Vec<syn::Stmt> = vec![
            parse_quote!(r.tokens_from(TOKENS);),
            parse_quote!(r.module::<Labels>();),
            parse_quote!(r.gpu_renderer("scene", Scene::new);),
            parse_quote!(r.setup(|| ());),
        ];
        assert_eq!(split.rest, rest);
    }

    /// A registration the macro does not see as one is `__set`'s.
    #[test]
    fn other_registrations_are_the_sets() {
        assert_eq!(
            split(parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<Button>();
                    #[cfg(feature = "maps")]
                    r.register::<Map>();
                    for f in ALL {
                        f(r);
                    }
                    other.register::<Badge>();
                    log::info!("registered");
                }
            )),
            Some((vec!["Button".into()], true))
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

    /// A body whose split could change what it does is not split.
    #[test]
    fn a_body_the_split_could_change_is_not_split() {
        let unsplit: [syn::ItemFn; 11] = [
            parse_quote!(
                fn native(r: &mut Registry) {
                    if SKIP {
                        return;
                    }
                    r.register::<A>();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    let Some(x) = X else { return };
                    r.register::<A>();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    let r = &mut *OTHER;
                    r.register::<A>();
                }
            ),
            parse_quote!(
                fn native(mut r: &mut Registry) {
                    r.register::<A>();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    type Local = A;
                    r.register::<Local>();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    my_macro!();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    log::info!("{:?}", r);
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    let n = r.specs().len();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>().custom(|| ());
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    *r = Registry::ui_set("x");
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    std::mem::swap(r, &mut other);
                }
            ),
        ];
        for item in unsplit {
            assert!(split_body(&item).is_none(), "{}", quote::quote!(#item));
        }
        // What leaves a closure, an `async` block or a loop does not leave
        // the body.
        assert_eq!(
            split(parse_quote!(
                fn native(r: &mut Registry) {
                    r.setup(|| {
                        if SKIP {
                            return;
                        }
                        my_macro!();
                    });
                    for x in ALL {
                        if x {
                            break;
                        }
                    }
                    r.register::<A>();
                }
            )),
            Some((vec!["A".into()], true))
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
