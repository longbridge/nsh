//! Counts what of an app's modules runs (`nsh test --coverage`): a port of
//! `nsh-bundler/src/coverage.rs`. The transform runs before the JSX one, on
//! the code as written. Each statement and function calls `hit(module, n)`
//! of [`RUNTIME`] as it runs; the module's first statement, `cover`, says
//! what its counters are: the line of each, and the function's name.

use std::collections::HashSet;

use nshs::{
    diagnostics::{Diagnostics, Span},
    syntax::{
        SyntaxTransform,
        ast::{COUNTER as HIT, *},
        visit,
        visit::VisitMut,
    },
};

use crate::{jsx::text::quote, resolve::unprefixed};

/// The module of the functions the compiled code calls.
const RUNTIME: &str = "nsh:coverage";

/// The transform: before [`crate::jsx::NshJsx`].
#[derive(Debug, Clone)]
pub struct Coverage {
    /// The app's directory: the modules below it are counted, but tests,
    /// installed packages and nsh's own files.
    pub root: String,
}

impl Coverage {
    /// The path in the app of the module at `path`, when it is counted.
    fn counted(&self, path: &str) -> Option<String> {
        let (root, path) = (self.root.replace('\\', "/"), path.replace('\\', "/"));
        let path = path
            .strip_prefix(unprefixed(&root).trim_end_matches('/'))?
            .strip_prefix('/')?;
        let (stem, extension) = path.rsplit_once('.')?;
        let outside = |part: &str| matches!(part, "node_modules" | ".nsh");
        let counted = matches!(extension, "tsx" | "ts" | "jsx" | "js")
            && !stem.ends_with(".test")
            && !path.split('/').any(outside)
            && !path.contains(['\n', '\r', '?']);
        counted.then(|| path.to_owned())
    }
}

impl SyntaxTransform for Coverage {
    fn transform(&self, path: &str, text: &str, module: &mut Module) -> Diagnostics {
        let Some(path) = self.counted(path) else {
            return Diagnostics::new();
        };
        let mut c = Counter {
            module: id(&path),
            text,
            points: Vec::new(),
            names: HashSet::new(),
        };
        c.items(module);
        if c.points.is_empty() {
            return Diagnostics::new();
        }
        let points: Vec<String> = (c.points.iter())
            .map(|(line, name)| match name {
                Some(name) => format!("[{line},{}]", quote(name)),
                None => format!("[{line},null]"),
            })
            .collect();
        let text = format!(
            "import {{ hit as {HIT}, cover as __nsh_cover }} from {};\n__nsh_cover({}, {}, {});\n",
            quote(RUNTIME),
            c.module,
            quote(&path),
            quote(&format!("[{}]", points.join(",")))
        );
        let (mut prologue, diags) =
            nshs::syntax::parse_in(module.file, &text, module.module_ns().unwrap_or(""));
        crate::jsx::at_the_start(&mut prologue, module.file);
        module.prepend(prologue);
        diags
    }
}

/// The number of the module at `path` in its calls.
fn id(path: &str) -> u32 {
    (path.bytes()).fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

struct Counter<'t> {
    module: u32,
    text: &'t str,
    /// The line of each counter, and of a function's, its name.
    points: Vec<(usize, Option<String>)>,
    names: HashSet<String>,
}

fn number(value: f64) -> ExprKind {
    ExprKind::Number {
        value,
        is_int: true,
    }
}

/// Whether `s` keeps `this` for a method's functions ([`CLASS_THIS`]): the
/// compiler's, and the method's first statement.
fn keeps_this(s: &Stmt) -> bool {
    matches!(&s.kind, StmtKind::Let { name, .. } if name.name == CLASS_THIS)
}

/// Whether running `s` is counted: declarations of functions and types, and
/// blocks, are not.
fn is_counted(s: &Stmt) -> bool {
    !keeps_this(s)
        && !matches!(
            s.kind,
            StmtKind::Block(_)
                | StmtKind::Empty
                | StmtKind::Function(_)
                | StmtKind::LocalGenericFn { .. }
                | StmtKind::LocalType { .. }
        )
        && s.span.end > s.span.start
}

/// Whether `body` is that of an ambient member (`declare class`), which
/// only throws that the host does not provide it: it has no code.
fn is_ambient(body: &Block) -> bool {
    matches!(&body.stmts[..], [s] if matches!(s.kind, StmtKind::Throw(_)) && s.span == body.span)
}

impl Counter<'_> {
    /// The line and the column of `offset`, from 1.
    fn position(&self, offset: u32) -> (usize, usize) {
        let before = self.text.get(..offset as usize).unwrap_or(self.text);
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        (
            before.matches('\n').count() + 1,
            before[start..].chars().count() + 1,
        )
    }

    /// Where the value `value` of the arrow function at `arrow` starts, with
    /// what is before it (parentheses, which the syntax tree has not, and
    /// comments).
    fn value_start(&self, arrow: Span, value: Span) -> Span {
        let head = (self.text.get(arrow.start as usize..value.start as usize)).unwrap_or("");
        let start = head.rfind("=>").map_or(value.start, |i| {
            let after = &head[i + 2..];
            let space = after.len() - after.trim_start().len();
            arrow.start + (i + 2 + space) as u32
        });
        Span { start, ..value }
    }

    /// Where the function of the member at `member` starts, its name
    /// before it: at its parameters (or type parameters).
    fn params_start(&self, member: Span) -> Span {
        let text = self.text.get(member.start as usize..).unwrap_or("");
        let start = member.start + text.find(['(', '<']).unwrap_or(0) as u32;
        Span { start, ..member }
    }

    /// The call that counts the next counter, before what is at `span`.
    fn hit(&mut self, span: Span, name: Option<String>) -> Expr {
        let (line, _) = self.position(span.start);
        // (Not the place of what it counts: the checker knows statements by
        // their places.)
        let span = Span {
            end: span.start,
            ..span
        };
        let at = |kind| Expr { kind, span };
        let args = [self.module as f64, self.points.len() as f64];
        self.points.push((line, name));
        at(ExprKind::Call {
            callee: Box::new(at(ExprKind::Ident(Ident {
                name: HIT.into(),
                span,
            }))),
            type_args: Vec::new(),
            args: args.map(|value| at(number(value))).into(),
            optional: false,
        })
    }

    fn hit_stmt(&mut self, span: Span, name: Option<String>) -> Stmt {
        let hit = self.hit(span, name);
        Stmt {
            span: hit.span,
            kind: StmtKind::Expr(hit),
        }
    }

    fn function_name(&mut self, span: Span, name: Option<&str>) -> String {
        match name {
            Some(name) if self.names.insert(name.to_owned()) => name.to_owned(),
            name => {
                let (line, column) = self.position(span.start);
                format!("({}:{line}:{column})", name.unwrap_or("anonymous"))
            }
        }
    }

    fn function(&mut self, body: &mut Block, span: Span, name: Option<&str>) {
        if is_ambient(body) {
            return;
        }
        let name = self.function_name(span, name);
        let hit = self.hit_stmt(span, Some(name));
        let first = usize::from(body.stmts.first().is_some_and(keeps_this));
        body.stmts.insert(first, hit);
    }

    /// Counts the module's statements, and what is in them.
    fn items(&mut self, module: &mut Module) {
        let namespaces: std::collections::HashMap<usize, String> =
            std::mem::take(&mut module.stmt_ns).into_iter().collect();
        for (i, mut item) in std::mem::take(&mut module.items).into_iter().enumerate() {
            let hit = match &item {
                Item::Stmt(s) if is_counted(s) => Some(self.hit_stmt(s.span, None)),
                Item::Class(c) => Some(self.hit_stmt(c.span, None)),
                Item::Export(d) if d.source.is_some() && d.all.is_none() && !d.type_only => {
                    Some(self.hit_stmt(d.span, None))
                }
                _ => None,
            };
            self.visit_item(&mut item);
            let namespace = namespaces.get(&i);
            for item in hit.map(Item::Stmt).into_iter().chain([item]) {
                if let (Item::Stmt(_), Some(ns)) = (&item, namespace) {
                    module.stmt_ns.push((module.items.len(), ns.clone()));
                }
                module.items.push(item);
            }
        }
    }

    fn stmts(&mut self, stmts: Vec<Stmt>) -> Vec<Stmt> {
        let mut out = Vec::with_capacity(stmts.len() * 2);
        for mut s in stmts {
            if is_counted(&s) {
                out.push(self.hit_stmt(s.span, None));
            }
            self.visit_stmt(&mut s);
            out.push(s);
        }
        out
    }

    /// The body of an `if` or a loop: a block when it is one statement.
    fn single_body(&mut self, body: &mut Stmt) {
        if is_counted(body) {
            let span = body.span;
            let empty = Stmt {
                kind: StmtKind::Empty,
                span,
            };
            let stmts = self.stmts(vec![std::mem::replace(body, empty)]);
            let stmts = stmts.into();
            body.kind = StmtKind::Block(Block { stmts, span });
        } else {
            self.visit_stmt(body);
        }
    }
}

impl VisitMut for Counter<'_> {
    fn visit_block(&mut self, b: &mut Block) {
        if is_ambient(b) {
            return;
        }
        let stmts = std::mem::take(&mut b.stmts);
        b.stmts = self.stmts(stmts.into_iter().collect()).into();
    }

    fn visit_stmt(&mut self, s: &mut Stmt) {
        match &mut s.kind {
            StmtKind::If { cond, then, else_ } => {
                self.visit_expr(cond);
                self.single_body(then);
                if let Some(e) = else_ {
                    self.single_body(e);
                }
            }
            StmtKind::While { cond, body } | StmtKind::DoWhile { body, cond } => {
                self.visit_expr(cond);
                self.single_body(body);
            }
            StmtKind::For {
                init,
                cond,
                update,
                body,
            } => {
                if let Some(init) = init {
                    self.visit_stmt(init);
                }
                for e in cond.iter_mut().chain(update) {
                    self.visit_expr(e);
                }
                self.single_body(body);
            }
            StmtKind::ForIn { object, body, .. } => {
                self.visit_expr(object);
                self.single_body(body);
            }
            StmtKind::ForOf { iterable, body, .. } => {
                self.visit_expr(iterable);
                self.single_body(body);
            }
            StmtKind::Switch { disc, cases } => {
                self.visit_expr(disc);
                for case in cases {
                    if let Some(test) = &mut case.test {
                        self.visit_expr(test);
                    }
                    case.body = self.stmts(std::mem::take(&mut case.body));
                }
            }
            _ => visit::walk_stmt(self, s),
        }
    }

    fn visit_fn(&mut self, f: &mut FnDecl) {
        visit::walk_fn(self, f);
        if f.native.is_none() {
            // (A generic arrow function in a variable has none.)
            let text = self.text.get(f.span.start as usize..).unwrap_or("");
            let head = text.strip_prefix("async").unwrap_or(text).trim_start();
            let arrow = head.starts_with(['<', '(']);
            let name = f.name.name.rsplit('.').next().map(str::to_owned);
            self.function(&mut f.body, f.span, name.as_deref().filter(|_| !arrow));
        }
    }

    fn visit_ctor(&mut self, c: &mut CtorDecl) {
        visit::walk_ctor(self, c);
        if is_ambient(&c.body) {
            return;
        }
        // (After `super(...)`, which must come first where there is one.)
        let span = self.params_start(c.span);
        let name = self.function_name(span, None);
        let hit = self.hit_stmt(span, Some(name));
        let is_super = |s: &Stmt| {
            matches!(&s.kind, StmtKind::Expr(Expr { kind: ExprKind::Call { callee, .. }, .. })
                if matches!(callee.kind, ExprKind::Super))
        };
        let after = |s: &Stmt| is_super(s) || keeps_this(s);
        let at = c.body.stmts.iter().rposition(after).map_or(0, |i| i + 1);
        c.body.stmts.insert(at, hit);
    }

    fn visit_method(&mut self, m: &mut MethodDecl) {
        visit::walk_method(self, m);
        let span = self.params_start(m.name.span);
        if let Some(body) = &mut m.body {
            self.function(body, span, None);
        }
    }

    fn visit_lambda(&mut self, l: &mut Lambda) {
        // (That of an `import()`, the compiler's.)
        let made = matches!(&l.body, LambdaBody::Expr(e)
            if matches!(&e.kind, ExprKind::Ident(name) if name.name.starts_with('#')));
        if made {
            return;
        }
        visit::walk_lambda(self, l);
        let text = self.text.get(l.span.start as usize..).unwrap_or("");
        let written =
            l.is_arrow || text.starts_with("function") || text.starts_with("async function");
        // (A method of an object.)
        let span = if written {
            l.span
        } else {
            self.params_start(l.span)
        };
        match &mut l.body {
            LambdaBody::Block(body) => {
                let name = l.name.as_ref().map(|n| n.name.clone());
                self.function(body, span, name.as_deref());
            }
            LambdaBody::Expr(e) => {
                let name = self.function_name(span, None);
                let function = self.hit(span, Some(name));
                let line = self.hit(self.value_start(l.span, e.span), None);
                let place = e.span;
                let value = std::mem::replace(&mut **e, line.clone());
                let mut values = vec![function, line];
                match value.kind {
                    ExprKind::Comma(items) => values.extend(items),
                    _ => values.push(value),
                }
                **e = Expr {
                    kind: ExprKind::Comma(values),
                    span: place,
                };
            }
        }
    }
}
