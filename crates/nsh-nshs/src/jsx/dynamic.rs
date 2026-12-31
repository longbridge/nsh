//! Which expressions may change.

use nshs::syntax::{ast::*, visit, visit::VisitMut};

use super::Gen;

/// Whether an expression's value may change: it calls something or reads a
/// member, outside nested functions.
pub(super) fn is_dynamic(e: &Expr) -> bool {
    changes(e).unwrap_or_else(|| {
        // (A copy: there is no visitor that only reads.)
        let mut found = FindDynamic(false);
        visit::walk_expr(&mut found, &mut e.clone());
        found.0
    })
}

/// [`is_dynamic`], when the kind of `e` alone tells.
fn changes(e: &Expr) -> Option<bool> {
    match &e.kind {
        ExprKind::Call { .. }
        | ExprKind::New { .. }
        | ExprKind::NewExpr { .. }
        | ExprKind::Member { .. }
        | ExprKind::Index { .. }
        | ExprKind::Chain(_)
        | ExprKind::JsxElement(_)
        | ExprKind::Jsx(..) => Some(true),
        ExprKind::Lambda(_)
        | ExprKind::ClassExpr { .. }
        | ExprKind::Ident(_)
        | ExprKind::Str(_)
        | ExprKind::Number { .. }
        | ExprKind::Bool(_)
        | ExprKind::Null => Some(false),
        _ => None,
    }
}

/// Whether `e` makes an object each time it is evaluated (`{ … }`, `[…]`).
pub(super) fn makes_object(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Object(_) | ExprKind::ObjectComputed(_) | ExprKind::Array(_) => true,
        ExprKind::As { expr, .. } | ExprKind::Satisfies { expr, .. } => makes_object(expr),
        ExprKind::Cond { then, else_, .. } => makes_object(then) && makes_object(else_),
        _ => false,
    }
}

struct FindDynamic(bool);

pub(super) fn is_function(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Lambda(_))
}

/// What a spread (`{...e}`) passes to `merge` or `spread`: `e`, or
/// `() => e` when it may change.
pub(super) fn spread_source(e: Expr, g: &mut Gen) -> String {
    let dynamic = is_dynamic(&e);
    let hole = g.hole(e);
    if dynamic {
        format!("() => {hole}")
    } else {
        hole
    }
}

impl VisitMut for FindDynamic {
    fn visit_expr(&mut self, e: &mut Expr) {
        match changes(e) {
            _ if self.0 => {}
            Some(dynamic) => self.0 = dynamic,
            None => visit::walk_expr(self, e),
        }
    }
}
