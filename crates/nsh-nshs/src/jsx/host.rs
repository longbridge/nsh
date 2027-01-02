//! Host elements (`View`, `Text`, …), made in place: their static parts by
//! a template, the rest by statements on the nodes they are about.

use nshs::syntax::{ast::*, jsx_text};

use super::{
    Compiled, Compiler, Gen, HOLE, Mode, PRIMITIVES, Tag,
    dynamic::{is_dynamic, is_function, makes_object, spread_source},
    scopes::Name,
    text::{
        constant, is_jsx_whitespace, is_spacing, key, number, one_or_array, quote, trimmed_span,
    },
    without_wrappers,
};

/// Whether a template may hold prop `name`.
fn packable(name: &str) -> bool {
    !is_event(name)
        && !name.starts_with('$')
        && !matches!(
            name,
            "ref"
                | "children"
                | "component"
                | "componentSlot"
                | "ios"
                | "android"
                | "macos"
                | "windows"
                | "desktop"
                | "web"
                | "tooltip"
                | "dragPreview"
                | "canDrop"
                | "selectionMenu"
                | "panActivation"
                | "contentStyle"
                | "contentClass"
                | "contextMenu"
                | "headerLeftItems"
                | "headerRightItems"
        )
}

/// Whether what prop `name` sets are other props: those before it, and not
/// those after it, are set again.
fn sets_props(name: &str) -> bool {
    matches!(
        name,
        "ios" | "android" | "macos" | "windows" | "linux" | "web" | "desktop"
    )
}

/// `onPress`, `onChange`: an event handler prop.
fn is_event(name: &str) -> bool {
    name.len() > 2 && name.starts_with("on") && name.as_bytes()[2].is_ascii_uppercase()
}

/// What one template makes ([`Compiler::host`]): an element with its constant
/// props, and the views and texts written in it.
struct Skeleton {
    /// The variable of its root.
    root: String,
    /// `[tag, props, ...children]`.
    desc: String,
    /// Its nodes so far. They are numbered in this order, the root 0.
    nodes: usize,
    /// How many props the description has.
    props: usize,
    /// Those of the nodes that have a variable, but the root.
    named: Vec<usize>,
    /// The constants among the props, to be checked against their types.
    constants: Vec<String>,
}

impl Skeleton {
    /// `code` with, for each `«n»`, how many nodes from node `n` on are
    /// before the next with a variable: they live as long as it does.
    fn with_counts(&self, mut code: String) -> String {
        for (i, &n) in self.named.iter().enumerate() {
            let next = self.named.get(i + 1).copied().unwrap_or(self.nodes);
            code = code.replace(&format!("«{n}»"), &(next - n).to_string());
        }
        code
    }
}

/// A child of a host element.
enum Child {
    /// One of the skeleton's.
    Part {
        node: usize,
        var: String,
        tag: &'static str,
        /// What is done with it, and in it.
        body: String,
    },
    /// An element with a skeleton of its own: its variable, and what makes
    /// it.
    Element(String, String),
    /// A value to insert.
    Dynamic(String),
}

impl Child {
    fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic(_))
    }
}

/// What gives an element props before a spread of it.
#[derive(Default)]
struct Under {
    /// The variable of the last layer (`Layer` of `runtime/dom.ts`).
    last: Option<String>,
    /// The attributes since whose values never change, and these.
    fixed: Vec<(String, String)>,
}

impl Under {
    fn is_empty(&self) -> bool {
        self.last.is_none() && self.fixed.is_empty()
    }

    /// The function giving the value of a fixed attribute by its name.
    fn take_fixed(&mut self) -> String {
        if self.fixed.is_empty() {
            return "null".to_owned();
        }
        let mut code = format!("({HOLE}k: string): any => ");
        for (name, value) in self.fixed.drain(..).rev() {
            code.push_str(&format!("{HOLE}k === {} ? {value} : ", quote(&name)));
        }
        code.push_str("undefined");
        code
    }
}

impl Compiler<'_> {
    /// A host element: its statements go to `body`; returns its variable.
    pub(super) fn host(
        &mut self,
        el: JsxElement,
        core: &'static str,
        g: &mut Gen,
        body: &mut String,
    ) -> String {
        let (root, made, rest) = self.host_parts(el, core, g);
        body.push_str(&format!("const {root} = {made};{rest}"));
        root
    }

    /// A host element as an expression.
    pub(super) fn host_value(&mut self, el: JsxElement, core: &'static str, g: &mut Gen) -> String {
        let (root, made, rest) = self.host_parts(el, core, g);
        if rest.is_empty() {
            return made;
        }
        format!("(() => {{ const {root} = {made};{rest}return {root}; }})()")
    }

    /// A host element: its variable, what makes it with the static parts
    /// in it, and the statements that do the rest.
    fn host_parts(
        &mut self,
        el: JsxElement,
        core: &'static str,
        g: &mut Gen,
    ) -> (String, String, String) {
        let root = self.var();
        let mut s = Skeleton {
            root: root.clone(),
            desc: String::new(),
            nodes: 0,
            props: 0,
            named: Vec::new(),
            constants: Vec::new(),
        };
        let mut rest = String::new();
        self.host_node(el, core, &root, &mut s, g, &mut rest);
        s.named.sort_unstable();
        rest = s.with_counts(rest);
        if !rest.is_empty() && !s.constants.is_empty() {
            // (Only for their errors.)
            rest.push_str(&format!("if (false) {{ {} }}", s.constants.join(" ")));
        }
        let made = if s.nodes + s.props < 2 {
            let element = self.use_helper("element");
            format!("{element}({})", quote(core))
        } else {
            let first = s.named.first().map(|n| format!(", {n}"));
            let template = self.template(s.desc);
            let clone = self.use_helper("clone");
            format!("{clone}({template}{})", first.unwrap_or_default())
        };
        (root, made, rest)
    }

    /// The template of description `desc`, one for all that are the same.
    fn template(&mut self, desc: String) -> String {
        let next = self.templates.len();
        let index = *self.template_ids.entry(desc.clone()).or_insert(next);
        if index == next {
            self.templates.push(desc);
        }
        self.use_helper("template");
        format!("{HOLE}t{index}")
    }

    /// Element `el`, the next node of `s`: what `s` does not make of it goes
    /// to `body`, as statements on `v`.
    fn host_node(
        &mut self,
        el: JsxElement,
        core: &'static str,
        v: &str,
        s: &mut Skeleton,
        g: &mut Gen,
        body: &mut String,
    ) {
        s.nodes += 1;
        let outer = self.host_props.take();
        self.host_props = match &el.name {
            Some(JsxName::Ident(i)) => Some(format!("Parameters<typeof {}>[0]", i.name)),
            _ => None,
        };
        let has_children = el.children.iter().any(|c| match c {
            JsxChild::Text { raw, .. } => jsx_text(raw).is_some(),
            _ => true,
        });
        let names: Vec<Option<String>> = el
            .attrs
            .iter()
            .map(|a| match a {
                JsxAttr::Named { name, .. } if !name.name.contains(':') => Some(name.name.clone()),
                _ => None,
            })
            .collect();
        // (The skeleton's props are set first.)
        let any_order = (names.iter().enumerate()).all(|(i, name)| {
            (name.as_ref()).is_some_and(|n| !sets_props(n) && !names[..i].contains(name))
        });
        // The last spread: what is before it is a layer under it.
        let last_spread = (names.iter().enumerate().rev())
            .find_map(|(i, _)| matches!(el.attrs[i], JsxAttr::Spread(_)).then_some(i));
        let mut under = Under::default();
        let mut props = Vec::new();
        for (i, attr) in el.attrs.into_iter().enumerate() {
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
                    if name == "children" && has_children {
                        continue;
                    }
                    if any_order && packable(&name) {
                        let written = match &value {
                            None => Some("true".to_owned()),
                            Some(e) => constant(e),
                        };
                        if let Some(written) = written {
                            props.push(format!("{}: {written}", key(&name)));
                            if let Some(e) = value {
                                let hole = self.checked(&name, g.hole(e));
                                s.constants.push(format!("{hole};"));
                            }
                            continue;
                        }
                    }
                    let layered = last_spread.is_some_and(|last| i < last)
                        && name != "ref"
                        && name != "children";
                    match value {
                        None => {
                            body.push_str(&self.prop(v, &name, "true"));
                            if layered {
                                under.fixed.push((name, "true".to_owned()));
                            }
                        }
                        Some(Expr {
                            kind: ExprKind::JsxElement(child),
                            ..
                        }) if !braces => {
                            let value = self.element(*child, g);
                            if layered {
                                self.fixed_attr(v, name, value, &mut under, body);
                            } else {
                                body.push_str(&self.prop(v, &name, &value));
                            }
                        }
                        Some(e) => {
                            let e = self.expression(e);
                            let under = layered.then_some(&mut under);
                            self.host_attr(v, &name, e, under, g, body);
                        }
                    }
                }
                JsxAttr::Spread(e) => {
                    let e = self.expression(e);
                    let source = spread_source(e, g);
                    // A later attribute wins (JSX): the spread leaves its
                    // name out.
                    let mut later: Vec<&str> = names[i + 1..]
                        .iter()
                        .flatten()
                        .map(String::as_str)
                        .collect();
                    later.sort_unstable();
                    later.dedup();
                    let skip = (!later.is_empty()).then(|| {
                        let skip = later
                            .iter()
                            .map(|n| format!("{}: 1", quote(n)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("{{ {skip} }}")
                    });
                    if last_spread == Some(i) && under.is_empty() {
                        let spread = self.use_helper("spread");
                        let skip = skip.map_or_else(String::new, |s| format!(", {s}"));
                        body.push_str(&format!("{spread}({v}, {source}{skip});"));
                        continue;
                    }
                    // So does a later spread, whenever it gives the prop.
                    let skip = skip.as_deref().unwrap_or("undefined");
                    let last = last_spread == Some(i);
                    let light = last && under.last.is_none() && core != "input";
                    let fixed = under.take_fixed();
                    if light {
                        // (Nothing under it changes: it needs no layer.)
                        let spread = self.use_helper("spread");
                        body.push_str(&format!("{spread}({v}, {source}, {skip}, {fixed});"));
                        continue;
                    }
                    let spread = self.use_helper("spreadOver");
                    let before = under.last.take();
                    let before = before.as_deref().unwrap_or("null");
                    if !last {
                        let layer = self.var();
                        body.push_str(&format!("const {layer} = "));
                        under.last = Some(layer);
                    }
                    body.push_str(&format!(
                        "{spread}({v}, {source}, {skip}, {before}, {fixed}, {last});"
                    ));
                }
            }
        }
        self.host_props = outer;
        s.props += props.len();
        s.desc.push_str(&format!("[{}, ", quote(core)));
        if props.is_empty() {
            s.desc.push_str("null");
        } else {
            s.desc.push_str(&format!("{{ {} }}", props.join(", ")));
        }
        if core != "text" {
            self.check_unshown_text(core, &el.children);
        }
        self.host_children(v, el.children, core, s, g, body);
        s.desc.push(']');
    }

    /// Text written in a host element other than `<Text>` is never shown:
    /// an error saying where it goes.
    fn check_unshown_text(&mut self, core: &str, children: &[JsxChild]) {
        let element = PRIMITIVES
            .iter()
            .find(|(.., c)| matches!(c, Compiled::Host(t) if *t == core))
            .map_or(core, |(_, name, _)| name);
        for child in children {
            let (text, span) = match child {
                JsxChild::Text { raw, span } => match jsx_text(raw) {
                    Some(text) if !is_spacing(&text) => (text, trimmed_span(*span, raw)),
                    _ => continue,
                },
                JsxChild::Expr(e) => match &e.kind {
                    ExprKind::Str(s) => (s.clone(), e.span),
                    ExprKind::Number { value, .. } => (number(*value), e.span),
                    ExprKind::Template { quasis, exprs } if exprs.is_empty() => {
                        (quasis.concat(), e.span)
                    }
                    _ => continue,
                },
                JsxChild::Element(_) | JsxChild::Spread(_) => continue,
            };
            let text = text.trim_matches(is_jsx_whitespace);
            let shown: String = text.chars().take(24).collect();
            let more = if shown.len() < text.len() { "…" } else { "" };
            self.error(
                format!(
                    "text in <{element}> is not shown: text shows in a <Text> (`<Text>{shown}{more}</Text>`)"
                ),
                span,
            );
        }
    }

    fn prop(&mut self, v: &str, name: &str, value: &str) -> String {
        let prop = self.use_helper("prop");
        format!("{prop}({v}, {}, {value});", quote(name))
    }

    /// [`Self::prop`] for a value that never changes. A handler is of this
    /// view for good, where `bindProp`'s goes with its effect.
    fn set_once(&mut self, v: &str, name: &str, value: &str) -> String {
        if !is_event(name) && !sets_props(name) {
            return self.prop(v, name, value);
        }
        let handler = self.use_helper("handler");
        format!("{handler}({v}, {}, {value});", quote(name))
    }

    /// The statement giving `node` to `ref={e}`; other expressions come
    /// back, to be a prop.
    #[allow(clippy::result_large_err)]
    pub(super) fn ref_target(&mut self, e: Expr, node: &str, g: &mut Gen) -> Result<String, Expr> {
        let e = without_wrappers(e);
        match e.kind {
            ExprKind::Ident(id) => {
                let ref_ = self.use_helper("ref");
                let name = id.name;
                Ok(match self.declared(&name) {
                    Name::Variable => format!("{ref_}({name}, {node}) || ({name} = {node});"),
                    // (A function, called; nothing would read a node
                    // assigned to it.)
                    Name::Parameter => format!("{ref_}({name}, {node});"),
                    Name::Constant => format!("{ref_}({name}, {node}, {});", quote(&name)),
                })
            }
            ExprKind::Member {
                object,
                property,
                optional: false,
            } => {
                let key = quote(&property.name);
                let object = g.hole(*object);
                Ok(self.ref_field(&object, &key, node))
            }
            ExprKind::Index {
                object,
                index,
                optional: false,
            } => {
                let object = g.hole(*object);
                let key = g.hole(*index);
                Ok(self.ref_field(&object, &key, node))
            }
            kind => Err(Expr { kind, ..e }),
        }
    }

    /// `ref={object[key]}`: each evaluated once. `refField` is asked only
    /// about a node the field refused; the function that reads the field gives
    /// it the field's type, and is not called.
    fn ref_field(&mut self, object: &str, key: &str, node: &str) -> String {
        let (ref_, field) = (self.use_helper("ref"), self.use_helper("refField"));
        let [o, k, e] = ["o", "k", "e"].map(|name| format!("{HOLE}{name}"));
        format!(
            "{{ const {o} = {object}; const {k} = {key}; \
             if (!{ref_}(({o} as any)[{k}], {node})) \
             try {{ ({o} as any)[{k}] = {node}; }} \
             catch ({e}) {{ {field}({e}, () => {o}![{k}]); }} }}"
        )
    }

    /// An attribute before a spread whose `value` never changes: set, and
    /// kept for the spread to leave the prop to.
    fn fixed_attr(
        &mut self,
        v: &str,
        name: String,
        value: String,
        under: &mut Under,
        body: &mut String,
    ) {
        let kept = self.var();
        body.push_str(&format!("const {kept} = {value};"));
        if matches!(&*name, "tooltip" | "dragPreview") {
            // (It may be a function giving the element, which changes.)
            self.layer(v, &name, &kept, false, under, body);
            return;
        }
        body.push_str(&self.set_once(v, &name, &kept));
        under.fixed.push((name, kept));
    }

    /// Attribute `name` of `v`, following `value`, as the last layer.
    fn layer(
        &mut self,
        v: &str,
        name: &str,
        value: &str,
        makes: bool,
        under: &mut Under,
        body: &mut String,
    ) {
        let bind = self.use_helper("bindUnder");
        let layer = self.var();
        let before = under.last.as_deref().unwrap_or("null");
        body.push_str(&format!(
            "const {layer} = {bind}({v}, {}, () => {value}, {makes}, {before});",
            quote(name)
        ));
        under.last = Some(layer);
    }

    /// Attribute `name` of `v`; `under`: with a spread after it.
    fn host_attr(
        &mut self,
        v: &str,
        name: &str,
        e: Expr,
        under: Option<&mut Under>,
        g: &mut Gen,
        body: &mut String,
    ) {
        if name == "ref" {
            match self.ref_target(e, v, g) {
                Ok(statement) => body.push_str(&statement),
                Err(e) => {
                    // (A function: checked against the props' `ref`, which
                    // gives its parameter the node's type.)
                    let mut hole = g.hole(e);
                    if let Some(props) = &self.host_props {
                        hole = format!("({hole} satisfies {props}[\"ref\"])");
                    }
                    body.push_str(&self.prop(v, name, &hole));
                }
            }
            return;
        }
        let dynamic = if is_event(name) {
            !is_function(&e) && !matches!(e.kind, ExprKind::Ident(_))
        } else {
            is_dynamic(&e)
        };
        let makes = makes_object(&e);
        let hole = g.hole(e);
        let hole = self.checked(name, hole);
        if let Some(under) = under {
            if !dynamic {
                self.fixed_attr(v, name.to_owned(), hole, under, body);
                return;
            }
            self.layer(v, name, &hole, makes, under, body);
        } else if dynamic {
            let bind = self.use_helper("bindProp");
            let name = quote(name);
            let made = if makes { ", true" } else { "" };
            body.push_str(&format!("{bind}({v}, {name}, () => {hole}{made});"));
        } else {
            body.push_str(&self.set_once(v, name, &hole));
        }
    }

    /// `hole`, a value of prop `name`, checked against the prop's type. Not
    /// with a hyphen in its name (`aria-expanded`): no prop has one, and
    /// TypeScript takes such attributes though the props do not declare them.
    fn checked(&self, name: &str, hole: String) -> String {
        match &self.host_props {
            Some(props) if !name.contains('-') => {
                format!("({hole} satisfies {props}[{}])", quote(name))
            }
            _ => hole,
        }
    }

    /// The children of `v`, a `core` element of `s`: the views and texts
    /// are `s`'s too, other elements are put between them, and runs of
    /// dynamic ones inserted before the next static one.
    fn host_children(
        &mut self,
        v: &str,
        children: Vec<JsxChild>,
        core: &str,
        s: &mut Skeleton,
        g: &mut Gen,
        body: &mut String,
    ) {
        let mut items = Vec::new();
        for child in children {
            match child {
                JsxChild::Text { raw, .. } => {
                    if let Some(text) = jsx_text(&raw)
                        && (core == "text" || !is_spacing(&text))
                    {
                        s.desc.push_str(&format!(", {}", quote(&text)));
                        s.nodes += 1;
                        items.push(Child::Part {
                            node: s.nodes - 1,
                            var: self.var(),
                            tag: "#text",
                            body: String::new(),
                        });
                    }
                }
                JsxChild::Element(Expr {
                    kind: ExprKind::JsxElement(el),
                    ..
                }) => {
                    let el = *el;
                    let Some(name) = &el.name else {
                        items.push(Child::Dynamic(self.fragment(el.children, g)));
                        continue;
                    };
                    match self.tag(name) {
                        // (What a scroll view shows may be in another view:
                        // `contentStyle`.)
                        Some(Tag::Host(tag @ ("view" | "text"))) if core != "scroll" => {
                            s.desc.push_str(", ");
                            let (node, var) = (s.nodes, self.var());
                            let mut body = String::new();
                            self.host_node(el, tag, &var, s, g, &mut body);
                            items.push(Child::Part {
                                node,
                                var,
                                tag,
                                body,
                            });
                        }
                        Some(Tag::Host(tag)) => {
                            let mut made = String::new();
                            let var = self.host(el, tag, g, &mut made);
                            items.push(Child::Element(var, made));
                        }
                        Some(tag @ (Tag::Named | Tag::List)) => {
                            items.push(Child::Dynamic(self.component(el, &tag, g)));
                        }
                        Some(Tag::If) => items.push(Child::Dynamic(self.if_(el, g))),
                        Some(Tag::Each) => items.push(Child::Dynamic(self.each(el, g))),
                        None => {}
                    }
                }
                JsxChild::Expr(e) | JsxChild::Element(e) => {
                    let e = self.expression(e);
                    items.push(Child::Dynamic(self.value(e, g, Mode::Value)));
                }
                JsxChild::Spread(e) => {
                    self.error("spread children are not supported", e.span);
                }
            }
        }
        // The parts something is done with, or put before, and the elements,
        // as they were written: a prop of one may read the `ref` of another.
        for (i, item) in items.iter().enumerate() {
            let (node, var, tag, own) = match item {
                Child::Part {
                    node,
                    var,
                    tag,
                    body,
                } => (node, var, tag, body),
                Child::Element(_, made) => {
                    body.push_str(made);
                    continue;
                }
                Child::Dynamic(_) => continue,
            };
            let put_before = i > 0 && !matches!(items[i - 1], Child::Part { .. });
            if own.is_empty() && !put_before {
                continue;
            }
            s.named.push(*node);
            let part = self.use_helper("part");
            let (root, tag) = (&s.root, quote(tag));
            body.push_str(&format!(
                "const {var} = {part}({root}, {node}, «{node}», {v}, {tag});{own}"
            ));
        }
        for (i, item) in items.iter().enumerate() {
            let Child::Element(element, _) = item else {
                continue;
            };
            let part = items[i + 1..].iter().find_map(|n| match n {
                Child::Part { var, .. } => Some(var),
                _ => None,
            });
            let place = match part {
                Some(part) => {
                    let insert = self.use_helper("insert");
                    format!("{insert}({v}, {element}, {part});")
                }
                None => {
                    let append = self.use_helper("append");
                    format!("{append}({v}, {element});")
                }
            };
            body.push_str(&place);
        }
        let mut run: Vec<&str> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let Child::Dynamic(value) = item else {
                continue;
            };
            run.push(value);
            if items.get(i + 1).is_some_and(Child::is_dynamic) {
                continue;
            }
            let value = one_or_array(&run);
            run.clear();
            let insert = self.use_helper("insert");
            body.push_str(&match items.get(i + 1) {
                Some(Child::Part { var, .. } | Child::Element(var, _)) => {
                    format!("{insert}({v}, {value}, {var});")
                }
                _ => format!("{insert}({v}, {value});"),
            });
        }
    }
}
