//! The methods of elements' refs (`ref.focus()`, `ref.scrollTo({ y })`) on
//! nshs: each sends a [`Command`] to the node's view, in order with the
//! ops before it, or asks the core for an answer (`evaluate`,
//! `measureScrollPosition`). As nsh-js's `protocol.rs` and `components.rs`
//! decode them.

use std::{cell::RefCell, rc::Rc, time::Duration};

use nsh_core::{
    Command, LayoutAnimation, NodeId, Op, RevealOptions, WebInput, WebKey, WebLoad,
    element::EvaluateOptions,
    geometry::{Percentage, Points, point},
    js::host::{HostCx, HostInput, HostValue},
};
use nshs::{AnyValue, HostModule};

use crate::{Shared, value::Js};

/// The command `name` with argument `arg`: `Ok(None)` for one that does
/// nothing, `Err` why the argument is refused (a `TypeError`).
fn decode<V: HostInput>(name: &str, arg: &V) -> Result<Option<Command>, String> {
    let number = |key: &str| arg.field(key).and_then(|v| v.as_number());
    let points = |key: &str| Points(number(key).unwrap_or(0.0) as f32);
    let animated = || {
        arg.field("animated")
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
    };
    let index = |key: &str| number(key).unwrap_or(0.0).max(0.0) as u32;
    let text = || arg.as_string().unwrap_or_default();
    Ok(Some(match name {
        "focus" => Command::Focus,
        "blur" => Command::Blur,
        "clearSelection" => Command::ClearSelection,
        "selectAll" => Command::SelectAll,
        "commitComposition" => Command::CommitComposition,
        "insertText" => Command::InsertText(text()),
        "setSelection" => Command::SetSelection {
            start: index("start"),
            end: index("end"),
        },
        "scrollTo" => Command::ScrollTo {
            x: points("x"),
            y: points("y"),
            animated: animated(),
        },
        "scrollToIndex" => Command::ScrollToIndex {
            index: index("index"),
            animated: animated(),
            view_position: Percentage(number("viewPosition").unwrap_or(0.0) as f32),
            view_offset: points("viewOffset"),
        },
        "scrollToEnd" => Command::ScrollToEnd {
            animated: animated(),
        },
        "zoomTo" => Command::ZoomTo {
            scale: number("scale").unwrap_or(1.0) as f32,
            center: number("x")
                .zip(number("y"))
                .map(|(x, y)| point(Points(x as f32), Points(y as f32))),
            animated: animated(),
        },
        "reveal" => Command::Reveal(
            <RevealOptions as HostValue>::decode(arg, &mut HostCx::default()).ok_or(
                "reveal: vertical and horizontal must be \"start\", \"center\", \"end\" or \"nearest\"",
            )?,
        ),
        "layoutAnimation" => Command::LayoutAnimation(
            <LayoutAnimation as HostValue>::decode(arg, &mut HostCx::default())
                .unwrap_or_default(),
        ),
        "native" => Command::Native {
            name: arg
                .field("name")
                .and_then(|v| v.as_string())
                .unwrap_or_default()
                .into(),
            args: arg
                .field("args")
                .and_then(|v| v.json())
                .unwrap_or(nsh_core::JsonValue::Null),
        },
        "reload" => Command::Reload,
        "goBack" => Command::GoBack,
        "goForward" => Command::GoForward,
        "stopLoading" => Command::StopLoading,
        "injectJavaScript" => Command::InjectJavaScript(text()),
        "postMessage" => Command::PostMessage(text()),
        "sendInput" => return Ok(web_input(arg).map(Command::SendInput)),
        "load" => Command::Load(web_load(arg).map_err(|e| format!("load: {e}"))?),
        "seek" => Command::Seek(arg.as_number().unwrap_or(0.0)),
        _ => return Ok(None),
    }))
}

/// `load`'s argument, `{ src, headers? }`. A header that could end the
/// request's header and start another is refused, as is a missing `src`: an
/// app that meant to send a credential learns it did not.
fn web_load<V: HostInput>(arg: &V) -> Result<WebLoad, &'static str> {
    if !arg.is_object() {
        return Err("expected { src, headers? }");
    }
    let src = arg
        .field("src")
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())
        .ok_or("`src` must be a URL")?;
    let headers = arg.field("headers").map_or_else(Vec::new, |h| h.entries());
    let headers = headers
        .into_iter()
        .map(|(name, value)| Some((name, value.as_string()?)))
        .collect::<Option<Vec<_>>>()
        .ok_or("header values must be strings")?;
    WebLoad::new(src, headers)
        .ok_or("a header name must be an HTTP token and its value have no CR, LF or NUL")
}

/// `sendInput`'s argument (`None`: none of its forms, which sends nothing).
fn web_input<V: HostInput>(arg: &V) -> Option<WebInput> {
    let text = |key: &str| arg.field(key)?.as_string();
    let number = |key: &str| arg.field(key)?.as_number().filter(|n| n.is_finite());
    match text("type")?.as_str() {
        "click" => Some(WebInput::Click {
            x: Points(number("x")? as f32),
            y: Points(number("y")? as f32),
        }),
        "text" => text("text").map(WebInput::Text),
        "key" => WebKey::from_name(&text("key")?).map(WebInput::Key),
        _ => None,
    }
}

/// The host functions of the refs' methods, on `module` (`native:nsh`).
pub(crate) fn natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    // Command `name` with `arg` on node `id`: `""` or why it is refused.
    let s = shared.clone();
    let module = module.func(
        "nodeCommand",
        move |cx: &mut nshs::HostCx, id: f64, name: String, arg: AnyValue| -> String {
            match decode(&name, &Js(arg.read(cx))) {
                Ok(Some(command)) => {
                    let mut s = s.borrow_mut();
                    if matches!(command, Command::LayoutAnimation(_)) {
                        s.drawings.layout_animated = true;
                    }
                    s.ops.push(Op::Command {
                        id: id as NodeId,
                        command,
                    });
                    String::new()
                }
                Ok(None) => String::new(),
                Err(e) => e,
            }
        },
    );
    // `ref.measure()`, `ref.measureScrollPosition()`: the core answers call
    // number it returns as module functions' calls are answered.
    let s = shared.clone();
    let module = module.func("measureNode", move |id: f64, scroll: bool| -> f64 {
        let mut s = s.borrow_mut();
        let call = s.next_call();
        s.ops.push(Op::Command {
            id: id as NodeId,
            command: match scroll {
                true => Command::MeasureScrollPosition { call },
                false => Command::Measure { call },
            },
        });
        f64::from(call)
    });
    // `ref.evaluate(script)`: answered likewise (`timeout` in ms, 0: the
    // default).
    let s = shared.clone();
    module.func(
        "evaluateScript",
        move |id: f64, script: String, timeout: f64| -> f64 {
            let mut s = s.borrow_mut();
            let call = s.next_call();
            s.ops.push(Op::Evaluate {
                id: id as NodeId,
                call,
                script,
                timeout: match timeout > 0.0 {
                    true => Duration::from_secs_f64(timeout / 1000.0),
                    false => EvaluateOptions::default().timeout,
                },
            });
            f64::from(call)
        },
    )
}
