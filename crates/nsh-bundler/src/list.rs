//! A build-time check of inline `List` cell functions that read their own
//! `item()` or `index()` into a local variable and either display it in JSX or
//! use it to choose a return branch: a `List` cell function runs once per cell
//! and the cell is reused for other rows as the user scrolls, so a snapshot
//! read when the cell is created stays stuck on the first row it showed.
//! Reported as a warning, with the reactive form to read inside JSX instead.

use std::collections::HashSet;

use oxc::{
    ast::ast::{
        ArrowFunctionBody, ArrowFunctionExpression, AssignmentExpression, AssignmentOperator,
        AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetProperty, BindingPattern,
        CallExpression, ChainElement, Class, ConditionalExpression, Expression, ForStatementInit,
        FormalParameters, Function, FunctionBody, IdentifierReference, ImportDeclarationSpecifier,
        JSXAttributeItem, JSXAttributeName, JSXChild, JSXElement, JSXElementName, JSXExpression,
        JSXFragment, JSXMemberExpressionObject, JSXSpreadAttribute, LogicalExpression,
        ObjectPropertyKind, Program, PropertyKey, ReturnStatement, Statement,
        StaticMemberExpression, SwitchStatement, TSType, VariableDeclaration,
        VariableDeclarationKind,
    },
    ast_visit::{Visit, walk},
    semantic::Scoping,
    span::Span,
    syntax::{scope::ScopeFlags, symbol::SymbolId},
};

/// How a snapshotted local variable affects the cell's rendered output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotUse {
    /// Displayed directly in returned JSX (children or display props).
    Display,
    /// Used in a condition/branch that chooses what the cell returns.
    ReturnBranch,
}

/// A local variable in an inline `List` cell that snapshots `item()` or
/// `index()` and affects the returned JSX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListCellSnapshot {
    /// 1-based line and column of the local declaration or snapshot assignment.
    pub(crate) line: usize,
    pub(crate) column: usize,
    /// The local variable's name as written.
    pub(crate) binding: String,
    /// The cell parameter's name (`item`, `index`, ...).
    pub(crate) param: String,
    /// The reactive expression to read in JSX (e.g. `item().title` or `index()`).
    pub(crate) example: String,
    /// Whether the snapshot is displayed in JSX or chooses a return branch.
    pub(crate) use_kind: SnapshotUse,
}

impl ListCellSnapshot {
    /// What the warning says.
    pub(crate) fn message(&self) -> String {
        match self.use_kind {
            SnapshotUse::Display => format!(
                "`{}` reads `{}()` once when the `List` cell is created and does not update when \
                 the cell is recycled; read `{}()` where it is used instead, for example \
                 `<Text>{{{}}}</Text>`",
                self.binding, self.param, self.param, self.example
            ),
            SnapshotUse::ReturnBranch => format!(
                "`{}` reads `{}()` once when the `List` cell is created and does not update when \
                 the cell is recycled; branch inside JSX with `{}()` instead, for example \
                 `<If when={{{}}}>`",
                self.binding, self.param, self.param, self.example
            ),
        }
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

        let local_vars = collect_cell_local_vars(body);
        if local_vars.is_empty() {
            return;
        }

        let mut analyzer = CellAnalyzer {
            scoping: self.scoping,
            cell_params: &cell_params,
            local_vars,
            roots: Vec::new(),
            branch_conditions: Vec::new(),
            return_branch_hits: Vec::new(),
            break_states: Vec::new(),
            cell_returned_jsx: false,
        };
        let mut state = FlowState::default();
        for statement in &body.statements {
            analyzer.visit_statement(statement, &mut state);
        }

        if analyzer.cell_returned_jsx {
            for hit in analyzer.return_branch_hits {
                apply_hit(&mut analyzer.roots, hit);
            }
        }

        for root in analyzer.roots {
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
                use_kind: display.use_kind,
            });
        }
    }
}

/// Collects every cell-local variable symbol declared by `const`, `let`, or
/// `var` inside `body`, without entering nested functions, classes, JSX, or TS
/// types.
fn collect_cell_local_vars(body: &FunctionBody<'_>) -> HashSet<SymbolId> {
    struct LocalVarCollector {
        vars: HashSet<SymbolId>,
    }

    impl<'a> Visit<'a> for LocalVarCollector {
        fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
            if matches!(
                decl.kind,
                VariableDeclarationKind::Const
                    | VariableDeclarationKind::Let
                    | VariableDeclarationKind::Var
            ) {
                let mut pattern_bindings = Vec::new();
                for declarator in &decl.declarations {
                    pattern_bindings.clear();
                    collect_pattern_bindings(&declarator.id, false, &mut pattern_bindings);
                    for (sym, _, _) in &pattern_bindings {
                        self.vars.insert(*sym);
                    }
                }
            }
            walk::walk_variable_declaration(self, decl);
        }

        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
        fn visit_ts_type(&mut self, _: &TSType<'a>) {}
        fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {}
        fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {}
    }

    let mut collector = LocalVarCollector {
        vars: HashSet::new(),
    };
    for statement in &body.statements {
        collector.visit_statement(statement);
    }
    collector.vars
}

/// Flow-sensitive single-pass analyzer for a single inline `List` cell body.
struct CellAnalyzer<'a, 'b> {
    scoping: &'b Scoping,
    cell_params: &'b [CellParam<'a>],
    local_vars: HashSet<SymbolId>,
    roots: Vec<RootSnapshot<'a>>,
    /// Active snapshot condition hits for enclosing `if` / `switch` / loop
    /// branches.
    branch_conditions: Vec<Vec<PendingHit<'a>>>,
    /// Branch condition hits active at `return` statements; flushed onto
    /// `roots` only when the cell actually returns JSX.
    return_branch_hits: Vec<PendingHit<'a>>,
    /// Path states recorded at `break` statements for each enclosing loop or
    /// `switch`.
    break_states: Vec<Vec<FlowState<'a>>>,
    cell_returned_jsx: bool,
}

impl<'a> CellAnalyzer<'a, '_> {
    fn active_branch_hits(&self) -> Vec<PendingHit<'a>> {
        let mut out = Vec::new();
        for frame in &self.branch_conditions {
            for &hit in frame {
                push_pending_hit(&mut out, hit);
            }
        }
        out
    }

    fn visit_statement(&mut self, stmt: &'a Statement<'a>, state: &mut FlowState<'a>) {
        if state.exit != FlowExit::Normal {
            return;
        }
        match stmt {
            Statement::BlockStatement(block) => {
                for s in &block.body {
                    self.visit_statement(s, state);
                }
            }
            Statement::VariableDeclaration(decl) => {
                self.handle_variable_declaration(decl, state);
            }
            Statement::ExpressionStatement(expr_stmt) => {
                self.eval_expr_effects(&expr_stmt.expression, state);
            }
            Statement::ReturnStatement(ret) => {
                self.handle_return(ret, state);
            }
            Statement::IfStatement(if_stmt) => {
                self.eval_expr_effects(&if_stmt.test, state);
                let cond_hits = self.condition_hits(&if_stmt.test, &state.bindings);
                self.branch_conditions.push(cond_hits);

                let mut then_state = state.clone();
                self.visit_statement(&if_stmt.consequent, &mut then_state);

                let mut else_state = state.clone();
                if let Some(alt) = &if_stmt.alternate {
                    self.visit_statement(alt, &mut else_state);
                }

                self.branch_conditions.pop();
                *state = FlowState::join(then_state, else_state);
            }
            Statement::SwitchStatement(sw) => {
                self.handle_switch(sw, state);
            }
            Statement::LabeledStatement(labeled) => {
                self.visit_statement(&labeled.body, state);
            }
            Statement::TryStatement(t) => {
                let pre_try = state.clone();
                let mut try_state = state.clone();
                for s in &t.block.body {
                    self.visit_statement(s, &mut try_state);
                }
                if let Some(handler) = &t.handler {
                    let mut catch_state = FlowState::join_as_normal(pre_try, try_state.clone());
                    for s in &handler.body.body {
                        self.visit_statement(s, &mut catch_state);
                    }
                    *state = FlowState::join(try_state, catch_state);
                } else {
                    *state = try_state;
                }
                if let Some(finalizer) = &t.finalizer {
                    let prev_exit = state.exit;
                    state.exit = FlowExit::Normal;
                    for s in &finalizer.body {
                        self.visit_statement(s, state);
                    }
                    if state.exit == FlowExit::Normal && prev_exit != FlowExit::Normal {
                        state.exit = prev_exit;
                    }
                }
            }
            Statement::ForStatement(f) => {
                if let Some(init) = &f.init {
                    match init {
                        ForStatementInit::VariableDeclaration(decl) => {
                            self.handle_variable_declaration(decl, state);
                        }
                        _ => {
                            if let Some(expr) = init.as_expression() {
                                self.eval_expr_effects(expr, state);
                            }
                        }
                    }
                }
                let cond_hits = if let Some(test) = &f.test {
                    self.eval_expr_effects(test, state);
                    self.condition_hits(test, &state.bindings)
                } else {
                    Vec::new()
                };
                let pre_loop = state.clone();
                self.branch_conditions.push(cond_hits);
                self.break_states.push(Vec::new());

                let mut body_state = state.clone();
                self.visit_statement(&f.body, &mut body_state);
                if body_state.exit == FlowExit::Normal
                    && let Some(update) = &f.update
                {
                    self.eval_expr_effects(update, &mut body_state);
                }

                let breaks = self.break_states.pop().unwrap_or_default();
                self.branch_conditions.pop();
                *state = merge_loop_states(pre_loop, body_state, breaks);
            }
            Statement::WhileStatement(w) => {
                self.eval_expr_effects(&w.test, state);
                let cond_hits = self.condition_hits(&w.test, &state.bindings);
                let pre_loop = state.clone();
                self.branch_conditions.push(cond_hits);
                self.break_states.push(Vec::new());

                let mut body_state = state.clone();
                self.visit_statement(&w.body, &mut body_state);

                let breaks = self.break_states.pop().unwrap_or_default();
                self.branch_conditions.pop();
                *state = merge_loop_states(pre_loop, body_state, breaks);
            }
            Statement::DoWhileStatement(dw) => {
                self.break_states.push(Vec::new());
                self.visit_statement(&dw.body, state);
                let breaks = self.break_states.pop().unwrap_or_default();
                if state.exit == FlowExit::BreakOrContinue {
                    state.exit = FlowExit::Normal;
                }
                for b in breaks {
                    *state = FlowState::join(std::mem::take(state), b);
                }
                if state.exit == FlowExit::Normal {
                    self.eval_expr_effects(&dw.test, state);
                }
            }
            Statement::ForInStatement(fi) => {
                self.eval_expr_effects(&fi.right, state);
                let cond_hits = self.condition_hits(&fi.right, &state.bindings);
                let pre_loop = state.clone();
                self.branch_conditions.push(cond_hits);
                self.break_states.push(Vec::new());

                let mut body_state = state.clone();
                self.visit_statement(&fi.body, &mut body_state);

                let breaks = self.break_states.pop().unwrap_or_default();
                self.branch_conditions.pop();
                *state = merge_loop_states(pre_loop, body_state, breaks);
            }
            Statement::ForOfStatement(fo) => {
                self.eval_expr_effects(&fo.right, state);
                let cond_hits = self.condition_hits(&fo.right, &state.bindings);
                let pre_loop = state.clone();
                self.branch_conditions.push(cond_hits);
                self.break_states.push(Vec::new());

                let mut body_state = state.clone();
                self.visit_statement(&fo.body, &mut body_state);

                let breaks = self.break_states.pop().unwrap_or_default();
                self.branch_conditions.pop();
                *state = merge_loop_states(pre_loop, body_state, breaks);
            }
            Statement::ThrowStatement(t) => {
                self.eval_expr_effects(&t.argument, state);
                state.exit = FlowExit::ReturnOrThrow;
            }
            Statement::BreakStatement(_) => {
                if let Some(frame) = self.break_states.last_mut() {
                    let mut snapped = state.clone();
                    snapped.exit = FlowExit::Normal;
                    frame.push(snapped);
                }
                state.exit = FlowExit::BreakOrContinue;
            }
            Statement::ContinueStatement(_) => {
                state.exit = FlowExit::BreakOrContinue;
            }
            _ => {}
        }
    }

    fn handle_switch(&mut self, sw: &'a SwitchStatement<'a>, state: &mut FlowState<'a>) {
        self.eval_expr_effects(&sw.discriminant, state);
        let disc_hits = self.condition_hits(&sw.discriminant, &state.bindings);
        self.branch_conditions.push(disc_hits);
        self.break_states.push(Vec::new());

        let entry_state = state.clone();
        let mut has_default = false;
        let mut fallthrough: Option<FlowState<'a>> = None;

        for case in &sw.cases {
            if case.test.is_none() {
                has_default = true;
            }
            let mut case_state = match fallthrough.take() {
                Some(prev) => FlowState::join(entry_state.clone(), prev),
                None => entry_state.clone(),
            };
            let pushed_case_hits = if let Some(test) = &case.test {
                self.eval_expr_effects(test, &mut case_state);
                let hits = self.condition_hits(test, &case_state.bindings);
                self.branch_conditions.push(hits);
                true
            } else {
                false
            };

            for stmt in &case.consequent {
                self.visit_statement(stmt, &mut case_state);
            }

            if pushed_case_hits {
                self.branch_conditions.pop();
            }

            if case_state.exit == FlowExit::Normal {
                fallthrough = Some(case_state);
            }
        }

        let mut exit_states = self.break_states.pop().unwrap_or_default();
        self.branch_conditions.pop();

        if let Some(ft) = fallthrough {
            exit_states.push(ft);
        }
        if !has_default {
            exit_states.push(entry_state);
        }

        if let Some(mut merged) = exit_states.into_iter().reduce(FlowState::join) {
            merged.exit = FlowExit::Normal;
            *state = merged;
        } else {
            state.exit = FlowExit::ReturnOrThrow;
        }
    }

    fn handle_return(&mut self, ret: &'a ReturnStatement<'a>, state: &mut FlowState<'a>) {
        if let Some(arg) = &ret.argument {
            self.eval_expr_effects(arg, state);
            let mut finder = ReturnedJsxFinder {
                scoping: self.scoping,
                bindings: &state.bindings,
                jsx_vars: &state.jsx_vars,
                hits: Vec::new(),
                found_jsx: false,
            };
            finder.visit_expression(arg);
            if finder.found_jsx {
                self.cell_returned_jsx = true;
            }
            for hit in finder.hits {
                apply_hit(&mut self.roots, hit);
            }
        }
        for hit in self.active_branch_hits() {
            push_pending_hit(&mut self.return_branch_hits, hit);
        }
        state.exit = FlowExit::ReturnOrThrow;
    }

    fn handle_variable_declaration(
        &mut self,
        decl: &'a VariableDeclaration<'a>,
        state: &mut FlowState<'a>,
    ) {
        if !matches!(
            decl.kind,
            VariableDeclarationKind::Const
                | VariableDeclarationKind::Let
                | VariableDeclarationKind::Var
        ) {
            return;
        }
        for declarator in &decl.declarations {
            let Some(init) = &declarator.init else {
                continue;
            };
            self.eval_expr_effects(init, state);

            // Track local variables holding JSX elements/fragments (e.g.
            // `const label = <Text>{title}</Text>; return <View>{label}</View>;`)
            // so returned references to them are checked too.
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && let Some(sym) = id.symbol_id.get()
                && expr_contains_returned_jsx(init, &state.jsx_vars, self.scoping)
            {
                let hits = self.collect_jsx_var_hits(init, state);
                state.clear_binding(sym);
                state.set_jsx_var(sym, hits);
                continue;
            }

            let mut pattern_bindings = Vec::new();
            let (is_direct_param_call, direct_param, chained_roots) = {
                let mut read_finder = EagerReadFinder {
                    scoping: self.scoping,
                    cell_params: self.cell_params,
                    bindings: &state.bindings,
                    direct_param: None,
                    chained_roots: Vec::new(),
                };
                let is_direct_param_call = read_finder.param_of_expr(init).is_some();
                read_finder.visit_expression(init);
                (
                    is_direct_param_call,
                    read_finder.direct_param,
                    read_finder.chained_roots,
                )
            };

            collect_pattern_bindings(&declarator.id, is_direct_param_call, &mut pattern_bindings);
            if let Some(hit) = direct_param {
                let single_binding = match &declarator.id {
                    BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
                    _ => None,
                };
                let root_idx = self.roots.len();
                self.roots.push(RootSnapshot {
                    span: declarator.span,
                    param: hit.param,
                    single_binding,
                    prop_hint: hit.prop,
                    displayed: None,
                });
                for (sym, name, prop_hint) in pattern_bindings {
                    state.clear_jsx_var(sym);
                    state.set_binding(SnapshotBinding {
                        symbol: sym,
                        root_binding: name,
                        root_idx,
                        prop_hint,
                    });
                }
            } else if !chained_roots.is_empty() {
                for (sym, _, prop_hint) in pattern_bindings {
                    state.clear_jsx_var(sym);
                    state.clear_binding(sym);
                    for hit in &chained_roots {
                        state.add_binding(SnapshotBinding {
                            symbol: sym,
                            root_binding: hit.root_binding,
                            root_idx: hit.root_idx,
                            prop_hint: prop_hint.or(hit.prop),
                        });
                    }
                }
            } else {
                for (sym, _, _) in pattern_bindings {
                    state.clear_jsx_var(sym);
                    state.clear_binding(sym);
                }
            }
        }
    }

    /// Evaluates assignments and conditional/logical side effects inside `expr`
    /// without entering nested functions, classes, JSX, TS types, or reactive
    /// helpers.
    fn eval_expr_effects(&mut self, expr: &Expression<'a>, state: &mut FlowState<'a>) {
        struct ExprEffectWalker<'a, 'b, 'c> {
            analyzer: &'c mut CellAnalyzer<'a, 'b>,
            state: &'c mut FlowState<'a>,
        }

        impl<'a> Visit<'a> for ExprEffectWalker<'a, '_, '_> {
            fn visit_assignment_expression(&mut self, assign: &AssignmentExpression<'a>) {
                self.analyzer.handle_assignment(assign, self.state);
            }

            fn visit_conditional_expression(&mut self, cond: &ConditionalExpression<'a>) {
                self.visit_expression(&cond.test);
                let cond_hits = self
                    .analyzer
                    .condition_hits(&cond.test, &self.state.bindings);
                self.analyzer.branch_conditions.push(cond_hits);
                let mut then_state = self.state.clone();
                self.analyzer
                    .eval_expr_effects(&cond.consequent, &mut then_state);
                let mut else_state = self.state.clone();
                self.analyzer
                    .eval_expr_effects(&cond.alternate, &mut else_state);
                self.analyzer.branch_conditions.pop();
                *self.state = FlowState::join(then_state, else_state);
            }

            fn visit_logical_expression(&mut self, logical: &LogicalExpression<'a>) {
                self.visit_expression(&logical.left);
                let cond_hits = self
                    .analyzer
                    .condition_hits(&logical.left, &self.state.bindings);
                self.analyzer.branch_conditions.push(cond_hits);
                let mut rhs_state = self.state.clone();
                self.analyzer
                    .eval_expr_effects(&logical.right, &mut rhs_state);
                self.analyzer.branch_conditions.pop();
                *self.state = FlowState::join(std::mem::take(self.state), rhs_state);
            }

            fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
                if is_reactive_or_untracked_call(call) {
                    return;
                }
                walk::walk_call_expression(self, call);
            }

            fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
            fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
            fn visit_class(&mut self, _: &Class<'a>) {}
            fn visit_ts_type(&mut self, _: &TSType<'a>) {}
            fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {}
            fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {}
        }

        let mut walker = ExprEffectWalker {
            analyzer: self,
            state,
        };
        walker.visit_expression(expr);
    }

    fn handle_assignment(&mut self, assign: &AssignmentExpression<'a>, state: &mut FlowState<'a>) {
        self.eval_expr_effects(&assign.right, state);

        let is_plain_assign = assign.operator == AssignmentOperator::Assign;

        // Track local variables assigned JSX values (e.g.
        // `let node; if (active) node = <Text>ON</Text>; return node;`).
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &assign.left
            && let Some(sym) = resolved_value_symbol(self.scoping, id)
            && self.local_vars.contains(&sym)
            && expr_contains_returned_jsx(&assign.right, &state.jsx_vars, self.scoping)
        {
            let hits = self.collect_jsx_var_hits(&assign.right, state);
            if is_plain_assign {
                state.clear_binding(sym);
                state.set_jsx_var(sym, hits);
            } else {
                state.merge_jsx_var(sym, hits);
            }
            return;
        }

        let (is_direct_param_call, direct_param, chained_roots) = {
            let mut read_finder = EagerReadFinder {
                scoping: self.scoping,
                cell_params: self.cell_params,
                bindings: &state.bindings,
                direct_param: None,
                chained_roots: Vec::new(),
            };
            let is_direct_param_call = read_finder.param_of_expr(&assign.right).is_some();
            read_finder.visit_expression(&assign.right);
            (
                is_direct_param_call,
                read_finder.direct_param,
                read_finder.chained_roots,
            )
        };

        let mut target_bindings = Vec::new();
        collect_assignment_target_bindings(
            &assign.left,
            self.scoping,
            &self.local_vars,
            is_direct_param_call,
            &mut target_bindings,
        );
        if target_bindings.is_empty() {
            return;
        }

        if let Some(hit) = direct_param {
            let single_binding = match &assign.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.name.as_str()),
                _ => None,
            };
            let root_idx = self.roots.len();
            self.roots.push(RootSnapshot {
                span: assign.span,
                param: hit.param,
                single_binding,
                prop_hint: hit.prop,
                displayed: None,
            });
            for (sym, name, prop_hint) in target_bindings {
                let binding = SnapshotBinding {
                    symbol: sym,
                    root_binding: name,
                    root_idx,
                    prop_hint,
                };
                if is_plain_assign {
                    state.clear_jsx_var(sym);
                    state.set_binding(binding);
                } else {
                    state.add_binding(binding);
                }
            }
        } else if !chained_roots.is_empty() {
            for (sym, _, prop_hint) in target_bindings {
                if is_plain_assign {
                    state.clear_jsx_var(sym);
                    state.clear_binding(sym);
                }
                for hit in &chained_roots {
                    state.add_binding(SnapshotBinding {
                        symbol: sym,
                        root_binding: hit.root_binding,
                        root_idx: hit.root_idx,
                        prop_hint: prop_hint.or(hit.prop),
                    });
                }
            }
        } else {
            // Assigning a non-snapshot value inside a snapshot-guarded branch
            // (e.g. `let label = "ON"; if (!active) label = "OFF";`) still
            // freezes the variable to the first item's branch; outside any
            // snapshot-guarded branch, a plain `=` unconditionally overwrites
            // any previous snapshot binding.
            let branch_hits = self.active_branch_hits();
            if !branch_hits.is_empty() {
                for (sym, _, _) in target_bindings {
                    if is_plain_assign {
                        state.clear_jsx_var(sym);
                        state.clear_binding(sym);
                    }
                    for hit in &branch_hits {
                        state.add_binding(SnapshotBinding {
                            symbol: sym,
                            root_binding: hit.binding,
                            root_idx: hit.root_idx,
                            prop_hint: hit.prop_hint,
                        });
                    }
                }
            } else if is_plain_assign {
                for (sym, _, _) in target_bindings {
                    state.clear_jsx_var(sym);
                    state.clear_binding(sym);
                }
            }
        }
    }

    fn collect_jsx_var_hits(
        &self,
        expr: &Expression<'a>,
        state: &FlowState<'a>,
    ) -> Vec<PendingHit<'a>> {
        let mut finder = ReturnedJsxFinder {
            scoping: self.scoping,
            bindings: &state.bindings,
            jsx_vars: &state.jsx_vars,
            hits: Vec::new(),
            found_jsx: false,
        };
        finder.visit_expression(expr);
        for hit in self.active_branch_hits() {
            push_pending_hit(&mut finder.hits, hit);
        }
        finder.hits
    }

    fn condition_hits(
        &self,
        expr: &Expression<'a>,
        bindings: &[SnapshotBinding<'a>],
    ) -> Vec<PendingHit<'a>> {
        let mut collector = SnapshotReadCollector {
            scoping: self.scoping,
            bindings,
            use_kind: SnapshotUse::ReturnBranch,
            hits: Vec::new(),
        };
        collector.visit_expression(expr);
        collector.hits
    }
}

fn merge_loop_states<'a>(
    pre_loop: FlowState<'a>,
    mut body_state: FlowState<'a>,
    breaks: Vec<FlowState<'a>>,
) -> FlowState<'a> {
    if body_state.exit == FlowExit::BreakOrContinue {
        body_state.exit = FlowExit::Normal;
    }
    let mut merged = FlowState::join(pre_loop, body_state);
    for b in breaks {
        merged = FlowState::join(merged, b);
    }
    merged.exit = FlowExit::Normal;
    merged
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum FlowExit {
    #[default]
    Normal,
    BreakOrContinue,
    ReturnOrThrow,
}

#[derive(Clone)]
struct JsxVar<'a> {
    symbol: SymbolId,
    hits: Vec<PendingHit<'a>>,
}

#[derive(Clone, Default)]
struct FlowState<'a> {
    bindings: Vec<SnapshotBinding<'a>>,
    jsx_vars: Vec<JsxVar<'a>>,
    exit: FlowExit,
}

impl<'a> FlowState<'a> {
    fn set_binding(&mut self, binding: SnapshotBinding<'a>) {
        self.clear_binding(binding.symbol);
        self.bindings.push(binding);
    }

    fn add_binding(&mut self, binding: SnapshotBinding<'a>) {
        if let Some(existing) = self
            .bindings
            .iter_mut()
            .find(|b| b.symbol == binding.symbol && b.root_idx == binding.root_idx)
        {
            if existing.prop_hint.is_none() && binding.prop_hint.is_some() {
                existing.prop_hint = binding.prop_hint;
            }
            return;
        }
        self.bindings.push(binding);
    }

    fn clear_binding(&mut self, sym: SymbolId) {
        self.bindings.retain(|b| b.symbol != sym);
    }

    fn set_jsx_var(&mut self, sym: SymbolId, hits: Vec<PendingHit<'a>>) {
        self.clear_jsx_var(sym);
        self.jsx_vars.push(JsxVar { symbol: sym, hits });
    }

    fn merge_jsx_var(&mut self, sym: SymbolId, hits: Vec<PendingHit<'a>>) {
        if let Some(existing) = self.jsx_vars.iter_mut().find(|v| v.symbol == sym) {
            for hit in hits {
                push_pending_hit(&mut existing.hits, hit);
            }
        } else {
            self.jsx_vars.push(JsxVar { symbol: sym, hits });
        }
    }

    fn clear_jsx_var(&mut self, sym: SymbolId) {
        self.jsx_vars.retain(|v| v.symbol != sym);
    }

    fn join(a: Self, b: Self) -> Self {
        match (a.exit, b.exit) {
            (FlowExit::ReturnOrThrow, FlowExit::ReturnOrThrow) => a,
            (FlowExit::ReturnOrThrow, _) => b,
            (_, FlowExit::ReturnOrThrow) => a,
            (FlowExit::BreakOrContinue, FlowExit::BreakOrContinue) => {
                let mut merged = Self::join_as_normal(a, b);
                merged.exit = FlowExit::BreakOrContinue;
                merged
            }
            (FlowExit::BreakOrContinue, FlowExit::Normal) => b,
            (FlowExit::Normal, FlowExit::BreakOrContinue) => a,
            (FlowExit::Normal, FlowExit::Normal) => Self::join_as_normal(a, b),
        }
    }

    fn join_as_normal(mut a: Self, b: Self) -> Self {
        a.exit = FlowExit::Normal;
        for binding in b.bindings {
            a.add_binding(binding);
        }
        for var in b.jsx_vars {
            a.merge_jsx_var(var.symbol, var.hits);
        }
        a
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
        // cannot declare local variables.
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
    /// `Some(name)` for `const name = ...` / `name = ...`; `None` for
    /// destructuring patterns.
    single_binding: Option<&'a str>,
    /// Property accessed directly on `item()` (e.g. `title` in `item().title`).
    prop_hint: Option<&'a str>,
    displayed: Option<DisplayHit<'a>>,
}

struct DisplayHit<'a> {
    binding: &'a str,
    prop_hint: Option<&'a str>,
    use_kind: SnapshotUse,
}

#[derive(Clone, Copy)]
struct PendingHit<'a> {
    root_idx: usize,
    binding: &'a str,
    prop_hint: Option<&'a str>,
    use_kind: SnapshotUse,
}

fn push_pending_hit<'a>(out: &mut Vec<PendingHit<'a>>, hit: PendingHit<'a>) {
    if let Some(existing) = out
        .iter_mut()
        .find(|h| h.root_idx == hit.root_idx && h.use_kind == hit.use_kind)
    {
        if existing.prop_hint.is_none() && hit.prop_hint.is_some() {
            existing.prop_hint = hit.prop_hint;
        }
        return;
    }
    out.push(hit);
}

fn apply_hit<'a>(roots: &mut [RootSnapshot<'a>], hit: PendingHit<'a>) {
    let root = &mut roots[hit.root_idx];
    match &mut root.displayed {
        None => {
            root.displayed = Some(DisplayHit {
                binding: hit.binding,
                prop_hint: hit.prop_hint,
                use_kind: hit.use_kind,
            });
        }
        Some(existing) => {
            // A direct JSX display takes precedence over a branch-only hit so
            // the suggested `<Text>{...}</Text>` matches the displayed field.
            if existing.use_kind == SnapshotUse::ReturnBranch
                && hit.use_kind == SnapshotUse::Display
            {
                existing.use_kind = SnapshotUse::Display;
                existing.binding = hit.binding;
                if hit.prop_hint.is_some() {
                    existing.prop_hint = hit.prop_hint;
                }
            } else if existing.use_kind == hit.use_kind
                && existing.prop_hint.is_none()
                && hit.prop_hint.is_some()
            {
                existing.prop_hint = hit.prop_hint;
            }
        }
    }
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
/// snapshot binding in a variable initializer or assignment RHS, without
/// entering nested functions, JSX expressions, or reactive/untracked helpers.
struct EagerReadFinder<'a, 'b> {
    scoping: &'b Scoping,
    cell_params: &'b [CellParam<'a>],
    bindings: &'b [SnapshotBinding<'a>],
    direct_param: Option<DirectParamHit<'a>>,
    chained_roots: Vec<ChainedHit<'a>>,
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

    fn push_chained(&mut self, hit: ChainedHit<'a>) {
        if let Some(existing) = self
            .chained_roots
            .iter_mut()
            .find(|c| c.root_idx == hit.root_idx)
        {
            if existing.prop.is_none() && hit.prop.is_some() {
                existing.prop = hit.prop;
            }
            return;
        }
        self.chained_roots.push(hit);
    }

    fn record_binding_hits(&mut self, id: &IdentifierReference<'a>, prop: Option<&'a str>) -> bool {
        let Some(sym) = resolved_value_symbol(self.scoping, id) else {
            return false;
        };
        let mut matched = false;
        for binding in self.bindings.iter().filter(|b| b.symbol == sym) {
            matched = true;
            self.push_chained(ChainedHit {
                root_idx: binding.root_idx,
                root_binding: binding.root_binding,
                prop: binding.prop_hint.or(prop),
            });
        }
        matched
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
    fn visit_assignment_expression(&mut self, assign: &AssignmentExpression<'a>) {
        // An assignment inside an initializer (e.g. `const x = (row = item()).name`)
        // was already evaluated by `eval_expr_effects` and bound `row` to its
        // root snapshot; chain from the LHS binding instead of creating a
        // duplicate root for `x`.
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &assign.left
            && self.record_binding_hits(id, None)
        {
            return;
        }
        walk::walk_assignment_expression(self, assign);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if let Some(param) = self.param_of_expr(&member.object) {
            self.direct_param.get_or_insert(DirectParamHit {
                param,
                prop: Some(member.property.name.as_str()),
            });
            return;
        }
        if let Expression::Identifier(id) = member.object.get_inner_expression()
            && self.record_binding_hits(id, Some(member.property.name.as_str()))
        {
            return;
        }
        if let Expression::AssignmentExpression(assign) = member.object.get_inner_expression()
            && let AssignmentTarget::AssignmentTargetIdentifier(id) = &assign.left
            && self.record_binding_hits(id, Some(member.property.name.as_str()))
        {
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
        self.record_binding_hits(id, None);
    }

    // Do not enter nested functions, classes, TS types, or JSX (expressions
    // inside JSX compile to reactive bindings).
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {}
    fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {}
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

/// Collects cell-local variable targets written by an assignment target.
fn collect_assignment_target_bindings<'a>(
    target: &AssignmentTarget<'a>,
    scoping: &Scoping,
    local_vars: &HashSet<SymbolId>,
    direct_item_object: bool,
    out: &mut Vec<(SymbolId, &'a str, Option<&'a str>)>,
) {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(id) => {
            if let Some(sym) = resolved_value_symbol(scoping, id)
                && local_vars.contains(&sym)
            {
                out.push((sym, id.name.as_str(), None));
            }
        }
        AssignmentTarget::ObjectAssignmentTarget(obj) => {
            collect_object_assignment_target(obj, scoping, local_vars, direct_item_object, out);
        }
        AssignmentTarget::ArrayAssignmentTarget(arr) => {
            collect_array_assignment_target(arr, scoping, local_vars, out);
        }
        _ => {}
    }
}

fn collect_object_assignment_target<'a>(
    obj: &oxc::ast::ast::ObjectAssignmentTarget<'a>,
    scoping: &Scoping,
    local_vars: &HashSet<SymbolId>,
    direct_item_object: bool,
    out: &mut Vec<(SymbolId, &'a str, Option<&'a str>)>,
) {
    for prop in &obj.properties {
        match prop {
            AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                if let Some(sym) = resolved_value_symbol(scoping, &p.binding)
                    && local_vars.contains(&sym)
                {
                    let key_name = direct_item_object.then_some(p.binding.name.as_str());
                    out.push((sym, p.binding.name.as_str(), key_name));
                }
            }
            AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                let key_name = if direct_item_object && !p.computed {
                    match &p.name {
                        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                        _ => None,
                    }
                } else {
                    None
                };
                collect_assignment_target_maybe_default(
                    &p.binding, scoping, local_vars, key_name, out,
                );
            }
        }
    }
    if let Some(rest) = &obj.rest {
        collect_assignment_target_bindings(&rest.target, scoping, local_vars, false, out);
    }
}

fn collect_array_assignment_target<'a>(
    arr: &oxc::ast::ast::ArrayAssignmentTarget<'a>,
    scoping: &Scoping,
    local_vars: &HashSet<SymbolId>,
    out: &mut Vec<(SymbolId, &'a str, Option<&'a str>)>,
) {
    for elem in arr.elements.iter().flatten() {
        collect_assignment_target_maybe_default(elem, scoping, local_vars, None, out);
    }
    if let Some(rest) = &arr.rest {
        collect_assignment_target_bindings(&rest.target, scoping, local_vars, false, out);
    }
}

fn collect_assignment_target_maybe_default<'a>(
    target: &AssignmentTargetMaybeDefault<'a>,
    scoping: &Scoping,
    local_vars: &HashSet<SymbolId>,
    key_name: Option<&'a str>,
    out: &mut Vec<(SymbolId, &'a str, Option<&'a str>)>,
) {
    match target {
        AssignmentTargetMaybeDefault::AssignmentTargetIdentifier(id) => {
            if let Some(sym) = resolved_value_symbol(scoping, id)
                && local_vars.contains(&sym)
            {
                out.push((sym, id.name.as_str(), key_name));
            }
        }
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
            if let AssignmentTarget::AssignmentTargetIdentifier(id) = &d.binding {
                if let Some(sym) = resolved_value_symbol(scoping, id)
                    && local_vars.contains(&sym)
                {
                    out.push((sym, id.name.as_str(), key_name));
                }
            } else {
                collect_assignment_target_bindings(&d.binding, scoping, local_vars, false, out);
            }
        }
        AssignmentTargetMaybeDefault::ObjectAssignmentTarget(obj) => {
            collect_object_assignment_target(obj, scoping, local_vars, false, out);
        }
        AssignmentTargetMaybeDefault::ArrayAssignmentTarget(arr) => {
            collect_array_assignment_target(arr, scoping, local_vars, out);
        }
        _ => {}
    }
}

/// Whether `expr` contains a JSX element/fragment or a tracked JSX-holding
/// local variable outside nested functions.
fn expr_contains_returned_jsx(
    expr: &Expression<'_>,
    jsx_vars: &[JsxVar<'_>],
    scoping: &Scoping,
) -> bool {
    struct HasReturnedJsx<'b> {
        jsx_vars: &'b [JsxVar<'b>],
        scoping: &'b Scoping,
        found: bool,
    }
    impl<'a> Visit<'a> for HasReturnedJsx<'_> {
        fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
            self.found = true;
        }
        fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {
            self.found = true;
        }
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            if !self.found
                && let Some(sym) = resolved_value_symbol(self.scoping, id)
                && self.jsx_vars.iter().any(|v| v.symbol == sym)
            {
                self.found = true;
            }
        }
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
        fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    }
    let mut v = HasReturnedJsx {
        jsx_vars,
        scoping,
        found: false,
    };
    v.visit_expression(expr);
    v.found
}

/// Collects snapshot binding reads inside a plain expression (such as an `if`
/// condition, `switch` discriminant, or ternary test), skipping reactive /
/// untracked helpers, direct function calls, nested functions, JSX, and TS
/// types.
struct SnapshotReadCollector<'a, 'b> {
    scoping: &'b Scoping,
    bindings: &'b [SnapshotBinding<'a>],
    use_kind: SnapshotUse,
    hits: Vec<PendingHit<'a>>,
}

impl<'a> SnapshotReadCollector<'a, '_> {
    fn record_binding_reads(&mut self, id: &IdentifierReference<'a>, prop_hint: Option<&'a str>) {
        let Some(sym) = resolved_value_symbol(self.scoping, id) else {
            return;
        };
        for binding in self.bindings.iter().copied().filter(|b| b.symbol == sym) {
            push_pending_hit(
                &mut self.hits,
                PendingHit {
                    root_idx: binding.root_idx,
                    binding: binding.root_binding,
                    prop_hint: binding.prop_hint.or(prop_hint),
                    use_kind: self.use_kind,
                },
            );
        }
    }
}

impl<'a> Visit<'a> for SnapshotReadCollector<'a, '_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if is_reactive_or_untracked_call(call) {
            return;
        }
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
        if let Expression::Identifier(id) = member.object.get_inner_expression() {
            let before = self.hits.len();
            self.record_binding_reads(id, Some(member.property.name.as_str()));
            if self.hits.len() > before
                || resolved_value_symbol(self.scoping, id)
                    .is_some_and(|sym| self.bindings.iter().any(|b| b.symbol == sym))
            {
                return;
            }
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.record_binding_reads(id, None);
    }

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {}
    fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {}
}

/// Locates JSX elements/fragments returned by a `return` expression (including
/// through conditionals, logical short-circuits, or local JSX variables) and
/// records snapshot hits for both displayed values and branch conditions.
struct ReturnedJsxFinder<'a, 'b> {
    scoping: &'b Scoping,
    bindings: &'b [SnapshotBinding<'a>],
    jsx_vars: &'b [JsxVar<'a>],
    hits: Vec<PendingHit<'a>>,
    found_jsx: bool,
}

impl<'a> ReturnedJsxFinder<'a, '_> {
    fn collect_branch_hits(&mut self, expr: &Expression<'a>) {
        let mut collector = SnapshotReadCollector {
            scoping: self.scoping,
            bindings: self.bindings,
            use_kind: SnapshotUse::ReturnBranch,
            hits: Vec::new(),
        };
        collector.visit_expression(expr);
        for hit in collector.hits {
            push_pending_hit(&mut self.hits, hit);
        }
    }
}

impl<'a> Visit<'a> for ReturnedJsxFinder<'a, '_> {
    fn visit_conditional_expression(&mut self, cond: &ConditionalExpression<'a>) {
        if expr_contains_returned_jsx(&cond.consequent, self.jsx_vars, self.scoping)
            || expr_contains_returned_jsx(&cond.alternate, self.jsx_vars, self.scoping)
        {
            self.collect_branch_hits(&cond.test);
        }
        self.visit_expression(&cond.consequent);
        self.visit_expression(&cond.alternate);
    }

    fn visit_logical_expression(&mut self, logical: &LogicalExpression<'a>) {
        if expr_contains_returned_jsx(&logical.right, self.jsx_vars, self.scoping) {
            self.collect_branch_hits(&logical.left);
        }
        self.visit_expression(&logical.left);
        self.visit_expression(&logical.right);
    }

    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        self.found_jsx = true;
        let mut display = DisplayChecker {
            scoping: self.scoping,
            bindings: self.bindings,
            jsx_vars: self.jsx_vars,
            hits: &mut self.hits,
        };
        display.visit_jsx_element(el);
    }

    fn visit_jsx_fragment(&mut self, frag: &JSXFragment<'a>) {
        self.found_jsx = true;
        let mut display = DisplayChecker {
            scoping: self.scoping,
            bindings: self.bindings,
            jsx_vars: self.jsx_vars,
            hits: &mut self.hits,
        };
        display.visit_jsx_fragment(frag);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let Some(sym) = resolved_value_symbol(self.scoping, id) else {
            return;
        };
        if let Some(var) = self.jsx_vars.iter().find(|v| v.symbol == sym) {
            self.found_jsx = true;
            for &hit in &var.hits {
                push_pending_hit(&mut self.hits, hit);
            }
        }
    }

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
}

/// Walks a returned JSX subtree to find snapshot variables displayed in JSX
/// children or display attributes, skipping event handlers (`onX`), `ref`,
/// `key`, TS type positions, and nested functions.
struct DisplayChecker<'a, 'b> {
    scoping: &'b Scoping,
    bindings: &'b [SnapshotBinding<'a>],
    jsx_vars: &'b [JsxVar<'a>],
    hits: &'b mut Vec<PendingHit<'a>>,
}

impl<'a> DisplayChecker<'a, '_> {
    fn mark_binding_reads(
        &mut self,
        id: &IdentifierReference<'a>,
        prop_hint: Option<&'a str>,
    ) -> bool {
        let Some(sym) = resolved_value_symbol(self.scoping, id) else {
            return false;
        };
        let mut matched = false;
        for binding in self.bindings.iter().copied().filter(|b| b.symbol == sym) {
            matched = true;
            push_pending_hit(
                self.hits,
                PendingHit {
                    root_idx: binding.root_idx,
                    binding: binding.root_binding,
                    prop_hint: binding.prop_hint.or(prop_hint),
                    use_kind: SnapshotUse::Display,
                },
            );
        }
        matched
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
            && self.mark_binding_reads(id, Some(member.property.name.as_str()))
        {
            return;
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.mark_binding_reads(id, None) {
            return;
        }
        let Some(sym) = resolved_value_symbol(self.scoping, id) else {
            return;
        };
        if let Some(var) = self.jsx_vars.iter().find(|v| v.symbol == sym) {
            for &hit in &var.hits {
                push_pending_hit(self.hits, hit);
            }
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

    #[test]
    fn warns_when_snapshot_chooses_a_return_branch() {
        let if_early_return = r#"import { List, Text } from "nsh";
function App() {
  return (
    <List each={items()} estimatedItemSize={32}>
      {(item) => {
        const active = item().active;
        if (!active) return <Text>OFF {item().name}</Text>;
        return <Text>ON {item().name}</Text>;
      }}
    </List>
  );
}
"#;
        let warnings = found(if_early_return);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].line, 6);
        assert_eq!(warnings[0].binding, "active");
        assert_eq!(warnings[0].param, "item");
        assert_eq!(warnings[0].example, "item().active");
        assert_eq!(warnings[0].use_kind, SnapshotUse::ReturnBranch);
        assert_eq!(
            warnings[0].message(),
            "`active` reads `item()` once when the `List` cell is created and does not update \
             when the cell is recycled; branch inside JSX with `item()` instead, for example \
             `<If when={item().active}>`"
        );

        let variants = r#"import { List, Text } from "nsh";
function App() {
  return (
    <List each={items()}>
      {(item) => {
        const active = item().active;
        if (!active) return null;
        return <Text>ON {item().name}</Text>;
      }}
    </List>
  );
}
function SwitchAndTernary() {
  return (
    <>
      <List each={items()}>
        {(item) => {
          const kind = item().kind;
          switch (kind) {
            case "header":
              return <Text>H {item().name}</Text>;
            default:
              return <Text>R {item().name}</Text>;
          }
        }}
      </List>
      <List each={items()}>
        {(item) => {
          const active = item().active;
          return active ? <Text>ON {item().name}</Text> : <Text>OFF {item().name}</Text>;
        }}
      </List>
      <List each={items()}>
        {(item) => {
          const active = item().active;
          return active && <Text>ON {item().name}</Text>;
        }}
      </List>
      <List each={items()}>
        {(item) => {
          const active = item().active;
          let node;
          if (active) {
            node = <Text>ON {item().name}</Text>;
          } else {
            node = <Text>OFF {item().name}</Text>;
          }
          return node;
        }}
      </List>
      <List each={items()}>
        {(item) => {
          const active = item().active;
          let label = "ON";
          if (!active) {
            label = "OFF";
          }
          return <Text>{label} {item().name}</Text>;
        }}
      </List>
    </>
  );
}
"#;
        let warnings = found(variants);
        let summary: Vec<(&str, &str, SnapshotUse)> = warnings
            .iter()
            .map(|w| (w.binding.as_str(), w.example.as_str(), w.use_kind))
            .collect();
        assert_eq!(
            summary,
            [
                ("active", "item().active", SnapshotUse::ReturnBranch),
                ("kind", "item().kind", SnapshotUse::ReturnBranch),
                ("active", "item().active", SnapshotUse::ReturnBranch),
                ("active", "item().active", SnapshotUse::ReturnBranch),
                ("active", "item().active", SnapshotUse::ReturnBranch),
                ("active", "item().active", SnapshotUse::Display),
            ]
        );
    }

    #[test]
    fn warns_on_assigned_nested_block_and_var_snapshots() {
        let source = r#"import { List, Text } from "nsh";
function App() {
  return (
    <>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          let row;
          row = item();
          return <Text>{row.name}</Text>;
        }}
      </List>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          if (cond) {
            const row = item();
            return <Text>{row.name}</Text>;
          }
          return null;
        }}
      </List>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          var row = item();
          return <Text>{row.name}</Text>;
        }}
      </List>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          var row;
          row = item();
          return <Text>{row.name}</Text>;
        }}
      </List>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          let name;
          ({ name } = item());
          return <Text>{name}</Text>;
        }}
      </List>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          let label = "prefix: ";
          label += item().name;
          return <Text>{label}</Text>;
        }}
      </List>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          let label = "default";
          if (cond) {
            label = item().name;
          }
          return <Text>{label}</Text>;
        }}
      </List>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          let title = item().title;
          title = title.trim();
          return <Text>{title}</Text>;
        }}
      </List>
      <List each={items()} estimatedItemSize={32}>
        {(item) => {
          try {
            const row = item();
            return <Text>{row.name}</Text>;
          } catch {
            return null;
          }
        }}
      </List>
    </>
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
                (8, "row", "item", "item().name"),
                (15, "row", "item", "item().name"),
                (23, "row", "item", "item().name"),
                (30, "row", "item", "item().name"),
                (37, "name", "item", "item().name"),
                (44, "label", "item", "item().name"),
                (52, "label", "item", "item().name"),
                (59, "title", "item", "item().title"),
                (67, "row", "item", "item().name"),
            ]
        );
    }

    #[test]
    fn stays_quiet_for_non_rendering_early_exits_side_effect_branches_and_overwrites() {
        for source in [
            // Side-effect `if` using a snapshot (no return, does not affect JSX).
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      const first = item();
      if (!first.active) {
        console.log("inactive", first.id);
      }
      return <Text>{item().name}</Text>;
    }}
  </List>
);"#,
            // Non-rendering early exit via `throw` (not choosing a JSX return branch).
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      const first = item();
      if (!first) throw new Error("missing");
      return <Text>{item().name}</Text>;
    }}
  </List>
);"#,
            // Loop early exit (`break`/`continue`) without returning JSX.
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      const first = item();
      for (const id of ids) {
        if (id === first.id) break;
      }
      return <Text>{item().name}</Text>;
    }}
  </List>
);"#,
            // Early return inside an event handler, helper, or effect.
            r#"import { List, Text, View, effect } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      const first = item();
      const onPress = () => {
        const row = item();
        if (!row.active || !first.active) return;
        select(row);
      };
      effect(() => {
        const row = item();
        if (!row.active) return;
        track(row);
      });
      return <View onPress={onPress}><Text>{item().name}</Text></View>;
    }}
  </List>
);"#,
            // Early return in a cell body that does not return any JSX.
            r#"import { List } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      const first = item();
      if (!first.active) return;
      log(first.id);
    }}
  </List>
);"#,
            // Non-rendering `switch` (side effects only, no `return`).
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      const kind = item().kind;
      switch (kind) {
        case "a":
          console.log("a");
          break;
        default:
          break;
      }
      return <Text>{item().name}</Text>;
    }}
  </List>
);"#,
            // Nested block snapshot that is only logged, never displayed or branched for return.
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      if (cond) {
        const row = item();
        console.log(row.id);
      }
      return <Text>{item().name}</Text>;
    }}
  </List>
);"#,
            // Snapshot overwritten on all paths before returning JSX.
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      let title = item().title;
      if (cond) {
        title = "A";
      } else {
        title = "B";
      }
      return <Text>{title}</Text>;
    }}
  </List>
);"#,
            // Assignment after declaration using `untracked` or a derived function.
            r#"import { List, Text, untracked } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      let a;
      a = untracked(() => item().title);
      let b;
      b = () => item().title;
      return <Text>{a} {b()}</Text>;
    }}
  </List>
);"#,
            // Branching reactively with `<If>` inside JSX using `item()` directly.
            r#"import { If, List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      return (
        <If when={item().active} else={<Text>OFF {item().name}</Text>}>
          <Text>ON {item().name}</Text>
        </If>
      );
    }}
  </List>
);"#,
            // Shadowed variable in nested block does not inherit outer snapshot binding.
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      const row = item();
      console.log(row.id);
      {
        const row = fallback;
        return <Text>{row.name}</Text>;
      }
    }}
  </List>
);"#,
            // Non-snapshot condition controlling return branches while a separate snapshot is only logged.
            r#"import { List, Text } from "nsh";
const A = () => (
  <List each={items()}>
    {(item) => {
      const first = item();
      console.log(first.id);
      if (cond) return <Text>{item().name}</Text>;
      return null;
    }}
  </List>
);"#,
        ] {
            assert_eq!(found(source), [], "{source}");
        }
    }
}
