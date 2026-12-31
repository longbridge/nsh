//! The names in scope while the module is visited.

use std::collections::HashMap;

use nshs::syntax::{ast::*, visit, visit::VisitMut};

use super::{Compiler, text::quote};

/// The names a scope declares, and how.
pub(super) type Scope = HashMap<String, Name>;

/// How a name is declared, as far as assigning it goes.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Name {
    /// A `const` or an import: code may not assign it.
    Constant,
    /// A `let`, a `var`, a function or a class.
    Variable,
    /// A parameter.
    Parameter,
}

impl From<LetKind> for Name {
    fn from(kind: LetKind) -> Self {
        match kind {
            LetKind::Const => Name::Constant,
            _ => Name::Variable,
        }
    }
}

fn pattern_names(p: &Pattern, out: &mut Vec<String>) {
    match p {
        Pattern::Target(e) => {
            if let ExprKind::Ident(i) = &e.kind {
                out.push(i.name.clone());
            }
        }
        Pattern::Array { elems, rest, .. } => {
            for el in elems.iter().flatten() {
                pattern_names(&el.pattern, out);
            }
            if let Some(r) = rest {
                pattern_names(r, out);
            }
        }
        Pattern::Object { props, rest, .. } => {
            for (_, el) in props {
                pattern_names(&el.pattern, out);
            }
            if let Some(r) = rest {
                pattern_names(r, out);
            }
        }
    }
}

/// The names `stmts` declare (not in nested blocks).
fn declared<'a>(stmts: impl IntoIterator<Item = &'a Stmt>) -> Scope {
    let mut scope = Scope::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Let { kind, name, .. } => {
                scope.insert(name.name.clone(), Name::from(*kind));
            }
            StmtKind::LetPattern { kind, pattern, .. } => {
                let mut names = Vec::new();
                pattern_names(pattern, &mut names);
                scope.extend(names.into_iter().map(|n| (n, Name::from(*kind))));
            }
            StmtKind::Using { name, .. } => {
                scope.insert(name.name.clone(), Name::Constant);
            }
            StmtKind::Function(f) => {
                scope.insert(f.name.name.clone(), Name::Variable);
            }
            StmtKind::LocalClass { name, .. } | StmtKind::LocalGenericFn { name, .. } => {
                scope.insert(name.name.clone(), Name::Variable);
            }
            _ => {}
        }
    }
    scope
}

fn params_scope<'a>(params: impl IntoIterator<Item = &'a Param>) -> Scope {
    let mut names = Vec::new();
    for p in params {
        names.push(p.name.name.clone());
        if let Some(pattern) = &p.pattern {
            pattern_names(pattern, &mut names);
        }
    }
    names.into_iter().map(|n| (n, Name::Parameter)).collect()
}

impl Compiler<'_> {
    /// The names the module declares.
    pub(super) fn module_scope(&self, m: &Module) -> Scope {
        module_scope(m, self.ns.as_deref())
    }
}

impl VisitMut for Compiler<'_> {
    fn visit_module(&mut self, m: &mut Module) {
        let top = self.module_scope(m);
        self.within(top, |c| visit::walk_module(c, m));
    }

    fn visit_fn(&mut self, f: &mut FnDecl) {
        self.within(params_scope(&f.params), |c| visit::walk_fn(c, f));
    }

    fn visit_lambda(&mut self, l: &mut Lambda) {
        let mut scope = params_scope(&l.params);
        if let Some(n) = &l.name {
            scope.insert(n.name.clone(), Name::Variable);
        }
        self.within(scope, |c| visit::walk_lambda(c, l));
    }

    fn visit_ctor(&mut self, ctor: &mut CtorDecl) {
        let scope = params_scope(ctor.params.iter().map(|p| &p.param));
        self.within(scope, |c| visit::walk_ctor(c, ctor));
    }

    fn visit_method(&mut self, m: &mut MethodDecl) {
        self.within(params_scope(&m.params), |c| visit::walk_method(c, m));
    }

    fn visit_block(&mut self, b: &mut Block) {
        self.within(declared(&b.stmts), |c| visit::walk_block(c, b));
    }

    fn visit_catch(&mut self, clause: &mut CatchClause) {
        let param = clause
            .param
            .iter()
            .map(|(p, _)| (p.name.clone(), Name::Parameter));
        self.within(param.collect(), |c| visit::walk_catch(c, clause));
    }

    fn visit_stmt(&mut self, s: &mut Stmt) {
        let scope = match &s.kind {
            StmtKind::For { init, .. } => declared(init.as_deref()),
            StmtKind::ForIn { kind, name, .. } | StmtKind::ForOf { kind, name, .. } => {
                Scope::from([(name.name.clone(), Name::from(*kind))])
            }
            StmtKind::Switch { cases, .. } => declared(cases.iter().flat_map(|c| &c.body)),
            _ => return visit::walk_stmt(self, s),
        };
        self.within(scope, |c| visit::walk_stmt(c, s));
    }

    fn visit_expr(&mut self, e: &mut Expr) {
        if matches!(e.kind, ExprKind::JsxElement(_)) {
            self.outermost(e);
        } else if self.meta_path.is_some() && is_import_meta_url(e) {
            let path = self.meta_path.clone().expect("the module's path");
            let call = format!("{}({})", self.use_helper("metaUrl"), quote(&path));
            *e = self.parse(&call, Vec::new(), e.span);
        } else {
            visit::walk_expr(self, e);
        }
    }
}

/// Whether `e` is `import.meta.url`.
fn is_import_meta_url(e: &Expr) -> bool {
    let ExprKind::Member {
        object, property, ..
    } = &e.kind
    else {
        return false;
    };
    property.name == "url" && matches!(object.kind, ExprKind::ImportMeta(_))
}

impl Compiler<'_> {
    /// Does `visit` with the names of `scope` declared.
    fn within(&mut self, scope: Scope, visit: impl FnOnce(&mut Self)) {
        self.scopes.push(scope);
        visit(self);
        self.scopes.pop();
    }

    /// How `name` is declared here (`Constant`: also an undeclared global).
    pub(super) fn declared(&self, name: &str) -> Name {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name).copied())
            .unwrap_or(Name::Constant)
    }

    /// The binding `name` names here, if any: (whether it is the module's
    /// own top-level binding).
    pub(super) fn binding(&self, name: &str) -> Option<bool> {
        let i = self.scopes.iter().rposition(|s| s.contains_key(name))?;
        Some(i == 0)
    }
}

/// The names module `m` declares or imports.
fn module_scope(m: &Module, ns: Option<&str>) -> Scope {
    let mut top = Scope::new();
    let mut add = |name: &str, how: Name| {
        let n = match ns {
            Some(ns) => name
                .strip_prefix(ns)
                .and_then(|r| r.strip_prefix('.'))
                .unwrap_or(name),
            None => name,
        };
        if !n.contains('.') {
            top.insert(n.to_string(), how);
        }
    };
    for item in &m.items {
        match item {
            Item::Function(f) => add(&f.name.name, Name::Variable),
            Item::Class(c) => add(&c.name.name, Name::Variable),
            Item::Enum(e) => add(&e.name.name, Name::Variable),
            Item::Stmt(s) => {
                for (n, a) in declared([s]) {
                    add(&n, a);
                }
            }
            Item::Import(i) => {
                for n in i
                    .default
                    .iter()
                    .chain(&i.namespace)
                    .chain(i.names.iter().map(|n| &n.local))
                {
                    add(&n.name, Name::Constant);
                }
            }
            _ => {}
        }
    }
    top
}

/// Whether the module (its names below `ns`) declares or imports `name`,
/// a value or a type.
pub(super) fn declares(m: &Module, ns: Option<&str>, name: &str) -> bool {
    let is = |n: &str| {
        let n = ns
            .and_then(|ns| n.strip_prefix(ns)?.strip_prefix('.'))
            .unwrap_or(n);
        n == name
    };
    m.items.iter().any(|item| match item {
        Item::Interface(i) => is(&i.name.name),
        Item::TypeAlias { name, .. } => is(&name.name),
        _ => false,
    }) || module_scope(m, ns).contains_key(name)
}
