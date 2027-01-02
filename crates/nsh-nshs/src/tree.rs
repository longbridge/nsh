//! The elements the runtime makes: their nodes, templates and props, as
//! [`Op`]s for the core.

use std::{cell::RefCell, rc::Rc};

use nsh_core::{
    EventKind, KeyCapture, NodeId, Op, Prop, Tag, TemplateProp,
    js::host::{HostCx, HostInput, HostProps},
};
use nshs::{AnyValue, HostModule};

use crate::{
    Shared,
    shared::Element,
    style,
    value::{self, Js, PropValue},
};

/// The functions of `native:nsh` that make, change and place nodes.
pub(crate) fn natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    let module = module.func("create", move |id: f64, tag: String| {
        let id = id as NodeId;
        let tag = Tag::from_name(&tag).unwrap_or(Tag::View);
        let mut s = s.borrow_mut();
        s.tags.insert(id, tag.into());
        s.ops.push(Op::Create { id, tag });
    });
    // The nodes of a template (`Template` of `runtime/rt.ts`), the root first
    // (its parent is -1).
    let s = shared.clone();
    let module = module.func(
        "templateElement",
        move |cx: &mut nshs::HostCx, parent: f64, tag: String, props: AnyValue| {
            let tag = Tag::from_name(&tag).unwrap_or(Tag::View);
            let mut s = s.borrow_mut();
            if parent < 0.0 {
                s.template = nsh_core::Template::new();
            }
            let queued = s.ops.len();
            let read = value::reading(|| {
                for (name, value) in Js(props.read(cx)).entries() {
                    decode_prop(&mut s, 0, Some(tag.into()), &name, value);
                }
            });
            let made = s.ops.drain(queued..).filter_map(|op| match op {
                Op::SetStyle { style, patch, .. } => Some(TemplateProp::Style(style, patch)),
                Op::SetProp { prop, .. } => Some(TemplateProp::Prop(prop)),
                _ => None,
            });
            let props = made.collect();
            let parent = (parent >= 0.0).then_some(parent as u32);
            s.template.push_element(parent, tag, props);
            read
        },
    );
    let s = shared.clone();
    let module = module.func("templateText", move |parent: f64, text: String| {
        s.borrow_mut().template.push_text(parent as u32, text);
    });
    // Keeps the template described last; the number it is given.
    let s = shared.clone();
    let module = module.func("keepTemplate", move || {
        let s = &mut *s.borrow_mut();
        s.templates.push(Rc::new(std::mem::take(&mut s.template)));
        s.templates.len() as f64
    });
    // Makes what template `which` describes (0: the one described last), its
    // root having `id`.
    let s = shared.clone();
    let module = module.func("createTemplate", move |id: f64, which: f64| {
        let s = &mut *s.borrow_mut();
        let template = match which as usize {
            0 => Rc::new(std::mem::take(&mut s.template)),
            n => s.templates[n - 1].clone(),
        };
        let id = id as NodeId;
        for (n, (_, tag)) in (0..).zip(template.nodes()) {
            if let Some(tag) = tag {
                s.tags.insert(id + 2 * n, tag.into());
            }
        }
        s.ops.push(Op::CreateTemplate { id, template });
    });
    // A row of an `<Each>` rendered once the core asks for it
    // (`JsEvent::Rows`), while it culls what is far from the viewport.
    let s = shared.clone();
    let module = module.func("createPlaceholder", move |id: f64| {
        let id = id as NodeId;
        let mut s = s.borrow_mut();
        s.tags.insert(id, Tag::View.into());
        s.ops.push(Op::Create { id, tag: Tag::View });
        s.ops.push(Op::Placeholder { id });
    });
    // The ops until `endProps` are the props one update of a component wrote:
    // the core applies them in one batch.
    let s = shared.clone();
    let module = module.func("beginProps", move || {
        let mut s = s.borrow_mut();
        let queued = s.ops.len();
        s.runs.begin(queued);
    });
    let s = shared.clone();
    let module = module.func("endProps", move || {
        let mut s = s.borrow_mut();
        let queued = s.ops.len();
        s.runs.end(queued);
    });
    let s = shared.clone();
    let module = module.func("lazyRows", move || s.borrow().lazy_rows);
    let s = shared.clone();
    let module = module.func("createText", move |id: f64, text: String| {
        s.borrow_mut().ops.push(Op::CreateText {
            id: id as NodeId,
            text,
        });
    });
    let s = shared.clone();
    let module = module.func("setText", move |id: f64, text: String| {
        s.borrow_mut().ops.push(Op::SetText {
            id: id as NodeId,
            text,
        });
    });
    let s = shared.clone();
    let module = module.func("insertNode", move |parent: f64, child: f64, before: f64| {
        let mut s = s.borrow_mut();
        s.ops.push(Op::Insert {
            parent: parent as NodeId,
            child: child as NodeId,
            before: (before != 0.0).then_some(before as NodeId),
        });
    });
    // `createText` and `insertNode` in one.
    let s = shared.clone();
    let module = module.func(
        "insertText",
        move |parent: f64, id: f64, before: f64, text: String| {
            let mut s = s.borrow_mut();
            let child = id as NodeId;
            s.ops.push(Op::CreateText { id: child, text });
            s.ops.push(Op::Insert {
                parent: parent as NodeId,
                child,
                before: (before != 0.0).then_some(before as NodeId),
            });
        },
    );
    let s = shared.clone();
    let module = module.func("removeNode", move |parent: f64, child: f64| {
        let mut s = s.borrow_mut();
        s.removed += 1;
        s.ops.push(Op::Remove {
            parent: parent as NodeId,
            child: child as NodeId,
        });
    });
    let s = shared.clone();
    let module = module.func("listen", move |id: f64, name: String, on: bool| {
        let mut s = s.borrow_mut();
        // (The root's `onBackPress` is the back button's, a screen's its own.)
        let of_root = (id as NodeId == nsh_core::ROOT_ID)
            .then(|| EventKind::from_prop(&name))
            .flatten();
        let event = of_root
            .or_else(|| EventKind::from_handler(&name))
            .or_else(|| runtime_event(&name));
        match event {
            Some(event) => s.ops.push(Op::Listen {
                id: id as NodeId,
                event,
                enabled: on,
            }),
            None => s.warn(format!("unsupported event `{name}`")),
        }
    });
    let s = shared.clone();
    let module = module.func(
        "setProp",
        move |cx: &mut nshs::HostCx,
              id: f64,
              name: String,
              value: AnyValue|
              -> Result<bool, nshs::HostError> {
            let id = id as NodeId;
            let mut s = s.borrow_mut();
            let of = s.tags.get(&id).copied();
            let queued = s.ops.len();
            let (read, animated) = value::with_animated(|| {
                value::reading(|| decode_prop(&mut s, id, of, &name, Js(value.read(cx))))
            });
            if read.is_err() {
                s.ops.truncate(queued);
                // (Nor did the core get what the element was noted to have.)
                if let (Some(of), Some(element)) = (of, s.tags.get_mut(&id)) {
                    *element = of;
                }
            }
            read.map(|()| animated)
        },
    );
    // A function some prop takes (`canDrop`), of `view`'s, which it lives
    // as long as.
    let s = shared.clone();
    module.func(
        "setFunctionProp",
        move |cx: &mut nshs::HostCx, id: f64, name: String, f: AnyValue, view: AnyValue| {
            let bridge = s.borrow().bridge.clone();
            let function = value::Function(bridge.view_callback(cx, &view, &f));
            let id = id as NodeId;
            let mut s = s.borrow_mut();
            let of = s.tags.get(&id).copied();
            decode_host_prop(&mut s, id, of, &name, &function);
        },
    )
}

/// An event only the runtime listens to, by its protocol name
/// ([`crate::app::handler_key`]).
pub(crate) fn runtime_event(name: &str) -> Option<EventKind> {
    EventKind::from_prop(name).filter(|kind| kind.handler_name().is_empty())
}

/// The op setting prop `name` of element `id` to `value`.
pub(crate) fn decode_prop<V: PropValue + HostInput>(
    s: &mut Shared,
    id: NodeId,
    of: Option<Element>,
    name: &str,
    value: V,
) {
    // A registered native component's own props (`$name`), as JSON; an
    // animated value is bound (it reaches the component on every frame it
    // changes), and unbound first when a plain value replaces it.
    if let Some(key) = name.strip_prefix('$') {
        let node = value.animated();
        let prop = match node {
            Some(node) => {
                // (The same derived node, made by another call.)
                if s.bound_props.insert((id, name.to_owned()), node) == Some(node) {
                    return;
                }
                Prop::ComponentPropBinding(key.into(), Some(node))
            }
            None => {
                if s.bound_props.remove(&(id, name.to_owned())).is_some() {
                    s.ops.push(Op::SetProp {
                        id,
                        prop: Prop::ComponentPropBinding(key.into(), None),
                    });
                }
                Prop::ComponentProp(key.into(), (!value.is_undefined()).then(|| value.to_json()))
            }
        };
        s.ops.push(Op::SetProp { id, prop });
        return;
    }
    if name == "style" {
        let mut warnings = Vec::new();
        let (style, patch) = style::decode(&value, &mut |m| warnings.push(m));
        for m in warnings {
            s.warn(m);
        }
        s.ops.push(Op::SetStyle { id, style, patch });
        return;
    }
    // A state style (`activeStyle`, `hoverStyle`, …) or a page's
    // `headerStyle`: a style patch over the element's own (none when empty).
    if let Some(make) = nsh_core::js::host::style_patch_prop(name) {
        let mut warnings = Vec::new();
        let (_, patch) = style::decode(&value, &mut |m| warnings.push(m));
        for m in warnings {
            s.warn(m);
        }
        let patch = (!patch.is_empty()).then(|| std::rc::Rc::new(patch));
        s.ops.push(Op::SetProp {
            id,
            prop: make(patch),
        });
        return;
    }
    // A class list of a part (`headerClass`, a list's `contentClass`).
    if let Some(make) = nsh_core::js::host::part_class_prop(name, of.map(|e| e.tag)) {
        let classes = value.as_string().unwrap_or_default();
        s.ops.push(Op::SetProp {
            id,
            prop: make(classes.into()),
        });
        return;
    }
    decode_host_prop(s, id, of, name, &value);
}

/// Sets one of the core's own props.
pub(crate) fn decode_host_prop<V: HostInput>(
    s: &mut Shared,
    id: NodeId,
    of: Option<Element>,
    name: &str,
    value: &V,
) {
    if name == "captureKeys" {
        set_capture_keys(s, id, of, value);
        return;
    }
    let tag = of.map(|e| e.tag);
    let mut cx = tag.map_or_else(HostCx::default, HostCx::for_element);
    let decoded = <Prop as HostProps>::decode(name, value, &mut cx);
    for message in cx.warnings {
        s.warn(message);
    }
    match decoded {
        Some(Some(mut prop)) => {
            // A `blob:` URL's bytes are here: they go with the source.
            s.web.resolve_image_source(&mut prop);
            if tag == Some(Tag::Video) {
                s.web.resolve_video_source(&mut prop);
            }
            s.ops.push(Op::SetProp { id, prop });
        }
        Some(None) => {}
        None => s.warn(format!("unsupported prop `{name}`")),
    }
}

/// Sets `captureKeys` of element `id`. A value that names no keys gives back
/// those named before; an element starts with none, so one that never named any
/// is sent nothing.
fn set_capture_keys<V: HostInput>(s: &mut Shared, id: NodeId, of: Option<Element>, value: &V) {
    let mut cx = HostCx::default();
    // (Keystrokes: `mod` is Command where the platform follows Apple's
    // conventions.)
    let apple = nsh_core::keymap::apple_keys(s.env.os, s.env.apple_keyboard);
    let mut keys = nsh_core::js::host::decode_capture_keys(value, &mut cx, apple);
    for message in cx.warnings {
        s.warn(message);
    }
    let has = keys.as_ref().is_some_and(|k| !k.is_none());
    if has != of.is_some_and(|e| e.captures) {
        if let Some(element) = s.tags.get_mut(&id) {
            element.captures = has;
        }
        if !has {
            keys.get_or_insert(KeyCapture::None);
        }
    }
    if let Some(keys) = keys {
        let prop = Prop::KeyCapture(keys);
        s.ops.push(Op::SetProp { id, prop });
    }
}
