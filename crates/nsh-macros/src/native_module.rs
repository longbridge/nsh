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

/// The hidden entry that makes the set of the crate from its parts, or
/// none when `#[native_module]` did not split its function: nsh's describe
/// program compares it with [`PUBLIC`]'s; keep in sync with `rust_app.rs`.
const SPLIT: &str = "__nsh_native_module_split";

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

/// The set of one function: `registry()` runs it as written. Each
/// statement of its body that registers on its parameter through a chain
/// of the registry's own methods (`registry.register::<Button>();`,
/// `registry.register::<A>().module::<M>();`) gives each component it
/// registers a hidden part of its own, and the rest of the body (the
/// chains' other calls among it, in order) one more part, `__set`, which
/// any import of the set keeps: nsh's generated web runtime for a TSX app
/// gates each part on its own (`app::__nsh_native_parts::Button`), so the
/// app links only the components it imports. A component registered any
/// other way (in a loop, a block, a helper function, under an attribute)
/// is in `__set`. A body the split could change the meaning of
/// ([`split_body`]) is not split. The set made of the parts
/// (`__nsh_native_module_split`) is for nsh's describe program, which
/// keeps the parts only when they register what the function does.
fn expand_fn(specifier: LitStr, item: ItemFn) -> syn::Result<TokenStream2> {
    check_signature(&item.sig)?;
    let ident = item.sig.ident.clone();
    let doc = format!(
        " The crate's UI set: what TSX imports as `{}` (`#[native_module]` on `{ident}`), as \
         `nsh` serves it: what tests run next to nsh's own sets (`nsh_base::registry()`).",
        specifier.value()
    );
    let span = Span::call_site();
    let ui = quote!(::nsh_core::element);
    let split_entry = syn::Ident::new(SPLIT, span);
    let entries = entries(&specifier, &doc, quote!(#ident(&mut registry);));
    let Some(split) = split_body(&item) else {
        return Ok(quote! {
            #item

            /// The crate's UI set made of parts, for nsh's describe program:
            /// `#[native_module]` did not split its function.
            #[doc(hidden)]
            pub fn #split_entry() -> ::core::option::Option<#ui::Registry> {
                ::core::option::Option::None
            }

            #entries
        });
    };
    let parts_mod = syn::Ident::new(PARTS, span);
    let Split {
        param,
        uses,
        rest,
        components,
    } = split;
    // The function's own lints hold for its statements wherever they go.
    let lints = lint_attrs(&item.attrs);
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
            #(#lints)*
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
    for (ty, at) in &components {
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
        // At the call as written: a panic of `register` (a component
        // registered twice) names the user's line.
        let register = quote_spanned!(*at=> #param.register::<#ty>(););
        fns.push(quote! {
            #[doc(hidden)]
            #(#lints)*
            #[allow(#unused_imports non_snake_case, reason = "made by `#[native_module]`")]
            fn #inner(#param: &mut #ui::Registry) {
                #(#uses)*
                #register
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
    let specifier_lit = &specifier;
    Ok(quote! {
        #item
        #(#fns)*

        /// The parts of the crate's UI set, each on its own: nsh's generated
        /// web runtime gates them one by one (`#[native_module]`).
        #[doc(hidden)]
        pub mod #parts_mod {
            #(#wrappers)*
        }

        /// The crate's UI set made of its parts (`__nsh_native_parts`), as
        /// a web runtime that links them all makes it: for nsh's describe
        /// program, which compares it with the set `registry()` makes.
        #[doc(hidden)]
        pub fn #split_entry() -> ::core::option::Option<#ui::Registry> {
            let mut registry = #ui::Registry::ui_set(#specifier_lit);
            #ui::__private::native_module_parts(&mut registry);
            #(#calls)*
            ::core::option::Option::Some(registry)
        }

        #entries
    })
}

/// The lint attributes of `attrs` (`allow`, `warn`, `deny`, `forbid`,
/// `expect`, and `cfg_attr`s of them), for the parts made of the function
/// they are on: an `expect` is an `allow` there, as a part may not have
/// what the function has.
fn lint_attrs(attrs: &[syn::Attribute]) -> Vec<syn::Attribute> {
    /// `meta` as a part's lint attribute, if it is one.
    fn lint(meta: &syn::Meta) -> Option<syn::Meta> {
        let path = meta.path();
        if path.is_ident("expect") {
            let syn::Meta::List(list) = meta else {
                return None;
            };
            let mut list = list.clone();
            list.path = syn::parse_quote_spanned!(path.span()=> allow);
            return Some(syn::Meta::List(list));
        }
        ["allow", "warn", "deny", "forbid"]
            .iter()
            .any(|l| path.is_ident(l))
            .then(|| meta.clone())
    }
    attrs
        .iter()
        .filter(|a| matches!(a.style, syn::AttrStyle::Outer))
        .filter_map(|attr| {
            if attr.path().is_ident("cfg_attr") {
                let (cfg, metas) = attr
                    .parse_args_with(|input: syn::parse::ParseStream| {
                        let cfg: syn::Meta = input.parse()?;
                        input.parse::<syn::Token![,]>()?;
                        let metas = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated(input)?;
                        Ok((cfg, metas))
                    })
                    .ok()?;
                let metas: Vec<syn::Meta> = metas.iter().filter_map(lint).collect();
                return (!metas.is_empty())
                    .then(|| syn::parse_quote_spanned!(attr.span()=> #[cfg_attr(#cfg, #(#metas),*)]));
            }
            let meta = lint(&attr.meta)?;
            Some(syn::parse_quote_spanned!(attr.span()=> #[#meta]))
        })
        .collect()
}

/// A body [`split_body`] splits: its parameter, its `use`s (each part
/// repeats them), its statements left for `__set` and the components it
/// registers directly, in order, each with the span of its `register`.
struct Split {
    param: syn::Ident,
    uses: Vec<syn::Stmt>,
    rest: Vec<syn::Stmt>,
    components: Vec<(syn::Type, Span)>,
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

/// The macros a split body may call outside closures, by their names
/// alone or under a crate of [`SAFE_ROOTS`]: the standard library's and
/// `log`'s, and nsh's `assets!`, which expand to an expression that
/// neither leaves the function nor declares what later statements use.
/// Any other could ([`Check`]). One of these names the body's crate
/// defines itself is not told apart: nsh's describe program finds what it
/// changes ([`SPLIT`]).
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

/// The crates [`SAFE_MACROS`] may be named under (`log::info!`).
const SAFE_ROOTS: &[&str] = &["std", "core", "alloc", "log", "nsh_core", "nsh"];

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
    let locals = let_bound(&item.block);
    let mut check = Check::new(&param, &locals);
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
                        Link::Component(ty, at) => components.push((ty, at)),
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
    /// `.register::<C>()`: a part of its own, and where `register` is.
    Component(syn::Type, Span),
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
                    links.push(Link::Component(ty.clone(), call.method.span()));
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
                if !links.iter().any(|l| matches!(l, Link::Component(..))) {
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

/// Whether `tokens` name `ident` anywhere, a format string's implicit
/// argument among them (`"{registry:?}"`).
fn mentions(tokens: TokenStream2, ident: &syn::Ident) -> bool {
    tokens.into_iter().any(|t| match t {
        proc_macro2::TokenTree::Ident(i) => i == *ident,
        proc_macro2::TokenTree::Group(g) => mentions(g.stream(), ident),
        proc_macro2::TokenTree::Literal(l) => {
            let text = l.to_string();
            let name = format!("{{{}", ident.unraw());
            text.match_indices(&name)
                .any(|(at, _)| matches!(text[at + name.len()..].chars().next(), Some('}' | ':')))
        }
        proc_macro2::TokenTree::Punct(_) => false,
    })
}

/// The names `let` statements bind anywhere in `block`: a call of one
/// may be a closure's ([`Check`]).
fn let_bound(block: &syn::Block) -> Vec<syn::Ident> {
    struct Lets(Vec<syn::Ident>);
    impl<'ast> Visit<'ast> for Lets {
        fn visit_local(&mut self, local: &'ast syn::Local) {
            struct Names<'a>(&'a mut Vec<syn::Ident>);
            impl<'ast> Visit<'ast> for Names<'_> {
                fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
                    self.0.push(pat.ident.clone());
                    visit::visit_pat_ident(self, pat);
                }
            }
            Names(&mut self.0).visit_pat(&local.pat);
            visit::visit_local(self, local);
        }
    }
    let mut lets = Lets(Vec::new());
    lets.visit_block(block);
    lets.0
}

/// Finds what in a body makes splitting it unsafe ([`split_body`]): a
/// `return` or `?` that leaves the body (one in a closure or an `async`
/// block leaves that), a `break` or `continue` outside a loop, a
/// `macro_rules!`, a macro other than [`SAFE_MACROS`] outside closures,
/// one that names the parameter, and any use of the parameter but two:
/// the root of a statement of a chain of the registry's own methods
/// ([`CHAIN`]), and an argument, whole, of a call of a function by its
/// path (a helper, which sees the set as it is at its turn; not a method
/// of a type or trait, not a closure bound by `let`, not `swap`, `replace`
/// or `take`). Any other use (an alias, a closure that captures it, a
/// method that reads the set) could see the order of the parts.
struct Check<'a> {
    param: &'a syn::Ident,
    /// What `let` binds in the body ([`let_bound`]).
    locals: &'a [syn::Ident],
    /// The closures and `async` or `const` blocks around what is visited:
    /// what leaves them does not leave the body.
    inner: usize,
    /// The loops and labeled blocks around it.
    loops: usize,
    unsplittable: bool,
}

impl<'a> Check<'a> {
    fn new(param: &'a syn::Ident, locals: &'a [syn::Ident]) -> Self {
        Self {
            param,
            locals,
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
            syn::Expr::Unary(u) => matches!(u.op, syn::UnOp::Deref(_)) && self.rooted(&u.expr),
            _ => false,
        }
    }

    /// Visits `expr`, [`Self::rooted`]: the arguments of its calls; the
    /// parameter at its root is a use the split keeps, outside closures.
    fn visit_rooted(&mut self, expr: &syn::Expr) {
        match expr {
            syn::Expr::Path(_) => self.unsplittable |= self.inner > 0,
            syn::Expr::MethodCall(c) => {
                for arg in &c.args {
                    self.visit_expr(arg);
                }
                self.visit_rooted(&c.receiver);
            }
            syn::Expr::Paren(p) => self.visit_rooted(&p.expr),
            syn::Expr::Reference(r) => self.visit_rooted(&r.expr),
            syn::Expr::Unary(u) => self.visit_rooted(&u.expr),
            other => self.visit_expr(other),
        }
    }

    /// Whether `func` is a function by its path: not a method of a type or
    /// trait (`Registry::specs`, `<T as Clone>::clone_from`), not a
    /// closure bound by `let`, not `swap`, `replace` or `take`.
    fn helper(&self, func: &syn::Expr) -> bool {
        let syn::Expr::Path(p) = func else {
            return false;
        };
        let segments = &p.path.segments;
        let Some(last) = segments.last() else {
            return false;
        };
        p.qself.is_none()
            && !segments.iter().take(segments.len() - 1).any(|s| {
                s.ident
                    .unraw()
                    .to_string()
                    .starts_with(|c: char| c.is_ascii_uppercase())
            })
            && !(segments.len() == 1 && self.locals.contains(&last.ident))
            && !["swap", "replace", "take"].iter().any(|m| last.ident == m)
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
    fn visit_stmt(&mut self, stmt: &'ast syn::Stmt) {
        match stmt {
            syn::Stmt::Expr(expr, Some(_)) if self.rooted(expr) => self.visit_rooted(expr),
            _ => visit::visit_stmt(self, stmt),
        }
    }

    fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
        if !self.helper(&e.func) {
            return visit::visit_expr_call(self, e);
        }
        for attr in &e.attrs {
            self.visit_attribute(attr);
        }
        self.visit_expr(&e.func);
        for arg in &e.args {
            if self.rooted(arg) {
                self.visit_rooted(arg);
            } else {
                self.visit_expr(arg);
            }
        }
    }

    fn visit_expr_path(&mut self, e: &'ast syn::ExprPath) {
        self.unsplittable |= e.qself.is_none() && e.path.is_ident(self.param);
        visit::visit_expr_path(self, e);
    }

    fn visit_expr_closure(&mut self, e: &'ast syn::ExprClosure) {
        self.nested(|c| visit::visit_expr_closure(c, e));
    }

    fn visit_expr_async(&mut self, e: &'ast syn::ExprAsync) {
        self.nested(|c| visit::visit_expr_async(c, e));
    }

    fn visit_expr_const(&mut self, e: &'ast syn::ExprConst) {
        self.nested(|c| visit::visit_expr_const(c, e));
    }

    // An item in a block is that block's: what it does is its own, but a
    // `macro_rules!` there may stand for anything a later call expands
    // to, under any name.
    fn visit_item(&mut self, item: &'ast Item) {
        if let Item::Macro(m) = item {
            self.unsplittable |= m.mac.path.is_ident("macro_rules");
        }
    }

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
        let segments = &mac.path.segments;
        let safe = segments
            .last()
            .is_some_and(|s| SAFE_MACROS.iter().any(|m| s.ident == m))
            && (segments.len() == 1 || SAFE_ROOTS.iter().any(|r| segments[0].ident == r));
        self.unsplittable |= (self.inner == 0 && !safe)
            || mac.path.is_ident("macro_rules")
            || mentions(mac.tokens.clone(), self.param);
        visit::visit_macro(self, mac);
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
                s.components.iter().map(|(ty, _)| type_name(ty)).collect(),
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
        let unsplit: Vec<syn::ItemFn> = vec![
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
            // A format string's implicit arguments.
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    log(format!("{r:?}"));
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    log::warn!("set {r}");
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    assert!(format!("{r:#?}").contains("A"));
                }
            ),
            // An alias, a type's or trait's method, a closure.
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    let alias = &*r;
                    log(alias.specs().len());
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    let alias = r.register::<A>();
                    alias.register::<B>();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    let n = Registry::specs(r).len();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    Clone::clone_from(r, &other);
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    <Registry as Clone>::clone_from(r, &other);
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    let count = |r: &Registry| r.specs().len();
                    r.register::<A>();
                    log(count(r));
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    let mut later = || r.register::<B>();
                    later();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    r.register::<A>();
                    other.clone_from(r);
                }
            ),
            // A macro a block defines, or one of a safe name in a crate of
            // its own.
            parse_quote!(
                fn native(r: &mut Registry) {
                    {
                        macro_rules! warn {
                            () => {
                                return
                            };
                        }
                        warn!();
                    }
                    r.register::<A>();
                }
            ),
            parse_quote!(
                fn native(r: &mut Registry) {
                    common::info!();
                    r.register::<A>();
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
        // A helper given the registry, a format that names another
        // variable, a safe macro under its crate's path.
        assert_eq!(
            split(parse_quote!(
                fn native(r: &mut Registry) {
                    helpers::register(r);
                    helpers::more(&mut *r, r.register::<B>());
                    log::info!("{rest} {r_2:?} {rr}", rest = 1);
                    std::println!("done");
                    r.register::<A>();
                }
            )),
            Some((vec!["A".into()], true))
        );
    }

    /// Each part has the function's lint attributes, an `expect` as an
    /// `allow`.
    #[test]
    fn the_parts_have_the_functions_lints() {
        let item: syn::ItemFn = parse_quote!(
            #[doc = "The set."]
            #[allow(deprecated)]
            #[expect(unused_mut, reason = "kept")]
            #[cfg_attr(test, deny(warnings), doc = "tested")]
            #[cfg_attr(test, inline)]
            #[inline]
            fn native(r: &mut Registry) {}
        );
        let lints: Vec<String> = super::lint_attrs(&item.attrs)
            .iter()
            .map(|a| quote::quote!(#a).to_string())
            .collect();
        assert_eq!(
            lints,
            [
                "# [allow (deprecated)]",
                "# [allow (unused_mut , reason = \"kept\")]",
                "# [cfg_attr (test , deny (warnings))]",
            ]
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
