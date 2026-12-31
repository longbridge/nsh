//! Modules that take the place of an earlier version of theirs while the
//! app runs (development): a port of `nsh-bundler/src/hot.rs`. The app is
//! compiled again with the new versions beside the old ones
//! (`nshs::driver::Linking`), and the runtime (`nsh:hot`) has the new take
//! over from the old.
//!
//! The transform makes top-level components (functions with a capitalized
//! name and JSX, but those that only return functions) hot: `Counter` becomes a
//! function that renders the component registered last as this module's
//! `Counter`, in every version of the module. The signature registered with it
//! changes when the component's own code, or the module's code outside
//! components, changes: what it rendered is rendered again then. Top-level
//! `context()` calls keep their identity across versions, `const`s made by
//! `signal()` and `createNavStack()` what they hold while their initializer's
//! code is the same. A function passed to a top-level `mount()` is a component
//! too (named `mount#<n>`), so that the mounted tree is kept.
//!
//! Types alone (`interface`s and `type`s) that a new version declares as the
//! old one did are the old one's: values of them pass between the two.

use std::collections::{HashMap, HashSet};

use nshs::{
    diagnostics::{FileId, Span},
    syntax::{ast::*, visit, visit::VisitMut},
};

use crate::jsx::text::quote;

/// The module of the functions the compiled code calls.
const RUNTIME: &str = "nsh:hot";

/// Calls whose top-level `const` results keep their state.
const KEPT: &[&str] = &["signal", "createNavStack"];

/// What a type is exported as for a later version.
const TYPE: &str = "__nsh_t_";

/// How a module of the app is compiled to be replaced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HotModule {
    /// The module's name, the same for all its versions.
    pub id: String,
    /// It runs again for what it imports: its components render again
    /// whatever their code.
    pub forced: bool,
    /// The version before: the specifier importing it, and its text.
    pub previous: Option<(String, String)>,
}

/// Gives the [`HotModule`] of the module at a path; `None` for those
/// compiled as they are.
#[derive(Clone, Default)]
#[allow(clippy::type_complexity)]
pub struct HotModules(pub Option<std::sync::Arc<dyn Fn(&str) -> Option<HotModule> + Send + Sync>>);

impl std::fmt::Debug for HotModules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "HotModules(..)"
        } else {
            "HotModules(none)"
        })
    }
}

/// Whether a node contains JSX.
#[derive(Default)]
struct HasJsx(bool);

impl VisitMut for HasJsx {
    fn visit_expr(&mut self, e: &mut Expr) {
        if matches!(e.kind, ExprKind::JsxElement(_) | ExprKind::Jsx(..)) {
            self.0 = true;
        }
        if !self.0 {
            visit::walk_expr(self, e);
        }
    }
}

/// What a function's own body has, not what the functions in it have: JSX,
/// and what it returns.
#[derive(Default)]
struct OwnBody {
    jsx: bool,
    returns: Vec<Expr>,
    /// It returns nothing somewhere.
    empty: bool,
    /// The names it declares, and whether each holds a function for good.
    names: HashMap<String, bool>,
}

impl OwnBody {
    fn declare(&mut self, name: &str, function: bool) {
        let only = self.names.entry(plain(name).to_owned()).or_insert(function);
        *only &= function;
    }

    fn param(&mut self, p: &Param) {
        self.declare(&p.name.name, false);
        if let Some(pattern) = &p.pattern {
            self.visit_pattern(&mut pattern.clone());
        }
    }

    /// Whether `e` is a function, by itself or by a name this declares.
    fn is_function(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Lambda(_) => true,
            ExprKind::Ident(i) => self.names.get(plain(&i.name)) == Some(&true),
            ExprKind::As { expr, .. } => self.is_function(expr),
            ExprKind::Cond { then, else_, .. } => self.is_function(then) && self.is_function(else_),
            _ => false,
        }
    }

    /// Whether it makes components rather than being one: it only returns
    /// functions, and has no JSX of its own.
    fn is_factory(&self) -> bool {
        !self.jsx
            && !self.empty
            && !self.returns.is_empty()
            && self.returns.iter().all(|e| self.is_function(e))
    }
}

impl VisitMut for OwnBody {
    fn visit_expr(&mut self, e: &mut Expr) {
        match e.kind {
            ExprKind::JsxElement(_) | ExprKind::Jsx(..) => self.jsx = true,
            _ => visit::walk_expr(self, e),
        }
    }

    fn visit_lambda(&mut self, _: &mut Lambda) {}

    fn visit_pattern(&mut self, p: &mut Pattern) {
        p.each_name(&mut |name| self.declare(&name.name, false));
        visit::walk_pattern(self, p);
    }

    fn visit_stmt(&mut self, s: &mut Stmt) {
        match &mut s.kind {
            StmtKind::Function(f) => return self.declare(&f.name.name, true),
            StmtKind::Let {
                kind, name, init, ..
            } => {
                let function = *kind == LetKind::Const
                    && matches!(init, Some(e) if matches!(e.kind, ExprKind::Lambda(_)));
                self.declare(&name.name, function);
            }
            StmtKind::Return(Some(e)) => self.returns.push(e.clone()),
            StmtKind::Return(None) => self.empty = true,
            _ => {}
        }
        visit::walk_stmt(self, s);
    }
}

/// Whether a function of these parameters and body is a component: it has
/// JSX, and is not one that makes components (`Speaker("Mio")`).
fn renders(params: &[Param], body: &LambdaBody) -> bool {
    let mut any = HasJsx::default();
    let mut own = OwnBody::default();
    params.iter().for_each(|p| own.param(p));
    // (Copies: there is no visitor that only reads.)
    match body {
        LambdaBody::Expr(e) => {
            any.visit_expr(&mut e.clone());
            own.visit_expr(&mut e.clone());
            own.returns.push((**e).clone());
        }
        LambdaBody::Block(b) => {
            any.visit_block(&mut b.clone());
            own.visit_block(&mut b.clone());
        }
    }
    any.0 && !own.is_factory()
}

fn has_jsx(e: &Expr) -> bool {
    let mut v = HasJsx::default();
    v.visit_expr(&mut e.clone());
    v.0
}

/// `name` in its module (`#m3.Counter`); of what is in a function or a
/// namespace, it has a `.` still.
fn plain(name: &str) -> &str {
    match name.starts_with('#') {
        true => name.split_once('.').map_or(name, |(_, n)| n),
        false => name,
    }
}

fn is_component_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
}

fn callee(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Call { callee, .. } => match &callee.kind {
            ExprKind::Ident(i) => Some(&i.name),
            _ => None,
        },
        _ => None,
    }
}

/// What is made hot, by its item.
enum Target {
    Function {
        name: String,
        span: Span,
    },
    /// `const Name = () => …` / `function () {…}`.
    Arrow {
        name: String,
        span: Span,
    },
    /// `const Name = context(…)`.
    Context {
        name: String,
    },
    /// `const name = signal(…)` (a [`KEPT`] call).
    Keep {
        name: String,
        span: Span,
    },
    /// `mount(() => …)`, the `n`th such call.
    Mount {
        n: usize,
        span: Span,
    },
}

/// What a declaration of a function component may be: one that a variable
/// holds. (A generic one has no one type; its importers run again.)
fn component_params(params: &[Param]) -> bool {
    params.len() <= 1 && params.iter().all(|p| !p.rest)
}

fn target(item: &Item, mounts: &mut usize) -> Option<Target> {
    match item {
        Item::Function(f) => {
            let name = plain(&f.name.name);
            let hot = is_component_name(name)
                && f.type_params.is_empty()
                && f.overloads.is_empty()
                && !f.is_async
                && !f.generator
                && component_params(&f.params)
                && renders(&f.params, &LambdaBody::Block(f.body.clone()));
            hot.then(|| Target::Function {
                name: name.to_owned(),
                span: f.span,
            })
        }
        Item::Stmt(s) => match &s.kind {
            StmtKind::Let {
                kind,
                name,
                init: Some(init),
                ..
            } => {
                let name = plain(&name.name).to_owned();
                if let ExprKind::Lambda(l) = &init.kind {
                    let hot = is_component_name(&name)
                        && !l.is_async
                        && !l.is_generator
                        && component_params(&l.params)
                        && renders(&l.params, &l.body);
                    return hot.then_some(Target::Arrow { name, span: s.span });
                }
                match callee(init)? {
                    "context" => Some(Target::Context { name }),
                    c if *kind == LetKind::Const && KEPT.contains(&c) => Some(Target::Keep {
                        name,
                        span: init.span,
                    }),
                    _ => None,
                }
            }
            StmtKind::Expr(e) => {
                let ExprKind::Call { args, .. } = &e.kind else {
                    return None;
                };
                let app = args.first().filter(|_| callee(e) == Some("mount"))?;
                let hot = matches!(app.kind, ExprKind::Lambda(_)) && has_jsx(app);
                hot.then(|| {
                    *mounts += 1;
                    Target::Mount {
                        n: *mounts - 1,
                        span: app.span,
                    }
                })
            }
            _ => None,
        },
        _ => None,
    }
}

/// A hash of `parts` that is the same in every build.
fn hash(parts: &[&str]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |b: u8| h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    for p in parts {
        p.bytes().for_each(&mut add);
        add(0xff);
    }
    format!("{h:016x}")
}

fn at(text: &str, s: Span) -> &str {
    text.get(s.start as usize..s.end as usize).unwrap_or("")
}

/// Whether module `text` at `path` takes the place of its version before by
/// itself: it has components, and all it exports are components.
pub fn accepts(path: &str, text: &str) -> bool {
    let (module, diags) = nshs::syntax::parse_file(FileId(0), path, text, "#m1", None);
    if diags.has_errors() {
        return false;
    }
    let mut mounts = 0;
    let components: HashSet<String> = (module.items.iter())
        .filter_map(|item| match target(item, &mut mounts)? {
            Target::Function { name, .. } | Target::Arrow { name, .. } => Some(name),
            _ => None,
        })
        .collect();
    if components.is_empty() {
        return false;
    }
    let types: HashSet<&str> = (module.items.iter())
        .filter_map(|item| match item {
            Item::Interface(i) => Some(plain(&i.name.name)),
            Item::TypeAlias { name, .. } => Some(plain(&name.name)),
            _ => None,
        })
        .collect();
    let component = |name: &str| components.contains(name) || types.contains(name);
    let declared = module.ns_exports.iter().map(|n| plain(n));
    let defaults = module.default_exports.iter().map(|(_, n)| n.as_str());
    let enums = (module.items.iter()).any(|i| matches!(i, Item::Enum(e) if e.exported));
    let named = module.items.iter().all(|item| match item {
        Item::Export(e) if !e.type_only => {
            e.source.is_none() && e.names.iter().all(|n| component(plain(&n.local.name)))
        }
        _ => true,
    });
    !enums && named && declared.chain(defaults).all(component)
}

/// The words of `text` that may be names.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty())
}

/// The types `module` (of text `text`) declares: name, span, and whether
/// they have type parameters.
fn types_of(module: &Module) -> Vec<(String, Span)> {
    let mut out: Vec<(String, Span)> = (module.items.iter())
        .filter_map(|item| match item {
            Item::Interface(i) => Some((plain(&i.name.name).to_owned(), i.span)),
            Item::TypeAlias { name, span, .. } => Some((plain(&name.name).to_owned(), *span)),
            _ => None,
        })
        .collect();
    // (Not those in functions, which their code has.)
    out.retain(|(n, _)| !n.contains('.'));
    // (Declared twice, an interface is one of both.)
    let twice: HashSet<String> = (out.iter())
        .filter(|(n, _)| out.iter().filter(|(m, _)| m == n).count() > 1)
        .map(|(n, _)| n.clone())
        .collect();
    out.retain(|(n, _)| !twice.contains(n));
    out
}

/// The types of `module` that its version before, of text `before`, declares
/// the same: with the same words, of which none is a name of the module's
/// that may not be the same.
fn same_types(module: &Module, text: &str, before: &str, path: &str) -> HashSet<String> {
    let (old, diags) = nshs::syntax::parse_file(FileId(0), path, before, "#m1", None);
    if diags.has_errors() {
        return HashSet::new();
    }
    let old = types_of(&old);
    let mine = types_of(module);
    let old_text = |name: &str| {
        old.iter()
            .find(|(n, _)| n == name)
            .map(|(_, s)| at(before, *s))
    };
    let mut same: HashSet<String> = (mine.iter())
        .filter(|(n, s)| old_text(n) == Some(at(text, *s)))
        .map(|(n, _)| n.clone())
        .collect();
    let mut names: HashSet<String> = HashSet::new();
    for item in &module.items {
        match item {
            Item::Function(f) => names.insert(plain(&f.name.name).to_owned()),
            Item::Class(c) => names.insert(plain(&c.name.name).to_owned()),
            Item::Interface(i) => names.insert(plain(&i.name.name).to_owned()),
            Item::TypeAlias { name, .. } => names.insert(plain(&name.name).to_owned()),
            Item::Enum(e) => names.insert(plain(&e.name.name).to_owned()),
            Item::Import(i) if i.source.starts_with('.') => {
                names.extend(i.names.iter().map(|n| plain(&n.local.name).to_owned()));
                names.extend(
                    (i.default.iter().chain(&i.namespace)).map(|n| plain(&n.name).to_owned()),
                );
                false
            }
            Item::Stmt(s) => match &s.kind {
                StmtKind::Let { name, .. } => names.insert(plain(&name.name).to_owned()),
                _ => false,
            },
            _ => false,
        };
    }
    loop {
        let before = same.len();
        let known = same.clone();
        same.retain(|n| {
            let span = mine.iter().find(|(m, _)| m == n).expect("a type").1;
            words(at(text, span)).all(|w| !names.contains(w) || known.contains(w))
        });
        if same.len() == before {
            return same;
        }
    }
}

/// Makes `module`, parsed from `text`, hot, before its JSX is compiled.
pub(crate) fn transform(module: &mut Module, path: &str, text: &str, hot: &HotModule) {
    let file = module.file;
    let Some(ns) = module.module_ns().map(str::to_owned) else {
        return;
    };
    let id = quote(&hot.id);
    let mut mounts = 0;
    let targets: Vec<(usize, Target)> = (module.items.iter().enumerate())
        .filter_map(|(i, item)| Some((i, target(item, &mut mounts)?)))
        .collect();

    // A component's own code plus the module's code outside components (what
    // it may read).
    let mut spans: Vec<Span> = (targets.iter())
        .filter_map(|(_, t)| match t {
            Target::Function { span, .. } | Target::Arrow { span, .. } => Some(*span),
            Target::Mount { span, .. } => Some(*span),
            Target::Context { .. } | Target::Keep { .. } => None,
        })
        .collect();
    spans.sort_by_key(|s| s.start);
    let mut rest = Vec::new();
    let mut from = 0;
    for s in &spans {
        rest.push(text.get(from..s.start as usize).unwrap_or(""));
        from = s.end as usize;
    }
    rest.push(text.get(from..).unwrap_or(""));
    let rest = hash(&rest);
    let signature = |span: Span| hash(&[at(text, span), &rest]);

    let own = |name: &str| format!("{name}$");
    let mut components = String::new();
    let mut more: Vec<(usize, Item)> = Vec::new();
    for (index, target) in targets {
        match target {
            Target::Function { name, span } => {
                let Item::Function(f) = &mut module.items[index] else {
                    continue;
                };
                let mut of = f.clone();
                of.exported = false;
                of.name.name = format!("{ns}.{}", own(&name));
                let (render, args) = match f.params.first_mut() {
                    None => ("bare", String::new()),
                    Some(p) => {
                        p.optional |= p.default.take().is_some();
                        p.pattern = None;
                        p.name.name = "props".into();
                        ("render", ", props".into())
                    }
                };
                let key = quote(&format!("{}:{name}", hot.id));
                let call = format!("_$hot_{render}({key}, {}{args})", own(&name));
                let mut call = nshs::syntax::parse_expr(file, &call).expect("a call");
                nshs::syntax::set_spans(&mut call, span);
                f.body.stmts = vec![Stmt {
                    kind: StmtKind::Return(Some(call)),
                    span,
                }]
                .into();
                components.push_str(&format!(
                    "_$hot_component({key}, {}, {name}, {});\n",
                    quote(&signature(span)),
                    own(&name),
                ));
                more.push((index, Item::Function(of)));
            }
            Target::Arrow { name, span } => {
                let sig = quote(&signature(span));
                let bare = matches!(&module.items[index],
                    Item::Stmt(Stmt { kind: StmtKind::Let { init: Some(e), .. }, .. })
                        if matches!(&e.kind, ExprKind::Lambda(l) if l.params.is_empty()));
                let made = if bare { "madeBare" } else { "made" };
                let key = quote(&format!("{}:{name}", hot.id));
                let call = format!("_$hot_{made}({key}, {sig}, {})", own(&name));
                rename(module, index, &ns, &own(&name), &call, &mut more);
            }
            Target::Context { name } => {
                let key = quote(&format!("{}:{name}", hot.id));
                let call = format!("_$hot_context({key}, {})", own(&name));
                rename(module, index, &ns, &own(&name), &call, &mut more);
            }
            Target::Keep { name, span } => {
                // The initializer's own code: an edit to it starts afresh.
                let sig = quote(&hash(&[at(text, span)]));
                let key = quote(&format!("{}:{name}", hot.id));
                let call = format!("_$hot_keep({key}, {sig}, {})", own(&name));
                rename(module, index, &ns, &own(&name), &call, &mut more);
            }
            Target::Mount { n, span } => {
                let Item::Stmt(Stmt {
                    kind: StmtKind::Expr(e),
                    ..
                }) = &mut module.items[index]
                else {
                    continue;
                };
                let ExprKind::Call { args, .. } = &mut e.kind else {
                    continue;
                };
                let key = quote(&format!("{}:mount#{n}", hot.id));
                let call = format!("_$hot_mounted({key}, {}, null)", quote(&signature(span)));
                let mut call = nshs::syntax::parse_expr(file, &call).expect("a call");
                nshs::syntax::set_spans(&mut call, span);
                if let ExprKind::Call { args: given, .. } = &mut call.kind {
                    given[2] = std::mem::replace(&mut args[0], call_placeholder(span));
                }
                args[0] = call;
            }
        }
    }

    // The types that are the version before's.
    let mut types = String::new();
    let mut same = HashSet::new();
    if let Some((specifier, before)) = &hot.previous {
        same = same_types(module, text, before, path);
        let mut names: Vec<&String> = same.iter().collect();
        names.sort();
        if !names.is_empty() {
            let list: Vec<String> = names.iter().map(|n| format!("{TYPE}{n} as {n}")).collect();
            types = format!(
                "import type {{ {} }} from {};\n",
                list.join(", "),
                quote(specifier)
            );
        }
        for n in names {
            types.push_str(&format!("export type {{ {n} }};\n"));
        }
    }
    let all: Vec<String> = (types_of(module).iter())
        .map(|(n, _)| format!("{n} as {TYPE}{n}"))
        .collect();
    if !all.is_empty() {
        types.push_str(&format!("export type {{ {} }};\n", all.join(", ")));
    }

    // (Insertions first: they are after the items they are of.)
    more.sort_by_key(|(i, _)| std::cmp::Reverse(*i));
    for (index, item) in more {
        insert(module, index, item, &ns);
    }
    let gone = |item: &Item| match item {
        Item::Interface(i) => same.contains(plain(&i.name.name)),
        Item::TypeAlias { name, .. } => same.contains(plain(&name.name)),
        _ => false,
    };
    while let Some(i) = module.items.iter().position(gone) {
        module.items.remove(i);
        for (at, _) in &mut module.stmt_ns {
            *at -= usize::from(*at > i);
        }
    }

    const NAMES: [&str; 10] = [
        "begin",
        "end",
        "component",
        "render",
        "bare",
        "made",
        "madeBare",
        "mounted",
        "context",
        "keep",
    ];
    let names: Vec<String> = NAMES.iter().map(|n| format!("{n} as _$hot_{n}")).collect();
    let head = format!(
        "import {{ {} }} from {};\n{types}_$hot_begin({id}, {});\n",
        names.join(", "),
        quote(RUNTIME),
        hot.forced,
    );
    let parsed = |text: &str| {
        let (mut m, diags) = nshs::syntax::parse_in(file, text, &ns);
        assert!(
            !diags.has_errors(),
            "nsh compiler: generated invalid code: {text}"
        );
        crate::jsx::at_the_start(&mut m, file);
        m
    };
    // The components are told of where the module is about to use them:
    // before then, variables they read may have no type yet.
    let mount = (module.items.iter()).position(|item| {
        matches!(item, Item::Stmt(Stmt { kind: StmtKind::Expr(e), .. })
            if callee(e) == Some("mount"))
    });
    let components = parsed(&components).items;
    let at = mount.unwrap_or(module.items.len());
    for item in components.into_iter().rev() {
        insert(module, at, item, &ns);
    }
    let end = parsed(&format!("_$hot_end({id});\n")).items;
    for item in end {
        insert(module, module.items.len(), item, &ns);
    }
    module.prepend(parsed(&head));
}

fn call_placeholder(span: Span) -> Expr {
    Expr {
        kind: ExprKind::Null,
        span,
    }
}

/// Puts `item` before item `index` of `module`.
fn insert(module: &mut Module, index: usize, item: Item, ns: &str) {
    for (at, _) in &mut module.stmt_ns {
        *at += usize::from(*at >= index);
    }
    if matches!(item, Item::Stmt(_)) {
        module.stmt_ns.push((index, ns.to_owned()));
    }
    module.items.insert(index, item);
}

/// Has the variable declared at item `index` be `call`, and another one,
/// `name`, what it was.
fn rename(
    module: &mut Module,
    index: usize,
    ns: &str,
    name: &str,
    call: &str,
    more: &mut Vec<(usize, Item)>,
) {
    let file = module.file;
    let Item::Stmt(s) = &mut module.items[index] else {
        return;
    };
    let mut of = s.clone();
    if let StmtKind::Let { name: n, .. } = &mut of.kind {
        n.name = format!("{ns}.{name}");
    }
    if let StmtKind::Let {
        init: Some(init), ..
    } = &mut s.kind
    {
        let mut e = nshs::syntax::parse_expr(file, call).expect("a call");
        nshs::syntax::set_spans(&mut e, init.span);
        *init = e;
    }
    more.push((index, Item::Stmt(of)));
}
