//! A build-time check of inline `List` cell functions that read their own
//! `item()` or `index()` into a local constant and display that constant: a
//! `List` cell function runs once per cell and the cell is reused for other
//! rows as the user scrolls, so a snapshot read at the top of the cell stays
//! stuck on the first row it showed. Reported as a warning, with the reactive
//! form to read where it is used instead.

use oxc::{
    ast::ast::{
        ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, CallExpression, ChainElement,
        Class, Expression, FormalParameters, Function, FunctionBody, IdentifierReference,
        ImportDeclarationSpecifier, JSXAttributeItem, JSXAttributeName, JSXChild, JSXElement,
        JSXElementName, JSXExpression, JSXMemberExpressionObject, JSXSpreadAttribute,
        ObjectPropertyKind, Program, PropertyKey, ReturnStatement, Statement,
        StaticMemberExpression, TSType, VariableDeclaration, VariableDeclarationKind,
    },
    ast_visit::{Visit, walk},
    semantic::Scoping,
    span::Span,
    syntax::{scope::ScopeFlags, symbol::SymbolId},
};

/// A local constant in an inline `List` cell that snapshots `item()` or
/// `index()` and is displayed in the returned JSX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListCellSnapshot {
    /// 1-based line and column of the local declaration.
    pub(crate) line: usize,
    pub(crate) column: usize,
    /// The local constant's name as written.
    pub(crate) binding: String,
    /// The cell parameter's name (`item`, `index`, ...).
    pub(crate) param: String,
    /// The reactive expression to read in JSX (e.g. `item().title` or `index()`).
    pub(crate) example: String,
}

impl ListCellSnapshot {
    /// What the warning says.
    pub(crate) fn message(&self) -> String {
        format!(
            "`{}` reads `{}()` once when the `List` cell is created and does not update when the \
             cell is recycled; read `{}()` where it is used instead, for example `<Text>{{{}}}</Text>`",
            self.binding, self.param, self.param, self.example
        )
    }
}

/// Finds inline `List` cell functions in `program` (`source` its text,
/// `scoping` its scopes) that read their own `item()` or `index()` into a
/// local constant and display that constant in JSX.
pub(crate) fn check(
    program: &Program<'_>,
    source: &str,
    scoping: &Scoping,
) -> Vec<ListCellSnapshot> {
    // Most modules do not mention `List` and are not inspected at all.
    if !source.contains("List") {
        return Vec::new();
    }
    let imports = nsh_list_imports(program);
    if imports.list_symbols.is_empty() && imports.nsh_namespaces.is_empty() {
        return Vec::new();
    }
    let mut finder = Finder {
        source,
        scoping,
        imports,
        found: Vec::new(),
    };
    finder.visit_program(program);
    finder.found
}

/// Value imports of `List` (and namespace imports) from `"nsh"`.
#[derive(Default)]
struct NshListImports {
    list_symbols: Vec<SymbolId>,
    nsh_namespaces: Vec<SymbolId>,
}

fn nsh_list_imports(program: &Program<'_>) -> NshListImports {
    let mut out = NshListImports::default();
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        if import.import_kind.is_type() || import.source.value.as_str() != "nsh" {
            continue;
        }
        let Some(specifiers) = &import.specifiers else {
            continue;
        };
        for specifier in specifiers {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(s)
                    if !s.import_kind.is_type() && s.imported.name().as_str() == "List" =>
                {
                    if let Some(sym) = s.local.symbol_id.get() {
                        out.list_symbols.push(sym);
                    }
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                    if let Some(sym) = s.local.symbol_id.get() {
                        out.nsh_namespaces.push(sym);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

struct Finder<'s> {
    source: &'s str,
    scoping: &'s Scoping,
    imports: NshListImports,
    found: Vec<ListCellSnapshot>,
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        if self.is_nsh_list(el) {
            self.check_list_element(el);
        }
        walk::walk_jsx_element(self, el);
    }
}

impl Finder<'_> {
    fn is_nsh_list(&self, el: &JSXElement<'_>) -> bool {
        match &el.opening_element.name {
            JSXElementName::IdentifierReference(r) => self
                .resolved_symbol(r)
                .is_some_and(|sym| self.imports.list_symbols.contains(&sym)),
            JSXElementName::MemberExpression(m) => {
                m.property.name.as_str() == "List"
                    && matches!(
                        &m.object,
                        JSXMemberExpressionObject::IdentifierReference(obj)
                            if self
                                .resolved_symbol(obj)
                                .is_some_and(|sym| self.imports.nsh_namespaces.contains(&sym))
                    )
            }
            _ => false,
        }
    }

    fn resolved_symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id())
    }

    fn check_list_element(&mut self, el: &JSXElement<'_>) {
        // An explicit `children` prop overrides or conflicts with JSX children.
        let has_explicit_children = el.opening_element.attributes.iter().any(|attr| {
            matches!(
                attr,
                JSXAttributeItem::Attribute(a)
                    if matches!(&a.name, JSXAttributeName::Identifier(id) if id.name == "children")
            )
        });
        if has_explicit_children {
            return;
        }
        let Some((params, body)) = inline_sync_cell_child(&el.children) else {
            return;
        };
        self.check_cell_function(params, body);
    }

    fn check_cell_function<'a>(
        &mut self,
        params: &FormalParameters<'a>,
        body: &'a FunctionBody<'a>,
    ) {
        // Only plain, non-defaulted, never-reassigned parameter 0 (`item`) and
        // parameter 1 (`index`).
        let mut cell_params = Vec::with_capacity(2);
        for param in params.items.iter().take(2) {
            if param.initializer.is_some() {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &param.pattern else {
                continue;
            };
            let Some(sym) = id.symbol_id.get() else {
                continue;
            };
            if is_reassigned(self.scoping, sym) {
                continue;
            }
            cell_params.push(CellParam {
                symbol: sym,
                name: id.name.as_str(),
            });
        }
        if cell_params.is_empty() {
            return;
        }

        // Collect top-level snapshot declarations and local JSX-holding variables.
        let mut roots: Vec<RootSnapshot<'_>> = Vec::new();
        let mut bindings: Vec<SnapshotBinding<'_>> = Vec::new();
        let mut jsx_vars: Vec<(SymbolId, &Expression<'a>)> = Vec::new();

        for statement in &body.statements {
            let Statement::VariableDeclaration(decl) = statement else {
                continue;
            };
            self.collect_variable_declaration(
                decl,
                &cell_params,
                &mut roots,
                &mut bindings,
                &mut jsx_vars,
            );
        }

        if roots.is_empty() {
            return;
        }

        // Check which snapshot bindings are displayed in the returned JSX.
        let mut checker = ReturnDisplayChecker {
            scoping: self.scoping,
            bindings: &bindings,
            roots: &mut roots,
            jsx_vars: &jsx_vars,
            visited_jsx_vars: vec![false; jsx_vars.len()],
        };
        for statement in &body.statements {
            checker.visit_statement(statement);
        }

        for root in roots {
            let Some(display) = root.displayed else {
                continue;
            };
            let (line, column) = crate::compile::position(self.source, root.span.start);
            let binding = root.single_binding.unwrap_or(display.binding).to_owned();
            let prop = root.prop_hint.or(display.prop_hint);
            let example = match prop {
                Some(prop) => format!("{}().{prop}", root.param),
                None => format!("{}()", root.param),
            };
            self.found.push(ListCellSnapshot {
                line,
                column,
                binding,
                param: root.param.to_owned(),
                example,
            });
        }
    }

    fn collect_variable_declaration<'a>(
        &self,
        decl: &'a VariableDeclaration<'a>,
        cell_params: &[CellParam<'a>],
        roots: &mut Vec<RootSnapshot<'a>>,
        bindings: &mut Vec<SnapshotBinding<'a>>,
        jsx_vars: &mut Vec<(SymbolId, &'a Expression<'a>)>,
    ) {
        if !matches!(
            decl.kind,
            VariableDeclarationKind::Const | VariableDeclarationKind::Let
        ) {
            return;
        }
        let is_let = decl.kind == VariableDeclarationKind::Let;
        for declarator in &decl.declarations {
            let Some(init) = &declarator.init else {
                continue;
            };

            // Track local variables holding JSX elements/fragments (e.g.
            // `const label = <Text>{title}</Text>; return <View>{label}</View>;`)
            // so returned references to them are checked too.
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && let Some(sym) = id.symbol_id.get()
                && !is_reassigned(self.scoping, sym)
                && expr_has_direct_jsx(init)
            {
                jsx_vars.push((sym, init));
            }

            let mut read_finder = EagerReadFinder {
                scoping: self.scoping,
                cell_params,
                bindings,
                direct_param: None,
                chained_root: None,
            };
            let is_direct_param_call = read_finder.param_of_expr(init).is_some();
            read_finder.visit_expression(init);

            let (root_idx, root_binding_override, chained_prop_hint) =
                if let Some(hit) = read_finder.direct_param {
                    let single_binding = match &declarator.id {
                        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
                        _ => None,
                    };
                    let idx = roots.len();
                    roots.push(RootSnapshot {
                        span: declarator.span,
                        param: hit.param,
                        single_binding,
                        prop_hint: hit.prop,
                        displayed: None,
                    });
                    (idx, None, None)
                } else if let Some(hit) = read_finder.chained_root {
                    // Keep the chained property hint on the derived binding
                    // itself so an undisplayed derived binding (e.g. `const id
                    // = row.id` only used in `onPress`) cannot hijack the
                    // suggestion for a displayed read like `{row.title}`.
                    (hit.root_idx, Some(hit.root_binding), hit.prop)
                } else {
                    continue;
                };

            let mut pattern_bindings = Vec::new();
            collect_pattern_bindings(&declarator.id, is_direct_param_call, &mut pattern_bindings);
            for (sym, name, prop_hint) in pattern_bindings {
                if is_let && is_reassigned(self.scoping, sym) {
                    continue;
                }
                bindings.push(SnapshotBinding {
                    symbol: sym,
                    root_binding: root_binding_override.unwrap_or(name),
                    root_idx,
                    prop_hint: prop_hint.or(chained_prop_hint),
                });
            }
        }
    }
}

/// The single meaningful inline synchronous block-bodied function child of a
/// `<List>` element, if any.
fn inline_sync_cell_child<'a>(
    children: &'a [JSXChild<'a>],
) -> Option<(&'a FormalParameters<'a>, &'a FunctionBody<'a>)> {
    let mut only = None;
    for child in children {
        match child {
            JSXChild::Text(t) if t.value.trim().is_empty() => continue,
            JSXChild::ExpressionContainer(c)
                if matches!(c.expression, JSXExpression::EmptyExpression(_)) =>
            {
                continue;
            }
            _ => {
                if only.is_some() {
                    return None;
                }
                only = Some(child);
            }
        }
    }
    let JSXChild::ExpressionContainer(container) = only? else {
        return None;
    };
    let expr = container.expression.as_expression()?.get_inner_expression();
    match expr {
        // Expression-bodied arrows (`(item) => <Text>{item().title}</Text>`)
        // cannot declare local constants.
        Expression::ArrowFunctionExpression(f) if !f.r#async => {
            if let ArrowFunctionBody::FunctionBody(body) = &f.body {
                Some((&f.params, body.as_ref()))
            } else {
                None
            }
        }
        Expression::FunctionExpression(f) if !f.r#async && !f.generator => {
            Some((&f.params, f.body.as_deref()?))
        }
        _ => None,
    }
}

fn is_reassigned(scoping: &Scoping, symbol: SymbolId) -> bool {
    scoping
        .get_resolved_references(symbol)
        .any(|r| r.is_write())
}

/// The symbol `id` resolves to when referenced as a runtime value (excluding
/// TypeScript type-only positions such as `typeof x`).
fn resolved_value_symbol(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
    let reference = scoping.get_reference(id.reference_id.get()?);
    (!reference.is_type())
        .then(|| reference.symbol_id())
        .flatten()
}

struct CellParam<'a> {
    symbol: SymbolId,
    name: &'a str,
}

struct RootSnapshot<'a> {
    span: Span,
    param: &'a str,
    /// `Some(name)` for `const name = ...`; `None` for destructuring patterns.
    single_binding: Option<&'a str>,
    /// Property accessed directly on `item()` (e.g. `title` in `item().title`).
    prop_hint: Option<&'a str>,
    displayed: Option<DisplayHit<'a>>,
}

struct DisplayHit<'a> {
    binding: &'a str,
    prop_hint: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct SnapshotBinding<'a> {
    symbol: SymbolId,
    /// Binding name on the root snapshot declaration (for destructured roots).
    root_binding: &'a str,
    root_idx: usize,
    /// Property key when destructured from `item()` (e.g. `const { title } = item()`).
    prop_hint: Option<&'a str>,
}

struct DirectParamHit<'a> {
    param: &'a str,
    prop: Option<&'a str>,
}

struct ChainedHit<'a> {
    root_idx: usize,
    root_binding: &'a str,
    prop: Option<&'a str>,
}

/// Calls that establish reactive/untracked scopes or allocate state rather than
/// snapshotting a plain display value.
fn is_reactive_or_untracked_call(call: &CallExpression<'_>) -> bool {
    let name = match call.callee.get_inner_expression() {
        Expression::Identifier(id) => id.name.as_str(),
        Expression::StaticMemberExpression(m) => m.property.name.as_str(),
        _ => return false,
    };
    matches!(
        name,
        "untracked"
            | "signal"
            | "computed"
            | "effect"
            | "linkedSignal"
            | "cleanup"
            | "onCleanup"
            | "batch"
            | "memo"
            | "stored"
            | "createSignal"
            | "createMemo"
    )
}

/// Finds eager reads of a tracked `item()` / `index()` parameter or an earlier
/// snapshot binding in a variable initializer, without entering nested
/// functions, JSX expressions, or reactive/untracked helpers.
struct EagerReadFinder<'a, 'b> {
    scoping: &'b Scoping,
    cell_params: &'b [CellParam<'a>],
    bindings: &'b [SnapshotBinding<'a>],
    direct_param: Option<DirectParamHit<'a>>,
    chained_root: Option<ChainedHit<'a>>,
}

impl<'a> EagerReadFinder<'a, '_> {
    fn param_for_call(&self, call: &CallExpression<'a>) -> Option<&'a str> {
        if !call.arguments.is_empty() {
            return None;
        }
        let Expression::Identifier(id) = call.callee.get_inner_expression() else {
            return None;
        };
        let sym = resolved_value_symbol(self.scoping, id)?;
        self.cell_params
            .iter()
            .find(|p| p.symbol == sym)
            .map(|p| p.name)
    }

    fn snapshot_binding(&self, id: &IdentifierReference<'a>) -> Option<&SnapshotBinding<'a>> {
        let sym = resolved_value_symbol(self.scoping, id)?;
        self.bindings.iter().find(|b| b.symbol == sym)
    }

    fn param_of_expr(&self, expr: &Expression<'a>) -> Option<&'a str> {
        match expr.get_inner_expression() {
            Expression::CallExpression(call) => self.param_for_call(call),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.param_for_call(call),
                _ => None,
            },
            _ => None,
        }
    }
}

impl<'a> Visit<'a> for EagerReadFinder<'a, '_> {
    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if let Some(param) = self.param_of_expr(&member.object) {
            self.direct_param.get_or_insert(DirectParamHit {
                param,
                prop: Some(member.property.name.as_str()),
            });
            return;
        }
        if let Expression::Identifier(id) = member.object.get_inner_expression()
            && let Some(binding) = self.snapshot_binding(id)
        {
            self.chained_root.get_or_insert(ChainedHit {
                root_idx: binding.root_idx,
                root_binding: binding.root_binding,
                prop: binding.prop_hint.or(Some(member.property.name.as_str())),
            });
            return;
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        // Check tracked cell parameters by symbol first so a parameter named
        // `signal` or `computed` is still recognized as the List cell accessor.
        if let Some(param) = self.param_for_call(call) {
            self.direct_param
                .get_or_insert(DirectParamHit { param, prop: None });
            return;
        }
        if is_reactive_or_untracked_call(call) {
            return;
        }
        // For method calls like `row.toString()` or `item().toString()`, visit
        // the receiver directly so the method name is not treated as a data
        // field hint.
        if let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() {
            self.visit_expression(&member.object);
            for arg in &call.arguments {
                self.visit_argument(arg);
            }
            return;
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.direct_param.is_none()
            && self.chained_root.is_none()
            && let Some(binding) = self.snapshot_binding(id)
        {
            self.chained_root = Some(ChainedHit {
                root_idx: binding.root_idx,
                root_binding: binding.root_binding,
                prop: binding.prop_hint,
            });
        }
    }

    // Do not enter nested functions, classes, TS types, or JSX (expressions
    // inside JSX compile to reactive bindings).
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {}
    fn visit_jsx_fragment(&mut self, _: &oxc::ast::ast::JSXFragment<'a>) {}
}

/// Collects leaf binding identifiers from a declaration pattern.
fn collect_pattern_bindings<'a>(
    pattern: &BindingPattern<'a>,
    direct_item_object: bool,
    out: &mut Vec<(SymbolId, &'a str, Option<&'a str>)>,
) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => {
            if let Some(sym) = id.symbol_id.get() {
                out.push((sym, id.name.as_str(), None));
            }
        }
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                let key_name = if direct_item_object && !prop.computed {
                    match &prop.key {
                        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                        _ => None,
                    }
                } else {
                    None
                };
                match &prop.value {
                    BindingPattern::BindingIdentifier(id) => {
                        if let Some(sym) = id.symbol_id.get() {
                            out.push((sym, id.name.as_str(), key_name));
                        }
                    }
                    BindingPattern::AssignmentPattern(assign) => {
                        if let BindingPattern::BindingIdentifier(id) = &assign.left {
                            if let Some(sym) = id.symbol_id.get() {
                                out.push((sym, id.name.as_str(), key_name));
                            }
                        } else {
                            collect_pattern_bindings(&assign.left, false, out);
                        }
                    }
                    nested => collect_pattern_bindings(nested, false, out),
                }
            }
            if let Some(rest) = &obj.rest {
                collect_pattern_bindings(&rest.argument, false, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr.elements.iter().flatten() {
                collect_pattern_bindings(elem, false, out);
            }
            if let Some(rest) = &arr.rest {
                collect_pattern_bindings(&rest.argument, false, out);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            collect_pattern_bindings(&assign.left, direct_item_object, out);
        }
    }
}

/// Whether `expr` contains a JSX element or fragment outside nested functions.
fn expr_has_direct_jsx(expr: &Expression<'_>) -> bool {
    struct HasDirectJsx(bool);
    impl<'a> Visit<'a> for HasDirectJsx {
        fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
            self.0 = true;
        }
        fn visit_jsx_fragment(&mut self, _: &oxc::ast::ast::JSXFragment<'a>) {
            self.0 = true;
        }
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut v = HasDirectJsx(false);
    v.visit_expression(expr);
    v.0
}

/// Walks the cell function's `return` statements (without entering nested
/// functions) and checks returned JSX for displayed snapshot constants.
struct ReturnDisplayChecker<'a, 'b> {
    scoping: &'b Scoping,
    bindings: &'b [SnapshotBinding<'a>],
    roots: &'b mut [RootSnapshot<'a>],
    jsx_vars: &'b [(SymbolId, &'a Expression<'a>)],
    visited_jsx_vars: Vec<bool>,
}

impl<'a> Visit<'a> for ReturnDisplayChecker<'a, '_> {
    fn visit_return_statement(&mut self, ret: &ReturnStatement<'a>) {
        if let Some(arg) = &ret.argument {
            let mut finder = ReturnedJsxFinder {
                scoping: self.scoping,
                bindings: self.bindings,
                roots: self.roots,
                jsx_vars: self.jsx_vars,
                visited_jsx_vars: &mut self.visited_jsx_vars,
            };
            finder.visit_expression(arg);
        }
    }

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
}

/// Locates JSX elements/fragments returned by a `return` expression (including
/// through conditionals or local JSX variables).
struct ReturnedJsxFinder<'a, 'b> {
    scoping: &'b Scoping,
    bindings: &'b [SnapshotBinding<'a>],
    roots: &'b mut [RootSnapshot<'a>],
    jsx_vars: &'b [(SymbolId, &'a Expression<'a>)],
    visited_jsx_vars: &'b mut [bool],
}

impl<'a> Visit<'a> for ReturnedJsxFinder<'a, '_> {
    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        let mut display = DisplayChecker {
            scoping: self.scoping,
            bindings: self.bindings,
            roots: self.roots,
            jsx_vars: self.jsx_vars,
            visited_jsx_vars: self.visited_jsx_vars,
        };
        display.visit_jsx_element(el);
    }

    fn visit_jsx_fragment(&mut self, frag: &oxc::ast::ast::JSXFragment<'a>) {
        let mut display = DisplayChecker {
            scoping: self.scoping,
            bindings: self.bindings,
            roots: self.roots,
            jsx_vars: self.jsx_vars,
            visited_jsx_vars: self.visited_jsx_vars,
        };
        display.visit_jsx_fragment(frag);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let Some(sym) = resolved_value_symbol(self.scoping, id) else {
            return;
        };
        if let Some(pos) = self.jsx_vars.iter().position(|(s, _)| *s == sym)
            && !self.visited_jsx_vars[pos]
        {
            self.visited_jsx_vars[pos] = true;
            let expr = self.jsx_vars[pos].1;
            self.visit_expression(expr);
        }
    }

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
}

/// Walks a returned JSX subtree to find snapshot constants displayed in JSX
/// children or display attributes, skipping event handlers (`onX`), `ref`,
/// `key`, TS type positions, and nested functions.
struct DisplayChecker<'a, 'b> {
    scoping: &'b Scoping,
    bindings: &'b [SnapshotBinding<'a>],
    roots: &'b mut [RootSnapshot<'a>],
    jsx_vars: &'b [(SymbolId, &'a Expression<'a>)],
    visited_jsx_vars: &'b mut [bool],
}

impl<'a> DisplayChecker<'a, '_> {
    fn snapshot_binding(&self, id: &IdentifierReference<'a>) -> Option<SnapshotBinding<'a>> {
        let sym = resolved_value_symbol(self.scoping, id)?;
        self.bindings.iter().copied().find(|b| b.symbol == sym)
    }

    fn mark_displayed(&mut self, binding: SnapshotBinding<'a>, prop_hint: Option<&'a str>) {
        let root = &mut self.roots[binding.root_idx];
        let hint = binding.prop_hint.or(prop_hint);
        match &mut root.displayed {
            None => {
                root.displayed = Some(DisplayHit {
                    binding: binding.root_binding,
                    prop_hint: hint,
                });
            }
            Some(existing) if existing.prop_hint.is_none() && hint.is_some() => {
                existing.prop_hint = hint;
            }
            Some(_) => {}
        }
    }
}

fn is_non_display_attr_name(name: &str) -> bool {
    name == "ref"
        || name == "key"
        || (name.len() > 2 && name.starts_with("on") && name.as_bytes()[2].is_ascii_uppercase())
}

fn is_non_display_attr(name: &JSXAttributeName<'_>) -> bool {
    let JSXAttributeName::Identifier(id) = name else {
        return false;
    };
    is_non_display_attr_name(id.name.as_str())
}

fn static_object_property_name<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::StringLiteral(s) => Some(s.value.as_str()),
        _ => None,
    }
}

impl<'a> Visit<'a> for DisplayChecker<'a, '_> {
    fn visit_jsx_attribute(&mut self, attr: &oxc::ast::ast::JSXAttribute<'a>) {
        if is_non_display_attr(&attr.name) {
            return;
        }
        walk::walk_jsx_attribute(self, attr);
    }

    fn visit_jsx_spread_attribute(&mut self, spread: &JSXSpreadAttribute<'a>) {
        // Skip event-handler / `ref` / `key` entries in inline object literal
        // spreads such as `<View {...{ onPress }} />`.
        if let Expression::ObjectExpression(obj) = spread.argument.get_inner_expression() {
            for prop in &obj.properties {
                match prop {
                    ObjectPropertyKind::ObjectProperty(p) => {
                        if !p.computed
                            && static_object_property_name(&p.key)
                                .is_some_and(is_non_display_attr_name)
                        {
                            continue;
                        }
                        if p.computed {
                            self.visit_property_key(&p.key);
                        }
                        self.visit_expression(&p.value);
                    }
                    ObjectPropertyKind::SpreadProperty(s) => {
                        self.visit_expression(&s.argument);
                    }
                }
            }
            return;
        }
        walk::walk_jsx_spread_attribute(self, spread);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        // Calling a local binding directly (`getter()`) is a function/signal
        // call rather than displaying a plain constant; for method calls like
        // `row.toUpperCase()`, visit the receiver without using the method name
        // as a field hint.
        match call.callee.get_inner_expression() {
            Expression::Identifier(_) => {}
            Expression::StaticMemberExpression(member) => {
                self.visit_expression(&member.object);
            }
            _ => self.visit_expression(&call.callee),
        }
        for arg in &call.arguments {
            self.visit_argument(arg);
        }
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(id) = member.object.get_inner_expression()
            && let Some(binding) = self.snapshot_binding(id)
        {
            self.mark_displayed(binding, Some(member.property.name.as_str()));
            return;
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(binding) = self.snapshot_binding(id) {
            self.mark_displayed(binding, None);
            return;
        }
        let Some(sym) = resolved_value_symbol(self.scoping, id) else {
            return;
        };
        if let Some(pos) = self.jsx_vars.iter().position(|(s, _)| *s == sym)
            && !self.visited_jsx_vars[pos]
        {
            self.visited_jsx_vars[pos] = true;
            let expr = self.jsx_vars[pos].1;
            self.visit_expression(expr);
        }
    }

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
}

#[cfg(test)]
mod tests {
    use oxc::{allocator::Allocator, parser::Parser, semantic::SemanticBuilder, span::SourceType};

    use super::*;

    fn found(source: &str) -> Vec<ListCellSnapshot> {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, source, SourceType::tsx()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let scoping = SemanticBuilder::new()
            .build(&parsed.program)
            .semantic
            .into_scoping();
        check(&parsed.program, source, &scoping)
    }

    #[test]
    fn warns_on_item_and_index_snapshots_displayed_in_list_cells() {
        let source = r#"import { List, Text, View } from "nsh";
function App() {
  return (
    <List each={items}>
      {(item) => {
        const title = item().title;
        return <Text>{title}</Text>;
      }}
    </List>
  );
}
"#;
        let warnings = found(source);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].line, 6);
        assert_eq!(warnings[0].column, 15);
        assert_eq!(warnings[0].binding, "title");
        assert_eq!(warnings[0].param, "item");
        assert_eq!(warnings[0].example, "item().title");
        assert_eq!(
            warnings[0].message(),
            "`title` reads `item()` once when the `List` cell is created and does not update \
             when the cell is recycled; read `item()` where it is used instead, for example \
             `<Text>{item().title}</Text>`"
        );
    }

    #[test]
    fn warns_on_whole_item_destructured_item_index_alias_and_props() {
        let source = r#"import { List as VirtualList, Text, View } from "nsh";
function App() {
  return (
    <View>
      <VirtualList each={items}>
        {(item) => {
          const row = item();
          return <Text>{row.title}</Text>;
        }}
      </VirtualList>
      <VirtualList each={items}>
        {(item) => {
          const { title, subtitle } = item();
          return <View><Text>{title}</Text><Text>{subtitle}</Text></View>;
        }}
      </VirtualList>
      <VirtualList each={items}>
        {(item, index) => {
          const i = index();
          return <Text>{`${i + 1}: ${item().title}`}</Text>;
        }}
      </VirtualList>
      <VirtualList each={items}>
        {function (post) {
          const row = post();
          const label = row.name;
          return <View style={{ opacity: 1 }}><Text>{label}</Text></View>;
        }}
      </VirtualList>
      <VirtualList each={items}>
        {(item) => {
          const color = item().color;
          return <View style={{ backgroundColor: color }} />;
        }}
      </VirtualList>
      <VirtualList each={items}>
        {(item) => {
          const title = item().title;
          const node = <Text>{title}</Text>;
          return <View>{node}</View>;
        }}
      </VirtualList>
    </View>
  );
}
"#;
        let warnings = found(source);
        let summary: Vec<(usize, &str, &str, &str)> = warnings
            .iter()
            .map(|w| {
                (
                    w.line,
                    w.binding.as_str(),
                    w.param.as_str(),
                    w.example.as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (7, "row", "item", "item().title"),
                (13, "title", "item", "item().title"),
                (19, "i", "index", "index()"),
                (25, "row", "post", "post().name"),
                (32, "color", "item", "item().color"),
                (38, "title", "item", "item().title"),
            ]
        );
    }

    #[test]
    fn warns_on_namespace_import_and_optional_or_typed_reads() {
        let source = r#"import * as nsh from "nsh";
function App() {
  return (
    <nsh.List each={items}>
      {/* cell comment should not hide the inline cell function */}
      {(item) => {
        const row = item() as { title: string };
        return <nsh.Text>{row.title}</nsh.Text>;
      }}
    </nsh.List>
  );
}
"#;
        let warnings = found(source);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].binding, "row");
        assert_eq!(warnings[0].example, "item().title");
    }

    #[test]
    fn warns_on_optional_chaining_renamed_destructure_method_call_and_nested_list() {
        let source = r#"import { List, Text, View } from "nsh";
function App() {
  return (
    <List each={groups}>
      {(group) => (
        <View>
          <Text>{group().name}</Text>
          <List each={group().items}>
            {(item) => {
              const title = item()?.title;
              const { label: heading } = item();
              const formatted = item().toString();
              const { a } = format(item());
              return <Text>{title} {heading} {formatted} {a}</Text>;
            }}
          </List>
        </View>
      )}
    </List>
  );
}
"#;
        let warnings = found(source);
        let summary: Vec<(&str, &str, &str)> = warnings
            .iter()
            .map(|w| (w.binding.as_str(), w.param.as_str(), w.example.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("title", "item", "item().title"),
                ("heading", "item", "item().label"),
                ("formatted", "item", "item()"),
                ("a", "item", "item()"),
            ]
        );
    }

    #[test]
    fn stays_quiet_for_direct_jsx_event_handlers_derived_functions_and_untracked() {
        for source in [
            // Direct read in JSX expression-bodied and block-bodied cells.
            r#"import { List, Text } from "nsh";
const A = () => <List each={items}>{(item, index) => <Text>{index()}: {item().title}</Text>}</List>;"#,
            r#"import { List, Text } from "nsh";
const A = () => <List each={items}>{(item) => { return <Text>{item().title}</Text>; }}</List>;"#,
            // Event handler reads.
            r#"import { List, Text, View } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      const onPress = () => handle(item());
      return <View onPress={onPress}><Text>{item().title}</Text></View>;
    }}
  </List>
);"#,
            r#"import { List, Text, View } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => (
      <View onPress={() => { const x = item(); handle(x); }}>
        <Text>{item().title}</Text>
      </View>
    )}
  </List>
);"#,
            // Derived function (stays reactive when called in JSX).
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items}>
    {(item, index) => {
      const title = () => item().title;
      const label = function () { return `${index()}: ${item().title}`; };
      return <Text>{title()} {label()}</Text>;
    }}
  </List>
);"#,
            // Explicit untracked reads.
            r#"import { List, Text, untracked } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      const a = untracked(() => item().title);
      const b = untracked(item);
      return <Text>{a} {b.title}</Text>;
    }}
  </List>
);"#,
            // Nested callbacks: effect, computed, linkedSignal, cleanup, inner helpers.
            r#"import { List, Text, computed, effect, linkedSignal, cleanup, signal } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      effect(() => { const x = item(); log(x); });
      const title = computed(() => { const x = item(); return x.title; });
      const draft = linkedSignal(() => item().title);
      const local = signal(item().title);
      cleanup(() => { const x = item(); dispose(x); });
      function helper() { const x = item(); return x.title; }
      return <Text>{title()} {draft()} {local()} {helper()}</Text>;
    }}
  </List>
);"#,
            // Local JSX element reading item() directly compiles reactively.
            r#"import { List, Text, View } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      const badge = <Text>{item().title}</Text>;
      return <View>{badge}</View>;
    }}
  </List>
);"#,
        ] {
            assert_eq!(found(source), [], "{source}");
        }
    }

    #[test]
    fn stays_quiet_for_if_each_unknown_origin_unused_shadowed_and_non_nsh_list() {
        for source in [
            // `If` and `Each` are not recycled `List` cells.
            r#"import { List, Text } from "nsh";
const A = () => (
  <If when={user()}>
    {(u) => {
      const name = u().name;
      return <Text>{name}</Text>;
    }}
  </If>
);"#,
            r#"import { List, Text } from "nsh";
const A = () => (
  <Each of={items()}>
    {(item) => {
      const title = item().title;
      return <Text>{title}</Text>;
    }}
  </Each>
);"#,
            // Unknown-origin zero-arg calls (not the List cell's own parameter).
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      const cur = currentItem();
      const now = Date.now();
      return <Text>{cur.title} {now} {item().title}</Text>;
    }}
  </List>
);"#,
            // Snapshot read into local constant but never displayed in JSX.
            r#"import { List, Text, View } from "nsh";
const A = () => (
  <List each={items}>
    {(item, index) => {
      const first = item();
      const start = index();
      console.log(first.id, start);
      return <View onPress={() => select(first.id)}><Text>{item().title}</Text></View>;
    }}
  </List>
);"#,
            // Non-"nsh" List or type-only import or locally shadowed List.
            r#"import { List } from "./custom-list";
import { Text } from "nsh";
const A = () => <List each={items}>{(item) => { const x = item(); return <Text>{x.title}</Text>; }}</List>;"#,
            r#"import type { List } from "nsh";
import { Text } from "nsh";
declare const List: any;
const A = () => <List each={items}>{(item) => { const x = item(); return <Text>{x.title}</Text>; }}</List>;"#,
            r#"import { List, Text } from "nsh";
function App() {
  const List = CustomList;
  return <List each={items}>{(item) => { const x = item(); return <Text>{x.title}</Text>; }}</List>;
}"#,
            // Explicit children prop override or non-inline / non-function child.
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items} children={renderRow}>
    {(item) => { const title = item().title; return <Text>{title}</Text>; }}
  </List>
);"#,
            r#"import { List } from "nsh";
const A = () => <List each={items}>{renderRow}</List>;"#,
            // Defaulted, rest, destructured, async, or reassigned parameters.
            r#"import { List, Text } from "nsh";
const A = () => <List each={items}>{(item = fallback) => { const x = item(); return <Text>{x.title}</Text>; }}</List>;"#,
            r#"import { List, Text } from "nsh";
const A = () => <List each={items}>{({ item }) => { const x = item(); return <Text>{x.title}</Text>; }}</List>;"#,
            r#"import { List, Text } from "nsh";
const A = () => <List each={items}>{(...args) => { const x = args[0](); return <Text>{x.title}</Text>; }}</List>;"#,
            r#"import { List, Text } from "nsh";
const A = () => <List each={items}>{async (item) => { const x = item(); return <Text>{x.title}</Text>; }}</List>;"#,
            r#"import { List, Text } from "nsh";
const A = () => <List each={items}>{function* (item) { const x = item(); return <Text>{x.title}</Text>; }}</List>;"#,
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      item = other;
      const x = item();
      return <Text>{x.title}</Text>;
    }}
  </List>
);"#,
            // Reassigned local `let` variable.
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      let title = item().title;
      title = "fixed";
      return <Text>{title}</Text>;
    }}
  </List>
);"#,
            // Pure TypeScript type-position reference (`typeof t`) is not displayed.
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      const t = item().title;
      return <Text>{item().title as typeof t}</Text>;
    }}
  </List>
);"#,
            // JSX spread of an object literal containing only event handlers / non-display props.
            r#"import { List, View } from "nsh";
const A = () => (
  <List each={items}>
    {(item) => {
      const onPress = item().onPress;
      return <View {...{ onPress }} />;
    }}
  </List>
);"#,
        ] {
            assert_eq!(found(source), [], "{source}");
        }
    }

    #[test]
    fn warns_when_parameter_is_named_signal_and_uses_displayed_field_for_hint() {
        let source = r#"import { List, Text } from "nsh";
function App() {
  return (
    <List each={items}>
      {(signal) => {
        const row = signal();
        return <Text>{row.title}</Text>;
      }}
    </List>
  );
}
"#;
        let warnings = found(source);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].binding, "row");
        assert_eq!(warnings[0].param, "signal");
        assert_eq!(warnings[0].example, "signal().title");

        let mixed = r#"import { List, Text } from "nsh";
function App() {
  return (
    <List each={items}>
      {(item) => {
        const row = item();
        const id = row.id;
        return <Text onPress={() => select(id)}>{row.title}</Text>;
      }}
    </List>
  );
}
"#;
        let warnings = found(mixed);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].binding, "row");
        assert_eq!(warnings[0].example, "item().title");
        assert!(
            warnings[0]
                .message()
                .contains("<Text>{item().title}</Text>"),
            "{}",
            warnings[0].message()
        );
    }
}
