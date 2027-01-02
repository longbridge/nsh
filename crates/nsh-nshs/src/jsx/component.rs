//! Component calls and control flow (`<If>`, `<Each>`).

use nshs::syntax::{ast::*, jsx_text};

use super::{
    Compiler, Gen, HOLE, Mode, Tag,
    dynamic::{is_dynamic, is_function, spread_source},
    text::{key, one_or_array},
};

/// Whether `children` are one function written in place, whitespace aside.
fn lone_function_child(children: &[JsxChild]) -> bool {
    let mut meaningful = children.iter().filter(|c| !is_blank_child(c));
    match (meaningful.next(), meaningful.next()) {
        (Some(JsxChild::Expr(e)), None) => is_function(e),
        _ => false,
    }
}

/// Whitespace text: a child that renders nothing.
fn is_blank_child(child: &JsxChild) -> bool {
    matches!(child, JsxChild::Text { raw, .. } if jsx_text(raw).is_none())
}

/// The value of attribute `name` ([`Compiler::flow_attrs`]).
pub(super) fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let found = attrs.iter().find(|(n, _)| n == name);
    found.map(|(_, value)| value.as_str())
}

/// How many values `children` give.
fn child_count(children: &[JsxChild]) -> usize {
    children
        .iter()
        .filter(|c| match c {
            JsxChild::Text { raw, .. } => jsx_text(raw).is_some(),
            JsxChild::Expr(_) | JsxChild::Element(_) | JsxChild::Spread(_) => true,
        })
        .count()
}

impl Compiler<'_> {
    /// A component call with its props object.
    pub(super) fn component(&mut self, mut el: JsxElement, tag: &Tag, g: &mut Gen) -> String {
        let name = el.name.take().expect("an element");
        let mut callee = self.callee(tag, name, g);
        if matches!(tag, Tag::Named) {
            callee.push_str(&self.type_args(&el.type_args));
        }
        let mut parts: Vec<String> = Vec::new();
        let mut props: Vec<String> = Vec::new();
        // A spread that is a function: even alone, it goes through `merge`.
        let mut function_source = false;
        for attr in el.attrs {
            match attr {
                JsxAttr::Named {
                    name,
                    value,
                    braces,
                    ..
                } => {
                    let Some(name) = self.attr_name(&name) else {
                        continue;
                    };
                    let k = key(&name);
                    match value {
                        None => props.push(format!("{k}: true")),
                        Some(Expr {
                            kind: ExprKind::JsxElement(child),
                            ..
                        }) if !braces => {
                            let value = self.element(*child, g);
                            props.push(format!("get {k}() {{ return {value}; }}"));
                        }
                        Some(e) => {
                            let mut e = self.expression(e);
                            // The ref takes what the component gives.
                            if name == "ref" {
                                match self.ref_target(e, &format!("{HOLE}r"), g) {
                                    Ok(statement) => {
                                        props.push(format!("ref({HOLE}r) {{ {statement} }}"));
                                        continue;
                                    }
                                    Err(other) => e = other,
                                }
                            }
                            let dynamic = is_dynamic(&e);
                            let hole = g.hole(e);
                            props.push(if dynamic {
                                format!("get {k}() {{ return {hole}; }}")
                            } else {
                                format!("{k}: {hole}")
                            });
                        }
                    }
                }
                JsxAttr::Spread(e) => {
                    let e = self.expression(e);
                    if !props.is_empty() {
                        parts.push(format!("{{ {} }}", props.join(", ")));
                        props.clear();
                    }
                    function_source |= is_dynamic(&e);
                    parts.push(spread_source(e, g));
                }
            }
        }
        // A lone child is read through the getter alone; among siblings an
        // expression that changes is a function of its own.
        let mode = if child_count(&el.children) > 1 {
            Mode::Value
        } else {
            Mode::Getter
        };
        let values = self.children(el.children, g, mode);
        if !values.is_empty() {
            let value = one_or_array(&values);
            props.push(format!("get children() {{ return {value}; }}"));
        }
        // No props: the component as it is (it may take no parameter).
        if props.is_empty() && parts.is_empty() {
            let bare = self.use_helper("bare");
            return format!("{bare}({callee})");
        }
        if !props.is_empty() {
            parts.push(format!("{{ {} }}", props.join(", ")));
        }
        // The component called directly (in a function the helper runs
        // untracked), so a generic one's type arguments are inferred from
        // the props; with spreads, by `merge`, which takes the component
        // first (its props type is then the literal parts').
        let component = self.use_helper("component");
        if parts.len() == 1 && !function_source {
            let props = parts.pop().expect("one");
            return format!("{component}(() => {callee}({props}))");
        }
        let merge = self.use_helper("merge");
        format!("{component}(() => {merge}({callee}, {}))", parts.join(", "))
    }

    /// The type arguments of an element (`<Choice<"a" | "b">>`), as
    /// written, so the call keeps them: the checker uses them for the
    /// component's props, getters' included.
    fn type_args(&self, args: &[TypeExpr]) -> String {
        if args.is_empty() {
            return String::new();
        }
        let source = |t: &TypeExpr| {
            let s = t.span();
            self.source
                .get(s.start as usize..s.end as usize)
                .unwrap_or_default()
        };
        let args: Vec<&str> = args.iter().map(source).collect();
        if args.iter().any(|a| a.is_empty()) {
            return String::new();
        }
        format!("<{}>", args.join(", "))
    }

    /// The expression naming the component of tag `name`.
    fn callee(&mut self, tag: &Tag, name: JsxName, g: &mut Gen) -> String {
        match (tag, name) {
            (Tag::List, _) => self.use_helper("list"),
            (_, JsxName::Ident(i)) => g.hole(Expr {
                span: i.span,
                kind: ExprKind::Ident(i),
            }),
            (_, JsxName::Member(e)) => g.hole(*e),
            _ => "undefined".to_owned(),
        }
    }

    /// The attributes of a control flow element, by name.
    fn flow_attrs(
        &mut self,
        el_name: &str,
        attrs: Vec<JsxAttr>,
        allowed: &[&str],
        g: &mut Gen,
    ) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for attr in attrs {
            match attr {
                JsxAttr::Named {
                    name,
                    value,
                    braces,
                    span,
                } => {
                    let Some(name) = self.attr_name(&name) else {
                        continue;
                    };
                    if !allowed.contains(&name.as_str()) {
                        self.error(
                            format!(
                                "<{el_name}> takes {}, not `{name}`",
                                allowed
                                    .iter()
                                    .map(|a| format!("`{a}`"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            span,
                        );
                        continue;
                    }
                    let value = match value {
                        None => "true".to_owned(),
                        Some(Expr {
                            kind: ExprKind::JsxElement(child),
                            ..
                        }) if !braces => self.element(*child, g),
                        Some(e) => {
                            // `<If>`'s `else` is a branch, kept as a child
                            // expression is: `else={label()}` follows `label`
                            // (an element is made once).
                            let kept = name == "else" && !matches!(e.kind, ExprKind::JsxElement(_));
                            let e = self.expression(e);
                            if kept {
                                self.value(e, g, Mode::Value)
                            } else {
                                g.hole(e)
                            }
                        }
                    };
                    out.push((name, value));
                }
                JsxAttr::Spread(e) => {
                    self.error(format!("<{el_name}> takes no spread props"), e.span);
                }
            }
        }
        out
    }

    /// `<If when={c} else={…}>…</If>`.
    pub(super) fn if_(&mut self, el: JsxElement, g: &mut Gen) -> String {
        let span = el.span;
        let attrs = self.flow_attrs("If", el.attrs, &["when", "else"], g);
        let Some(when) = attr(&attrs, "when") else {
            self.error("<If> needs `when`", span);
            return "undefined".to_owned();
        };
        // `{(user) => …}`: the child is called with an accessor of `when`'s
        // value, which keeps the branch's last truthy value (`condWith<T>`:
        // the accessor is typed `() => NonNullable<T>` from `when`).
        if lone_function_child(&el.children) {
            let mut render = String::new();
            for child in el.children {
                if let JsxChild::Expr(e) = child {
                    let e = self.expression(e);
                    render = g.hole(e);
                }
            }
            let cond_with = self.use_helper("condWith");
            return match attr(&attrs, "else") {
                Some(otherwise) => {
                    format!("{cond_with}(() => {when}, {render}, () => {otherwise})")
                }
                None => format!("{cond_with}(() => {when}, {render})"),
            };
        }
        let cond = self.use_helper("cond");
        let values = self.children(el.children, g, Mode::Value);
        let then = if values.is_empty() {
            "undefined".to_owned()
        } else {
            one_or_array(&values)
        };
        match attr(&attrs, "else") {
            Some(otherwise) => format!("{cond}(() => {when}, () => {then}, () => {otherwise})"),
            None => format!("{cond}(() => {when}, () => {then})"),
        }
    }

    /// `<Each of={items} key={(item) => item.id}>{(item, index) => …}</Each>`.
    pub(super) fn each(&mut self, el: JsxElement, g: &mut Gen) -> String {
        let span = el.span;
        let attrs = self.flow_attrs("Each", el.attrs, &["of", "key"], g);
        let Some(of) = attr(&attrs, "of") else {
            self.error("<Each> needs `of`", span);
            return "undefined".to_owned();
        };
        const ONE_CHILD: &str =
            "<Each> takes one child: a function rendering an item, `{(item, index) => …}`";
        let mut render = None;
        for child in el.children {
            match child {
                blank if is_blank_child(&blank) => {}
                JsxChild::Expr(e)
                    if render.is_none() && !matches!(e.kind, ExprKind::JsxElement(_)) =>
                {
                    let e = self.expression(e);
                    render = Some(g.hole(e));
                }
                other => {
                    let at = match &other {
                        JsxChild::Text { span, .. } => *span,
                        JsxChild::Expr(e) | JsxChild::Element(e) | JsxChild::Spread(e) => e.span,
                    };
                    self.error(ONE_CHILD, at);
                    return "undefined".to_owned();
                }
            }
        }
        let Some(render) = render else {
            self.error(ONE_CHILD, span);
            return "undefined".to_owned();
        };
        let each = self.use_helper("each");
        match attr(&attrs, "key") {
            Some(key) => format!("{each}(() => {of}, {render}, {key})"),
            None => format!("{each}(() => {of}, {render})"),
        }
    }
}
