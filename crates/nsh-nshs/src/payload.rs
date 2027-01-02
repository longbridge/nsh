//! Event payloads as JSON: the values nsh-js hands an event's handler
//! (`nsh-js/src/host.rs`, `payload_object` and its helpers), encoded for
//! the runtime's `JSON.parse`. The per-variant code mirrors nsh-js's so
//! the two can be compared; where nsh-js hands over something JSON cannot
//! hold, the closest JSON is noted `(not JSON: …)`.

use nsh_core::{
    EventKind, EventPayload, ImageData, PayloadValue, TouchPhase,
    geometry::{Bounds, Point, Points, Size},
    keymap::Modifiers,
};
use serde_json::{Map, Value, json};

/// The value the handler of event `kind` gets for `payload`, as nsh-js's
/// `Host::dispatch_event` makes it: the per-event shapes first, then
/// [`payload_json`]. `None` is `undefined`.
pub(crate) fn event_json(kind: EventKind, payload: &EventPayload) -> Option<Value> {
    match (kind, payload) {
        // `onChange({ value })`: the text, in one object as every event
        // (`api-naming.md` "Payloads").
        (EventKind::ChangeText, EventPayload::Text { text, .. }) => Some(json!({ "value": text })),
        (_, EventPayload::Value(value)) => Some(payload_value(value)),
        // `onContentSizeChange({ size })`.
        (EventKind::ContentSizeChange, EventPayload::Map(fields)) => {
            Some(json!({ "size": map_object(fields) }))
        }
        // Presses always pass their event: where the backend does not know
        // the pointer (a keyboard or assistive technology activation), at
        // the view's origin with no clicks, as the DOM's `detail` of 0.
        (
            EventKind::Press | EventKind::LongPress | EventKind::PressDown | EventKind::PressUp,
            EventPayload::None,
        ) => payload_json(&EventPayload::Press(nsh_core::PressEvent::default())),
        // A selectable view's `onSelectionChange`: the ends of the
        // selection in the list items, each `{ key, offset }`.
        (EventKind::SelectionChange, EventPayload::Map(fields))
            if fields.iter().any(|(k, _)| *k == "text") =>
        {
            Some(text_selection(fields))
        }
        // A video's `onLoad`: `{ duration, size }` of the platforms'
        // `duration`, `width` and `height`.
        (EventKind::Load, EventPayload::Map(fields))
            if fields.iter().any(|(k, _)| *k == "duration") =>
        {
            Some(video_load(fields))
        }
        // `onCompositionChange({ composing, text })`: backend-only sink
        // fields (such as macOS's marked-text offset) stay internal.
        (EventKind::CompositionChange, EventPayload::Map(fields)) => {
            Some(composition_change(fields))
        }
        (_, EventPayload::Drag(drag)) => Some(drag_object(kind, drag)),
        _ => payload_json(payload),
    }
}

/// The JS value nsh-js makes of `payload` (`payload_object`), as JSON;
/// `None` for `undefined` (no payload, a window's event).
pub(crate) fn payload_json(payload: &EventPayload) -> Option<Value> {
    // Payloads that are not an object of their own fields return before
    // one is made.
    let mut obj = match payload {
        EventPayload::None => return None,
        EventPayload::Value(value) => return Some(payload_value(value)),
        EventPayload::Map(fields) => return Some(map_object(fields)),
        // Handled natively in nsh-js (`crate::window`).
        EventPayload::Window(_) => return None,
        EventPayload::Json(value) => return Some(value.clone()),
        EventPayload::Drag(drag) => return Some(drag_object(EventKind::Drop, drag)),
        _ => Map::new(),
    };
    match payload {
        // Returned above.
        EventPayload::None
        | EventPayload::Value(_)
        | EventPayload::Map(_)
        | EventPayload::Window(_)
        | EventPayload::Json(_)
        | EventPayload::Drag(_) => {}
        EventPayload::Press(nsh_core::PressEvent {
            position,
            page_position,
            modifiers,
            clicks,
        }) => {
            obj.insert("position".into(), point_object(*position));
            obj.insert("pagePosition".into(), point_object(*page_position));
            obj.insert("modifiers".into(), modifiers_object(modifiers));
            obj.insert("clickCount".into(), json!(clicks));
        }
        EventPayload::Mouse(e) => {
            obj.insert("position".into(), point_object(e.position));
            obj.insert("pagePosition".into(), point_object(e.page_position));
            obj.insert("modifiers".into(), modifiers_object(&e.modifiers));
            // `null` with no button down, as declared.
            obj.insert(
                "pressedButton".into(),
                e.pressed_button.map_or(Value::Null, |b| json!(b.name())),
            );
            // The button that changed here (`onMouseDown`'s, `onMouseUp`'s), or
            // `null` on a move.
            obj.insert(
                "button".into(),
                e.button.map_or(Value::Null, |b| json!(b.name())),
            );
            obj.insert("pointerType".into(), json!(e.pointer_type.name()));
            obj.insert("pressure".into(), json!(e.pressure));
            obj.insert("tiltX".into(), json!(e.tilt_x));
            obj.insert("tiltY".into(), json!(e.tilt_y));
        }
        EventPayload::AuxClick(e) => {
            obj.insert("position".into(), point_object(e.position));
            obj.insert("pagePosition".into(), point_object(e.page_position));
            obj.insert("modifiers".into(), modifiers_object(&e.modifiers));
            obj.insert("button".into(), json!(e.button.name()));
            if let Some(native_button) = e.button.native_button() {
                obj.insert("nativeButton".into(), json!(native_button));
            }
        }
        EventPayload::Key(event) => {
            obj.insert("key".into(), json!(event.key.as_str()));
            obj.insert("code".into(), json!(event.code.as_str()));
            obj.insert("modifiers".into(), modifiers_object(&event.modifiers));
            obj.insert("repeat".into(), json!(event.repeat));
            obj.insert("defaultPrevented".into(), json!(event.default_prevented));
            obj.insert("timestamp".into(), json!(event.timestamp));
            obj.insert("cancelled".into(), json!(event.cancelled));
            obj.insert("isComposing".into(), json!(event.is_composing));
        }
        EventPayload::Wheel(e) => {
            obj.insert("position".into(), point_object(e.position));
            obj.insert("pagePosition".into(), point_object(e.page_position));
            let (x, y) = e.delta.xy();
            obj.insert("delta".into(), json!({ "x": x, "y": y }));
            obj.insert("deltaMode".into(), json!(e.delta.mode_name()));
            obj.insert("modifiers".into(), modifiers_object(&e.modifiers));
        }
        EventPayload::Pinch(e) => {
            obj.insert("position".into(), point_object(e.position));
            obj.insert("pagePosition".into(), point_object(e.page_position));
            obj.insert("delta".into(), json!(e.delta.0));
            obj.insert("phase".into(), json!(e.phase.name()));
            obj.insert("modifiers".into(), modifiers_object(&e.modifiers));
        }
        EventPayload::ContextMenu(e) => {
            obj.insert("position".into(), point_object(e.position));
            obj.insert("pagePosition".into(), point_object(e.page_position));
            obj.insert("modifiers".into(), modifiers_object(&e.modifiers));
            // `null` when no pointer asked, as declared.
            obj.insert(
                "pointerType".into(),
                e.pointer_type.map_or(Value::Null, |p| json!(p.name())),
            );
        }
        EventPayload::FileDrop(uris) | EventPayload::FileDropAt { uris, .. } => {
            let types: Vec<Value> = uris
                .iter()
                .map(|uri| json!(nsh_core::platform::file_mime_type(uri)))
                .collect();
            obj.insert("uris".into(), json!(uris));
            obj.insert("mimeTypes".into(), Value::Array(types));
            // Contents come only where there are no paths (the Web, macOS
            // file promises).
            obj.insert("files".into(), json!([]));
            obj.insert("links".into(), json!([]));
            let modifiers = match payload {
                EventPayload::FileDropAt {
                    page_position,
                    modifiers,
                    ..
                } => {
                    obj.insert("pagePosition".into(), point_object(*page_position));
                    *modifiers
                }
                _ => {
                    obj.insert("allowedEffects".into(), allowed_effects(&[]));
                    Default::default()
                }
            };
            obj.insert("modifiers".into(), modifiers_object(&modifiers));
        }
        // `PickedFile`s: each read one's `File` holds the dropped bytes.
        EventPayload::FileContents(drop) => {
            let mut types: Vec<Value> = drop
                .uris
                .iter()
                .map(|uri| json!(nsh_core::platform::file_mime_type(uri)))
                .collect();
            types.extend(drop.mime_types.iter().map(|mime| json!(mime)));
            obj.insert("uris".into(), json!(drop.uris));
            obj.insert("mimeTypes".into(), Value::Array(types));
            obj.insert("links".into(), json!(drop.links));
            let files: Vec<Value> = drop
                .files
                .iter()
                .map(|file| {
                    let mut entry = Map::new();
                    if file.status == nsh_core::picker::PickedStatus::TooLarge {
                        entry.insert("file".into(), Value::Null);
                        entry.insert("status".into(), json!("tooLarge"));
                    } else {
                        let modified = file
                            .last_modified
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map_or_else(now_ms, |d| d.as_millis() as f64);
                        entry.insert(
                            "file".into(),
                            file_object(&file.name, &file.mime, file.data.bytes().len(), modified),
                        );
                        entry.insert("status".into(), json!("read"));
                    }
                    entry.insert("name".into(), json!(file.name));
                    entry.insert("type".into(), json!(file.mime));
                    entry.insert("size".into(), json!(file.len as f64));
                    Value::Object(entry)
                })
                .collect();
            obj.insert("files".into(), Value::Array(files));
            match drop.page_position {
                Some(at) => obj.insert("pagePosition".into(), point_object(at)),
                None => obj.insert(
                    "allowedEffects".into(),
                    allowed_effects(&drop.allowed_effects),
                ),
            };
            obj.insert("modifiers".into(), modifiers_object(&drop.modifiers));
        }
        EventPayload::TextDrop(drop) => {
            obj.insert("text".into(), json!(drop.text));
            obj.insert("html".into(), json!(drop.html));
            obj.insert("pagePosition".into(), point_object(drop.page_position));
        }
        // Each file is a `File` over the pasted bytes.
        EventPayload::Paste(paste) => {
            obj.insert("text".into(), json!(paste.text));
            obj.insert("html".into(), json!(paste.html));
            let files: Vec<Value> = paste
                .files
                .iter()
                .map(|file| file_object(&file.name, &file.mime, file.data.len(), now_ms()))
                .collect();
            obj.insert("files".into(), Value::Array(files));
            let too_large: Vec<Value> = paste
                .too_large
                .iter()
                .map(
                    |file| json!({ "name": file.name, "type": file.mime, "size": file.len as f64 }),
                )
                .collect();
            obj.insert("tooLarge".into(), Value::Array(too_large));
            obj.insert("uris".into(), json!(paste.uris));
        }
        // The core answers picks; JS never gets their files this way.
        EventPayload::Picked { id, .. } => {
            obj.insert("id".into(), json!(id));
        }
        // The core answers these too.
        EventPayload::FileRequest { id, .. } => {
            obj.insert("id".into(), json!(id));
        }
        // And offscreen canvas renders.
        EventPayload::CanvasImage { id, .. } => {
            obj.insert("id".into(), json!(id));
        }
        // And sounds' and players' events (their objects' listeners).
        EventPayload::Audio { id, .. } => {
            obj.insert("id".into(), json!(id));
        }
        EventPayload::Native { name, data } => {
            obj.insert("name".into(), json!(&**name));
            obj.insert("data".into(), data.clone());
        }
        EventPayload::TextLayout(lines) => {
            let list: Vec<Value> = lines
                .iter()
                .map(|l| {
                    let bounds = Bounds {
                        origin: nsh_core::geometry::point(l.x, l.y),
                        size: Size::new(l.width, l.height),
                    };
                    json!({
                        "text": l.text,
                        "bounds": bounds_object(bounds),
                        "ascender": l.ascender.0,
                        "descender": l.descender.0,
                        "capHeight": l.cap_height.0,
                        "xHeight": l.x_height.0,
                    })
                })
                .collect();
            obj.insert("lines".into(), Value::Array(list));
        }
        EventPayload::Layout(frame) => {
            obj.insert("bounds".into(), bounds_object(*frame));
        }
        EventPayload::Pan {
            origin,
            translation,
            velocity_x,
            velocity_y,
            value_x,
            value_y,
        }
        | EventPayload::PanCancelled {
            origin,
            translation,
            velocity_x,
            velocity_y,
            value_x,
            value_y,
        } => {
            obj.insert(
                "cancelled".into(),
                json!(matches!(payload, EventPayload::PanCancelled { .. })),
            );
            obj.insert("origin".into(), point_object(*origin));
            obj.insert("translation".into(), point_object(*translation));
            obj.insert(
                "velocity".into(),
                json!({ "x": velocity_x, "y": velocity_y }),
            );
            // The bound values, those of the axes `pan` binds.
            if value_x.is_some() || value_y.is_some() {
                let mut value = Map::new();
                if let Some(v) = value_x {
                    value.insert("x".into(), json!(v.0));
                }
                if let Some(v) = value_y {
                    value.insert("y".into(), json!(v.0));
                }
                obj.insert("value".into(), Value::Object(value));
            }
        }
        EventPayload::Scroll(offset) => {
            obj.insert("offset".into(), point_object(*offset));
        }
        // The numbers JS always got (pixels are whole).
        EventPayload::Image(size) => {
            obj.insert(
                "size".into(),
                json!({ "width": size.width.0 as f32, "height": size.height.0 as f32 }),
            );
        }
        EventPayload::Error { message } => {
            obj.insert("message".into(), json!(message));
        }
        EventPayload::Text { text, .. } => {
            obj.insert("text".into(), json!(text));
        }
        EventPayload::Touch(touch) => {
            obj.insert(
                "phase".into(),
                json!(match touch.phase {
                    TouchPhase::Start => "start",
                    TouchPhase::Move => "move",
                    TouchPhase::End => "end",
                    TouchPhase::Cancel => "cancel",
                }),
            );
            obj.insert("timestamp".into(), json!(touch.timestamp));
            obj.insert("modifiers".into(), modifiers_object(&touch.modifiers));
            if let Some(id) = touch.activated {
                obj.insert("activated".into(), json!(id));
            }
            let points: Vec<Value> = touch
                .points
                .iter()
                .map(|p| {
                    let coalesced: Vec<Value> = p
                        .coalesced
                        .iter()
                        .map(|c| {
                            json!({
                                "pageX": c.page.x.0,
                                "pageY": c.page.y.0,
                                "locationX": c.location.x.0,
                                "locationY": c.location.y.0,
                                "pressure": c.pressure,
                                "tiltX": c.tilt_x,
                                "tiltY": c.tilt_y,
                                "timestamp": c.timestamp,
                            })
                        })
                        .collect();
                    json!({
                        "identifier": p.id,
                        "target": p.target,
                        "path": p.path,
                        "pageX": p.page.x.0,
                        "pageY": p.page.y.0,
                        "locationX": p.location.x.0,
                        "locationY": p.location.y.0,
                        "changed": p.changed,
                        "pointerType": p.pointer_type.name(),
                        "pressure": p.pressure,
                        "tiltX": p.tilt_x,
                        "tiltY": p.tilt_y,
                        "eraser": p.eraser,
                        "barrel": p.barrel,
                        "coalesced": coalesced,
                        "timestamp": touch.timestamp,
                    })
                })
                .collect();
            obj.insert("points".into(), Value::Array(points));
        }
    }
    Some(Value::Object(obj))
}

/// A drop destination's drag event (`onDragEnter` to `onDrop`):
/// `{ value }`, with where the pointer is in it for `onDragOver` and
/// `onDrop` (`x`, `y`, `width`, `height`). The value is the JSON the app
/// dragged; absent (`undefined`) for a Rust one.
fn drag_object(kind: EventKind, drag: &nsh_core::DragEvent) -> Value {
    let mut obj = Map::new();
    if let Some(json) = drag.value.json() {
        obj.insert("value".into(), json.clone());
    }
    if let EventKind::DragOver | EventKind::Drop = kind {
        obj.insert("x".into(), json!(drag.position.x.0));
        obj.insert("y".into(), json!(drag.position.y.0));
        obj.insert("width".into(), json!(drag.size.width.0));
        obj.insert("height".into(), json!(drag.size.height.0));
    }
    Value::Object(obj)
}

/// An input's `onCompositionChange` payload: `{ composing, text }`.
fn composition_change(fields: &[(&'static str, PayloadValue)]) -> Value {
    let obj: Map<String, Value> = fields
        .iter()
        .filter(|(key, _)| matches!(*key, "composing" | "text"))
        .map(|(key, value)| ((*key).to_owned(), payload_value(value)))
        .collect();
    Value::Object(obj)
}

/// A video's `onLoad` payload: `{ duration, size: { width, height } }`.
fn video_load(fields: &[(&'static str, PayloadValue)]) -> Value {
    let mut obj = Map::new();
    let mut size = Map::new();
    for (key, value) in fields {
        match *key {
            "width" | "height" => size.insert((*key).to_owned(), payload_value(value)),
            _ => obj.insert((*key).to_owned(), payload_value(value)),
        };
    }
    obj.insert("size".into(), Value::Object(size));
    Value::Object(obj)
}

/// A selectable view's `onSelectionChange` event: the payload's fields,
/// the ends' keys and offsets ([`nsh_core::selection::ITEM_FIELDS`]) as
/// `anchor` and `focus` objects (`{ key, offset }`).
fn text_selection(fields: &[(&'static str, PayloadValue)]) -> Value {
    let ends = nsh_core::selection::ITEM_FIELDS;
    let mut obj = Map::new();
    let mut has_dragging = false;
    for (key, value) in fields {
        if !ends.iter().any(|(k, o)| key == k || key == o) {
            if *key == "dragging" {
                has_dragging = true;
            }
            obj.insert((*key).to_owned(), payload_value(value));
        }
    }
    if !has_dragging {
        obj.insert("dragging".into(), json!(false));
    }
    let field = |name: &str| fields.iter().find(|(k, _)| *k == name).map(|(_, v)| v);
    for ((key, offset), name) in ends.into_iter().zip(["anchor", "focus"]) {
        if let (Some(key), Some(offset)) = (field(key), field(offset)) {
            obj.insert(
                name.into(),
                json!({ "key": payload_value(key), "offset": payload_value(offset) }),
            );
        }
    }
    Value::Object(obj)
}

/// A map payload's fields as one object, in their order.
fn map_object(fields: &[(&'static str, PayloadValue)]) -> Value {
    let obj: Map<String, Value> = fields
        .iter()
        .map(|(key, value)| ((*key).to_owned(), payload_value(value)))
        .collect();
    Value::Object(obj)
}

/// What is known of a dropped or pasted file of `size` bytes: the runtime
/// makes a `File` of it, over the bytes [`files`] gives in this order.
fn file_object(name: &str, mime: &str, size: usize, last_modified: f64) -> Value {
    json!({
        "name": name,
        "type": mime,
        "size": size as f64,
        "lastModified": last_modified,
    })
}

/// The bytes of the files `payload` brings, in the order its value has them.
pub(crate) fn files(payload: &EventPayload) -> Vec<ImageData> {
    match payload {
        EventPayload::Paste(paste) => (paste.files.iter())
            .map(|file| file.data.clone().into())
            .collect(),
        EventPayload::FileContents(drop) => (drop.files.iter())
            .filter(|file| file.status != nsh_core::picker::PickedStatus::TooLarge)
            .map(|file| file.data.clone())
            .collect(),
        _ => Vec::new(),
    }
}

/// Milliseconds since the Unix epoch, as a `File`'s default `lastModified`.
fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

/// A `Point` (`{ x, y }`).
fn point_object(p: Point<Points>) -> Value {
    json!({ "x": p.x.0, "y": p.y.0 })
}

/// A `Size` (`{ width, height }`).
fn size_object(s: Size<Points>) -> Value {
    json!({ "width": s.width.0, "height": s.height.0 })
}

/// A `Bounds` (`{ origin, size }`).
fn bounds_object(b: Bounds<Points>) -> Value {
    json!({ "origin": point_object(b.origin), "size": size_object(b.size) })
}

/// `Modifiers` (`{ control, alt, shift, platform, altGraph }`, GPUI's
/// names), as nsh-js's `modifier_fields`.
fn modifiers_object(m: &Modifiers) -> Value {
    json!({
        "control": m.ctrl,
        "alt": m.alt,
        "shift": m.shift,
        "platform": m.cmd,
        "altGraph": m.alt_graph,
    })
}

/// `allowedEffects` of a file drag's entry: a copy where the platform says
/// nothing else.
fn allowed_effects(allowed: &[nsh_core::FileDropEffect]) -> Value {
    use nsh_core::{FileDropEffect, element::PropEnum};
    match allowed {
        [] => json!([FileDropEffect::Copy.js_name()]),
        allowed => allowed.iter().map(|effect| effect.js_name()).collect(),
    }
}

/// A payload value. (not JSON: a non-finite number becomes `null`.)
fn payload_value(value: &PayloadValue) -> Value {
    match value {
        PayloadValue::Number(n) => json!(n),
        PayloadValue::Bool(b) => json!(b),
        PayloadValue::Str(s) => json!(s),
        PayloadValue::Null => Value::Null,
        PayloadValue::Point(p) => point_object(*p),
        PayloadValue::Size(s) => size_object(*s),
        PayloadValue::Bounds(b) => bounds_object(*b),
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::{point, px};

    use super::*;

    #[test]
    fn press_with_a_position() {
        let press = nsh_core::PressEvent {
            position: point(px(3.0), px(4.0)),
            page_position: point(px(13.0), px(24.0)),
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            clicks: 2,
        };
        assert_eq!(
            payload_json(&EventPayload::Press(press)),
            Some(json!({
                "position": { "x": 3.0, "y": 4.0 },
                "pagePosition": { "x": 13.0, "y": 24.0 },
                "modifiers": {
                    "control": false,
                    "alt": false,
                    "shift": true,
                    "platform": false,
                    "altGraph": false,
                },
                "clickCount": 2,
            }))
        );
    }

    #[test]
    fn a_press_without_a_payload_gets_the_default_event() {
        let event = event_json(EventKind::Press, &EventPayload::None).unwrap();
        assert_eq!(event["clickCount"], json!(0));
        assert_eq!(event["position"], json!({ "x": 0.0, "y": 0.0 }));
        assert_eq!(event_json(EventKind::Layout, &EventPayload::None), None);
    }

    #[test]
    fn key() {
        let mut key = nsh_core::KeyEvent::default();
        key.key = "Enter".into();
        key.code = "Enter".into();
        key.repeat = true;
        let json = payload_json(&EventPayload::Key(key)).unwrap();
        assert_eq!(json["key"], json!("Enter"));
        assert_eq!(json["code"], json!("Enter"));
        assert_eq!(json["repeat"], json!(true));
        assert_eq!(json["modifiers"]["control"], json!(false));
        assert!(json["timestamp"].is_number());
        assert_eq!(json["cancelled"], json!(false));
        assert_eq!(json["isComposing"], json!(false));
    }

    #[test]
    fn bare_values_and_maps() {
        assert_eq!(
            payload_json(&EventPayload::Value(PayloadValue::Number(1.5))),
            Some(json!(1.5))
        );
        assert_eq!(
            payload_json(&EventPayload::Map(vec![
                ("closing", PayloadValue::Bool(true)),
                ("name", PayloadValue::Str("a".into())),
                ("at", PayloadValue::Point(point(px(1.0), px(2.0)))),
                ("none", PayloadValue::Null),
            ])),
            Some(json!({
                "closing": true,
                "name": "a",
                "at": { "x": 1.0, "y": 2.0 },
                "none": null,
            }))
        );
        assert_eq!(payload_json(&EventPayload::None), None);
    }

    #[test]
    fn a_file_drags_entry_says_what_the_source_allows_and_a_drop_does_not() {
        use nsh_core::{FileContents, FileDropEffect};
        let allowed = |payload: EventPayload| {
            payload_json(&payload).expect("an event object")["allowedEffects"].clone()
        };
        let contents = |allowed_effects, page_position| {
            let mut contents = FileContents::new(Vec::new(), Vec::new(), page_position);
            contents.allowed_effects = allowed_effects;
            EventPayload::FileContents(Box::new(contents))
        };
        let at = nsh_core::geometry::point(nsh_core::Points(1.0), nsh_core::Points(2.0));
        let both = || vec![FileDropEffect::Copy, FileDropEffect::Move];
        assert_eq!(allowed(contents(both(), None)), json!(["copy", "move"]));
        assert_eq!(allowed(contents(Vec::new(), None)), json!(["copy"]));
        assert_eq!(allowed(contents(both(), Some(at))), Value::Null);
    }
}
