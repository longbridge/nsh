//! nsh's JSX compiler as an nshs [`SyntaxTransform`]: lowers JSX to calls
//! of nsh's renderer (`nsh:rt`). What `nsh-bundler/src/jsx.rs` does on the
//! oxc AST, on the nshs AST: the generated code is TypeScript, checked with
//! the app's own.
//!
//! **Tags** are PascalCase and name bindings by the usual scoping: every
//! tag is imported or local, except `<If when else>` and `<Each of key>`,
//! globals no binding of their name shadows. A tag naming one of the
//! [`PRIMITIVES`] imported from its module compiles to what it is: a host
//! element made in place, the renderer's list, control flow. Every other
//! tag is a component call. Lowercase tags are errors naming the import to
//! write. Props keep their camelCase names.
//!
//! **Host elements** become one function that makes the element, its props
//! and its host children, and returns it. Static values are set once
//! (`prop`, `append`); values that change are functions the renderer
//! follows (`bindProp`, `insert`). An expression changes when it calls
//! something or reads a member (outside nested functions), as in Solid.
//! Event handlers are set once when they are a function or a name, else
//! followed. Of the attributes and spreads giving a prop the last one counts,
//! whenever they change: those a later spread may give it over, and that
//! spread, are layers (`bindUnder`, `spreadOver`). Consecutive dynamic
//! children share one `insert`, placed before the next static child.
//!
//! **The static parts** of a host element (its props that are literals, the
//! views and texts written in it with theirs, and text) are packed into one
//! literal description, `[tag, props, ...children]`, declared once at the
//! top of the module (`template`, identical ones shared). `clone` makes all
//! of it at once, and `part` gives those of its nodes that the statements
//! doing the rest are about.
//!
//! **Components** are called (untracked) with a props object: static props
//! are values, the others getters (`get title() { return … }`), children
//! the `children` getter; spreads keep getters (`merge(Comp, ...parts)`,
//! which calls the component, so its props type gives the literal parts'
//! callbacks their parameter types). A spread whose value changes
//! (`{...props()}`) is passed as a function. The element's type arguments
//! (`<Choice<"a" | "b"> … />`) are the call's.
//!
//! The code is generated as text with holes, parsed
//! ([`nshs::syntax::parse_expr`]), given the JSX element's span, and the
//! app's own expressions are moved into the holes (keeping their spans).
//!
//! **`import.meta.url`** is the module's `file:` URL, as nshs gives it;
//! with [`NshJsx::app_root`], what the runtime makes of the module's path
//! in the app (`metaUrl("src/App.tsx")`).

mod component;
mod coverage;
mod dynamic;
mod globals;
mod hints;
mod host;
mod hot;
mod scopes;
mod text;

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
};

use nshs::{
    diagnostics::{Diagnostic, Diagnostics, FileId, Span},
    syntax::{SyntaxTransform, ast::*, jsx_text, visit, visit::VisitMut},
};

pub use self::{
    coverage::Coverage,
    globals::{Global, type_imports},
    hot::{HotModule, HotModules, accepts},
};
use self::{
    dynamic::{is_dynamic, is_function},
    scopes::Scope,
    text::quote,
};

/// The code of the compiler's errors.
pub const CODE: &str = "NSH1000";

/// What the tag of a primitive compiles to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Compiled {
    /// The host element of this core tag, made in place.
    Host(&'static str),
    /// The renderer's list (`nsh:rt`'s `list`).
    List,
    /// A call of the export, a native component rendering the host element
    /// of this core tag with more to it.
    Component(&'static str),
}

/// nsh's primitives, by their home (module, export), and what their tags
/// compile to.
pub const PRIMITIVES: &[(&str, &str, Compiled)] = &[
    ("nsh", "View", Compiled::Host("view")),
    ("nsh", "Text", Compiled::Host("text")),
    ("nsh", "Scroll", Compiled::Host("scroll")),
    ("nsh", "Overlay", Compiled::Host("overlay")),
    ("nsh", "Shader", Compiled::Host("shader")),
    ("nsh", "ShaderEffect", Compiled::Host("shadereffect")),
    (
        "nsh",
        "ShaderTransition",
        Compiled::Host("shadertransition"),
    ),
    ("nsh", "ScreenEffect", Compiled::Host("screeneffect")),
    (
        "nsh",
        "ScreenTransition",
        Compiled::Host("screentransition"),
    ),
    ("nsh", "Image", Compiled::Host("image")),
    ("nsh", "WebView", Compiled::Host("webview")),
    ("nsh", "Video", Compiled::Host("video")),
    ("nsh", "List", Compiled::List),
    ("nsh", "Canvas", Compiled::Component("canvas")),
    ("nsh/base", "Input", Compiled::Host("input")),
    ("nsh/base", "Dialog", Compiled::Component("modal")),
    (
        "nsh/mobile",
        "InputAccessoryView",
        Compiled::Component("inputaccessory"),
    ),
];

/// The control flow tags, global unless a binding of the name shadows them.
const GLOBALS: &[&str] = &["If", "Each"];

/// The renderer's functions compiled code calls (imported as `_$<name>`).
pub const HELPERS: &[&str] = &[
    "list",
    "element",
    "text",
    "append",
    "insert",
    "prop",
    "handler",
    "bindProp",
    "bindUnder",
    "spread",
    "spreadOver",
    "component",
    "bare",
    "cond",
    "condWith",
    "each",
    "merge",
    "metaUrl",
    "ref",
    "refField",
    "template",
    "clone",
    "part",
];

/// Prefix of generated names; apps do not use it.
const HOLE: &str = "__nsh_h";

/// The transform: register it in `Project::transforms`.
#[derive(Debug, Default, Clone)]
pub struct NshJsx {
    /// Modules imported for what a source mentions.
    pub mentions: Vec<Mentioned>,
    /// The UI sets' components (export, module), for hints.
    pub components: Vec<(String, String)>,
    /// The module of the renderer's functions (`nsh:rt` when empty).
    pub runtime: String,
    /// The module whose `JSX` namespace types the outermost JSX
    /// expressions as `JSX.Element` (as TypeScript types them); when empty,
    /// they keep the type of what they compile to.
    pub jsx_types: String,
    /// The app's directory: `import.meta.url` of a module below it is
    /// `metaUrl` of its path there.
    pub app_root: Option<String>,
    /// Globals of the app's modules (and those outside of it: every module
    /// that is a file) that a module exports: a module using one gets its
    /// `import`, unless it declares the name itself.
    pub globals: Vec<Global>,
    /// The modules that later versions of theirs replace ([`HotModule`]).
    pub hot: HotModules,
}

/// Gives the generated items of `module` the place of the start of `file`.
fn at_the_start(module: &mut Module, file: FileId) {
    let at = Span::new(file, 0, 0);
    for item in &mut module.items {
        match item {
            Item::Import(i) => {
                i.span = at;
                i.source_span = at;
                if let Some(d) = &mut i.default {
                    d.span = at;
                }
                for n in &mut i.names {
                    n.imported.span = at;
                    n.local.span = at;
                }
            }
            Item::Export(e) => {
                e.span = at;
                e.source_span = at;
                for n in &mut e.names {
                    n.local.span = at;
                    n.exported.span = at;
                }
            }
            Item::Stmt(s) => {
                s.span = at;
                match &mut s.kind {
                    StmtKind::Let { name, init, .. } => {
                        name.span = at;
                        if let Some(e) = init {
                            nshs::syntax::set_spans(e, at);
                        }
                    }
                    StmtKind::Expr(e) => nshs::syntax::set_spans(e, at),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

impl NshJsx {
    /// The path in the app of the module at `path`.
    fn path_in_app(&self, path: &str) -> Option<String> {
        let root = self.app_root.as_ref()?.replace('\\', "/");
        let path = nshs::diagnostics::shown_name(path).replace('\\', "/");
        if root.is_empty() {
            // (An app of no directory: its modules' paths are relative,
            // `app.tsx`; `nsh:types` is none of them.)
            return (!path.starts_with('/') && !path.contains(':')).then_some(path);
        }
        let below = path.strip_prefix(root.trim_end_matches('/'))?;
        Some(below.strip_prefix('/')?.to_owned())
    }
}

impl NshJsx {
    /// The imports of the modules `text` needs by what it mentions.
    fn mentioned(&self, text: &str) -> String {
        let needed = |m: &&Mentioned| m.texts.iter().all(|t| text.contains(t.as_str()));
        let modules = self.mentions.iter().filter(needed);
        modules
            .map(|m| format!("import {};\n", text::quote(&m.module)))
            .collect()
    }
}

/// A module that a module of the app imports, for its effects, when its
/// source mentions something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mentioned {
    /// What the source contains, all of them.
    pub texts: Vec<String>,
    /// The module it imports then.
    pub module: String,
}

impl SyntaxTransform for NshJsx {
    fn transform(&self, path: &str, text: &str, module: &mut Module) -> Diagnostics {
        let in_app = self.path_in_app(path);
        let is_file = in_app.is_some() || std::path::Path::new(path).is_absolute();
        if let Some(hot) = self.hot.0.as_ref().and_then(|hot| hot(path)) {
            hot::transform(module, path, text, &hot);
        }
        let globals = if is_file {
            globals::imports(&self.globals, text, module) + &self.mentioned(text)
        } else {
            String::new()
        };
        let meta_path = in_app.filter(|_| text.contains("import.meta"));
        if !path.ends_with(".tsx") && meta_path.is_none() && globals.is_empty() {
            return Diagnostics::new();
        }
        let file = module.file;
        let ns = module.module_ns().map(str::to_string);
        let mut c = Compiler {
            file,
            ns: ns.clone(),
            scopes: Vec::new(),
            diags: Diagnostics::new(),
            used: [false; HELPERS.len()],
            vars: Cell::new(0),
            components: &self.components,
            primitives: imported_primitives(module),
            functions: functions(module, ns.as_deref()),
            templates: Vec::new(),
            template_ids: HashMap::new(),
            host_props: None,
            jsx_type: !self.jsx_types.is_empty(),
            jsx_typed: false,
            narrowing: Vec::new(),
            meta_path,
        };
        c.visit_module(module);
        module.narrowing_fns.append(&mut c.narrowing);
        let mut diags = std::mem::take(&mut c.diags);
        if diags.has_errors() {
            return diags;
        }
        let imports: Vec<String> = HELPERS
            .iter()
            .zip(c.used)
            .filter(|(_, used)| *used)
            .map(|(name, _)| format!("{name} as _${name}"))
            .collect();
        if imports.is_empty() && !c.jsx_typed && globals.is_empty() {
            return diags;
        }
        let runtime = if self.runtime.is_empty() {
            "nsh:rt"
        } else {
            &self.runtime
        };
        let mut text = if imports.is_empty() {
            String::new()
        } else {
            format!(
                "import {{ {} }} from {};\n",
                imports.join(", "),
                quote(runtime)
            )
        };
        text.push_str(&globals);
        if c.jsx_typed {
            text.push_str(&format!(
                "import type {{ JSX as {HOLE}JSX }} from {};\n",
                quote(&self.jsx_types)
            ));
        }
        // Literals only: declared before the module's own code runs.
        for (i, desc) in c.templates.iter().enumerate() {
            text.push_str(&format!("const {HOLE}t{i} = _$template({desc});\n"));
        }
        let (mut prologue, more) = nshs::syntax::parse_in(file, &text, ns.as_deref().unwrap_or(""));
        if more.has_errors() {
            diags.push(
                Diagnostic::error(
                    CODE,
                    format!("nsh compiler: generated invalid code: {text}"),
                )
                .with_span(Span::new(file, 0, 0)),
            );
            return diags;
        }
        at_the_start(&mut prologue, file);
        module.prepend(prologue);
        diags
    }
}

/// The primitives `module` imports: local name -> what its tag compiles to.
fn imported_primitives(module: &Module) -> HashMap<String, Compiled> {
    let mut out = HashMap::new();
    for item in &module.items {
        let Item::Import(i) = item else {
            continue;
        };
        for n in &i.names {
            if let Some(&(.., compiled)) = PRIMITIVES
                .iter()
                .find(|(m, e, _)| *m == i.source && *e == n.imported.name)
            {
                out.insert(n.local.name.clone(), compiled);
            }
        }
    }
    out
}

/// The names of `module`'s generic functions (below its namespace `ns`) and of
/// what it imports.
fn functions(module: &Module, ns: Option<&str>) -> HashSet<String> {
    let mut out = HashSet::new();
    for item in &module.items {
        match item {
            Item::Function(f) if !f.type_params.is_empty() => {
                let name = f.name.name.as_str();
                let own = ns.and_then(|ns| name.strip_prefix(ns)?.strip_prefix('.'));
                out.insert(own.unwrap_or(name).to_owned());
            }
            Item::Import(i) => {
                let names = i.names.iter().map(|n| &n.local).chain(&i.default);
                out.extend(names.map(|n| n.name.clone()));
            }
            _ => {}
        }
    }
    out
}

fn helper(name: &str) -> usize {
    HELPERS.iter().position(|h| *h == name).expect("a helper")
}

/// `e` without TypeScript's assertions (`el!`, `el as T`), which leave
/// what it names (a ref's target) as it is.
fn without_wrappers(e: Expr) -> Expr {
    match e.kind {
        ExprKind::NonNull(x) => without_wrappers(*x),
        ExprKind::As { expr, .. } | ExprKind::Satisfies { expr, .. } => without_wrappers(*expr),
        kind => Expr { kind, ..e },
    }
}

/// What a tag names.
enum Tag {
    /// A host element, made in place (the core's tag).
    Host(&'static str),
    /// The renderer's list.
    List,
    /// A component the tag itself names.
    Named,
    If,
    Each,
}

/// The holes of one generated snippet.
struct Gen {
    holes: Vec<Expr>,
}

impl Gen {
    fn hole(&mut self, e: Expr) -> String {
        self.holes.push(e);
        format!("{HOLE}{}", self.holes.len() - 1)
    }

    /// Gives `callee` (what [`Compiler::callee`] returned) the type
    /// arguments of its element (`<Comp<T> …>`).
    fn instantiate(&mut self, callee: String, type_args: Vec<TypeExpr>) -> String {
        let Some(span) = type_args.first().map(TypeExpr::span) else {
            return callee;
        };
        let instantiation = |expr: Expr| Expr {
            span: expr.span,
            kind: ExprKind::Instantiation {
                expr: Box::new(expr),
                type_args,
            },
        };
        match hole_index(&callee).and_then(|i| self.holes.get_mut(i)) {
            Some(hole) => {
                let null = Expr {
                    kind: ExprKind::Null,
                    span,
                };
                *hole = instantiation(std::mem::replace(hole, null));
                callee
            }
            // (A helper's name.)
            None => self.hole(instantiation(Expr {
                kind: ExprKind::Ident(Ident { name: callee, span }),
                span,
            })),
        }
    }
}

/// The number of the hole named `name`.
fn hole_index(name: &str) -> Option<usize> {
    name.strip_prefix(HOLE)?.parse().ok()
}

/// How a child's value is written.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Read once (in a getter, which is read again): expressions as they
    /// are.
    Getter,
    /// Kept: expressions that change become functions.
    Value,
}

struct Compiler<'s> {
    file: FileId,
    /// The namespace of the module's declarations (an imported file's).
    ns: Option<String>,
    /// The scopes, the module's first.
    scopes: Vec<Scope>,
    diags: Diagnostics,
    used: [bool; HELPERS.len()],
    vars: Cell<usize>,
    components: &'s [(String, String)],
    primitives: HashMap<String, Compiled>,
    /// The module's generic functions and the names it imports.
    functions: HashSet<String>,
    templates: Vec<String>,
    template_ids: HashMap<String, usize>,
    /// The props type of the host element whose attributes are compiled
    /// (`Parameters<typeof View>[0]`): their values are checked against
    /// it, which gives them their contextual types, as TSX does.
    host_props: Option<String>,
    /// Whether the outermost JSX expressions are typed `JSX.Element`
    /// ([`NshJsx::jsx_types`]), and whether one was.
    jsx_type: bool,
    jsx_typed: bool,
    /// The spans of the code made for elements: its getters and render
    /// functions stand for the source's expressions, so they keep the
    /// narrowing around them (`Module::narrowing_fns`).
    narrowing: Vec<Span>,
    /// The module's path in the app: `import.meta.url` becomes its URL.
    meta_path: Option<String>,
}

impl Compiler<'_> {
    fn error(&mut self, message: impl Into<String>, span: Span) {
        self.diags
            .push(Diagnostic::error(CODE, message.into()).with_span(span));
    }

    fn use_helper(&mut self, name: &str) -> String {
        self.used[helper(name)] = true;
        format!("_${name}")
    }

    fn var(&self) -> String {
        let n = self.vars.get();
        self.vars.set(n + 1);
        format!("{HOLE}v{n}")
    }

    /// What tag `name` names (reporting what is wrong with it).
    fn tag(&mut self, name: &JsxName) -> Option<Tag> {
        match name {
            JsxName::Ident(id) if nshs::syntax::jsx::is_intrinsic(&id.name) => {
                let hint = self.hint(&id.name);
                self.error(
                    format!(
                        "lowercase tag <{}>: tags are PascalCase components{hint}",
                        id.name
                    ),
                    id.span,
                );
                None
            }
            JsxName::Ident(id) => {
                let name = id.name.as_str();
                match self.binding(name) {
                    Some(true) => Some(match self.primitives.get(name) {
                        Some(Compiled::Host(core)) => Tag::Host(core),
                        Some(Compiled::List) => Tag::List,
                        Some(Compiled::Component(_)) | None => Tag::Named,
                    }),
                    Some(false) => Some(Tag::Named),
                    None => match name {
                        "If" => Some(Tag::If),
                        "Each" => Some(Tag::Each),
                        _ => {
                            let hint = match self.module_of(name) {
                                Some(module) => {
                                    format!(": add `import {{ {name} }} from \"{module}\"`")
                                }
                                None => String::new(),
                            };
                            self.error(format!("<{name}> names nothing in scope{hint}"), id.span);
                            None
                        }
                    },
                }
            }
            JsxName::Member(_) => Some(Tag::Named),
            JsxName::Namespaced(n) => {
                self.error("namespaced tags are not supported", n.span);
                None
            }
            JsxName::This(s) => {
                self.error("`this` is not a component", *s);
                None
            }
        }
    }

    /// Parses generated code, gives it `span` and moves the holes in.
    fn parse(&mut self, text: &str, holes: Vec<Expr>, span: Span) -> Expr {
        match nshs::syntax::parse_expr(self.file, text) {
            Ok(mut e) => {
                nshs::syntax::set_spans(&mut e, span);
                if self.narrowing.last() != Some(&span) {
                    self.narrowing.push(span);
                }
                let mut splice = Splice {
                    holes: holes.into_iter().map(Some).collect(),
                };
                splice.visit_expr(&mut e);
                e
            }
            Err(errors) => {
                let detail = errors
                    .iter()
                    .next()
                    .map(|d| d.message.clone())
                    .unwrap_or_default();
                self.error(
                    format!("nsh compiler: generated invalid code ({detail}): {text}"),
                    span,
                );
                Expr {
                    kind: ExprKind::Null,
                    span,
                }
            }
        }
    }

    /// Compiles JSX element `e`, which is not in another one.
    fn outermost(&mut self, e: &mut Expr) {
        let ExprKind::JsxElement(el) = std::mem::replace(&mut e.kind, ExprKind::Null) else {
            unreachable!("a JSX element")
        };
        let mut g = Gen { holes: Vec::new() };
        let mut text = self.element(*el, &mut g);
        if self.jsx_type {
            self.jsx_typed = true;
            text = format!("(({text}) as {HOLE}JSX.Element)");
        }
        *e = self.parse(&text, g.holes, e.span);
    }

    /// An element (or fragment) as an expression.
    fn element(&mut self, el: JsxElement, g: &mut Gen) -> String {
        let Some(name) = &el.name else {
            return self.fragment(el.children, g);
        };
        match self.tag(name) {
            Some(Tag::Host(core)) => self.host_value(el, core, g),
            Some(tag @ (Tag::Named | Tag::List)) => self.component(el, &tag, g),
            Some(Tag::If) => self.if_(el, g),
            Some(Tag::Each) => self.each(el, g),
            None => "undefined".to_owned(),
        }
    }

    /// A fragment: the array of its children.
    fn fragment(&mut self, children: Vec<JsxChild>, g: &mut Gen) -> String {
        let values = self.children(children, g, Mode::Value);
        format!("[{}]", values.join(", "))
    }

    /// An attribute's or child's expression, its own JSX compiled first.
    fn expression(&mut self, mut e: Expr) -> Expr {
        self.visit_expr(&mut e);
        e
    }

    fn attr_name(&mut self, name: &Ident) -> Option<String> {
        if name.name.contains(':') {
            self.error("namespaced props are not supported", name.span);
            return None;
        }
        Some(name.name.clone())
    }

    /// An expression as a child value: a function when it changes and the
    /// value is kept (`Mode::Value`).
    fn value(&mut self, e: Expr, g: &mut Gen, mode: Mode) -> String {
        let dynamic = mode == Mode::Value && is_dynamic(&e) && !is_function(&e);
        let hole = g.hole(e);
        if dynamic {
            format!("() => {hole}")
        } else {
            hole
        }
    }

    /// Children as values (text, elements, expressions), in order.
    fn children(&mut self, children: Vec<JsxChild>, g: &mut Gen, mode: Mode) -> Vec<String> {
        let mut values = Vec::new();
        for child in children {
            match child {
                JsxChild::Text { raw, .. } => {
                    if let Some(text) = jsx_text(&raw) {
                        values.push(quote(&text));
                    }
                }
                JsxChild::Element(Expr {
                    kind: ExprKind::JsxElement(el),
                    ..
                }) => values.push(self.element(*el, g)),
                JsxChild::Expr(e) | JsxChild::Element(e) => {
                    let e = self.expression(e);
                    values.push(self.value(e, g, mode));
                }
                JsxChild::Spread(e) => self.error("spread children are not supported", e.span),
            }
        }
        values
    }
}

/// Moves the holes into generated code.
struct Splice {
    holes: Vec<Option<Expr>>,
}

impl VisitMut for Splice {
    fn visit_expr(&mut self, e: &mut Expr) {
        if let ExprKind::Ident(id) = &e.kind
            && let Some(hole) = hole_index(&id.name)
                .and_then(|i| self.holes.get_mut(i))
                .and_then(Option::take)
        {
            *e = hole;
            return;
        }
        visit::walk_expr(self, e);
        // The type arguments of a component called directly are the call's:
        // no value is made of the instantiated function.
        if let ExprKind::Call {
            callee, type_args, ..
        } = &mut e.kind
            && let ExprKind::Instantiation {
                expr,
                type_args: given,
            } = &mut callee.kind
        {
            *type_args = std::mem::take(given);
            **callee = std::mem::replace(
                expr,
                Expr {
                    kind: ExprKind::Null,
                    span: callee.span,
                },
            );
        }
    }
}
