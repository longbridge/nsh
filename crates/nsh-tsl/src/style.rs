//! A host element's `style` as the runtime sends it: an object, or
//! (React Native style) an array of styles merged left to right, decoded
//! into the core's declarations as nsh-js's `protocol::decode_style` does:
//! plain values through [`StylePatch::set`], and the forms CSS's strings
//! cannot hold (a `transform` list, `translate` / `scale` / `rotate` as
//! `[x, y]` or animated values, shadows as layers, animated values of the
//! properties the core animates natively). An animated value crosses as
//! `{ "__av": id }` (the fields of an `AnimatedNode`, `runtime/animated.ts`).

use nsh_core::{
    Style, StyleDecl, StyleError, StylePatch, StyleValue, TransformKind, TransformProperty,
    animation::{AnimationProp, NodeId},
};

use crate::value::{Kind, PropValue, refuse};

/// Style `value` decoded: the resolved style and its declarations; what it
/// could not take goes to `warn`.
pub(crate) fn decode<V: PropValue>(
    value: &V,
    warn: &mut dyn FnMut(String),
) -> (Box<Style>, StylePatch) {
    let mut style = Box::<Style>::default();
    let mut patch = StylePatch::default();
    let mut entries = Vec::new();
    entries_of(value, &mut entries, 0);
    // By name: a shorthand before its longhands (`margin`, `marginTop`),
    // whatever order the object has them in (a typed one's is its type's).
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (key, value) in entries {
        decode_entry(&key, &value, &mut style, &mut patch, warn);
    }
    (style, patch)
}

/// Styles nested deeper are refused (one holding itself).
const MAX_DEPTH: u32 = 64;

/// The properties of a style: an object's, or an array's styles' (falsy
/// items skipped), a later style's value replacing an earlier one's.
fn entries_of<V: PropValue>(value: &V, out: &mut Vec<(String, V)>, depth: u32) {
    match value.kind() {
        Kind::List if depth > MAX_DEPTH => {
            refuse(ts_lite::HostError::type_error(
                "nsh: styles nested too deeply",
            ));
        }
        Kind::List => {
            for item in value.list() {
                entries_of(&item, out, depth + 1);
            }
        }
        Kind::Object => {
            // (Those of this object differ from each other.)
            let earlier = out.len();
            value.each(
                &mut |key, v| match out[..earlier].iter_mut().find(|(k, _)| k == key) {
                    Some(entry) => entry.1 = v,
                    None => out.push((key.to_owned(), v)),
                },
            );
        }
        _ => {}
    }
}

fn decode_entry<V: PropValue>(
    key: &str,
    value: &V,
    style: &mut Style,
    patch: &mut StylePatch,
    warn: &mut dyn FnMut(String),
) {
    // Left out, as nsh-tsl always has (an `undefined` is never sent).
    let kind = value.kind();
    if matches!(kind, Kind::Null) {
        return;
    }
    let list = matches!(kind, Kind::List);
    if list && (key == "boxShadow" || key == "textShadow") {
        // The structured form: the same layers as the string's.
        match shadow_list(key, &value.list()) {
            Ok(css) => {
                if let Err(e) = patch.set(style, key, StyleValue::Str(&css)) {
                    warn(format!("style `{key}`: {e:?}"));
                }
            }
            Err(message) => warn(format!("style `{key}`: {message}")),
        }
        return;
    }
    if list && key == "transform" {
        decode_transform_list(&value.list(), style, patch, warn);
        return;
    }
    if let Some((property, axes)) = transform_property(key) {
        // `[x, y]`, or an animated value: the forms CSS's string cannot hold.
        let steps = if list {
            match transform_axes(key, &value.list(), axes, warn) {
                Some(steps) => Some(steps),
                None => return,
            }
        } else {
            value
                .animated()
                .map(|node| vec![(axes[0], axes[0].identity(), Some(node))])
        };
        if let Some(steps) = steps {
            let decl = StyleDecl::SetTransform(property, steps.into());
            if patch.push(style, decl).is_err() {
                warn(format!(
                    "too many transforms (at most {})",
                    nsh_core::MAX_TRANSFORMS
                ));
            }
            return;
        }
    }
    if list && (key == "fontVariant" || key == "transformOrigin") {
        // Arrays of names / coordinates: the string form.
        let words: Vec<String> = value
            .list()
            .iter()
            .filter_map(|item| match item.kind() {
                Kind::Number(n) => Some(format!("{n}px")),
                Kind::Str(s) => Some(s.into_owned()),
                _ => None,
            })
            .collect();
        let joined = words.join(" ");
        if let Err(e) = patch.set(style, key, StyleValue::Str(&joined)) {
            warn(format!("style `{key}`: {e:?}"));
        }
        return;
    }
    if let Some(node) = value.animated() {
        match AnimationProp::from_name(key) {
            Some(prop) => {
                let _ = patch.push(style, StyleDecl::Animated(prop, node));
            }
            None => warn(format!("style `{key}` cannot be animated natively")),
        }
        return;
    }
    let v = match &kind {
        Kind::Number(n) => StyleValue::Number(*n as f32),
        Kind::Str(s) => StyleValue::Str(s),
        _ => {
            warn(format!("style `{key}`: unsupported value type"));
            return;
        }
    };
    match patch.set(style, key, v) {
        Ok(()) => {}
        Err(StyleError::UnknownProperty) => warn(format!("unsupported style property `{key}`")),
        Err(StyleError::InvalidValue) => warn(format!("invalid value for style `{key}`: {v:?}")),
    }
}

/// `boxShadow` / `textShadow` as a list of layers (`{ x, y, blur, spread,
/// color, inset }`; a text shadow has no spread and no inset), written as
/// the CSS the string form takes. A field of the wrong kind drops the
/// whole value.
fn shadow_list<V: PropValue>(key: &str, layers: &[V]) -> Result<String, String> {
    let boxed = key == "boxShadow";
    let mut out = Vec::new();
    for layer in layers {
        if !matches!(layer.kind(), Kind::Object) {
            return Err("a layer is an object".to_owned());
        }
        let (mut x, mut y, mut blur, mut spread) = (None, None, 0.0, 0.0);
        let (mut color, mut inset) = (None, false);
        let mut fields = Vec::new();
        layer.each(&mut |field, value| fields.push((field.to_owned(), value)));
        for (field, value) in &fields {
            let length = || {
                if value.animated().is_some() {
                    return Err(format!("`{field}` cannot be animated natively"));
                }
                value
                    .number()
                    .map(|n| n as f32)
                    .ok_or_else(|| format!("`{field}` is a number"))
            };
            match field.as_str() {
                "x" => x = Some(length()?),
                "y" => y = Some(length()?),
                "blur" => blur = length()?.max(0.0),
                "spread" if boxed => spread = length()?,
                "color" => match value.kind() {
                    Kind::Str(c) => color = Some(c.into_owned()),
                    _ => return Err("`color` is a color string".to_owned()),
                },
                "inset" if boxed => match value.kind() {
                    Kind::Bool(b) => inset = b,
                    _ => return Err("`inset` is a boolean".to_owned()),
                },
                _ => return Err(format!("unsupported field `{field}`")),
            }
        }
        let (Some(x), Some(y)) = (x, y) else {
            return Err("a layer needs `x` and `y`".to_owned());
        };
        let mut css = String::new();
        if inset {
            css.push_str("inset ");
        }
        css.push_str(&format!("{x}px {y}px {blur}px"));
        if boxed {
            css.push_str(&format!(" {spread}px"));
        }
        if let Some(color) = color {
            css.push(' ');
            css.push_str(&color);
        }
        out.push(css);
    }
    Ok(if out.is_empty() {
        "none".to_owned()
    } else {
        out.join(", ")
    })
}

/// The transform property `key` names that takes `[x, y]` or an animated
/// value, and the steps of its axes (an animated value alone is the
/// first's).
fn transform_property(key: &str) -> Option<(TransformProperty, [TransformKind; 2])> {
    use TransformKind as K;
    Some(match key {
        "translate" => (TransformProperty::Translate, [K::TranslateX, K::TranslateY]),
        "rotate" => (TransformProperty::Rotate, [K::Rotate, K::Rotate]),
        "scale" => (TransformProperty::Scale, [K::Scale, K::ScaleY]),
        _ => return None,
    })
}

/// Transform steps, each driven by an animated value when it has one.
type TransformSteps = Vec<(TransformKind, f32, Option<NodeId>)>;

/// `translate: [x, y]` / `scale: [x, y]`: numbers, CSS strings or animated
/// values per axis (`translate: [x]` is x alone, `scale: [k]` both).
fn transform_axes<V: PropValue>(
    key: &str,
    items: &[V],
    axes: [TransformKind; 2],
    warn: &mut dyn FnMut(String),
) -> Option<TransformSteps> {
    let translate = key == "translate";
    let len = items.len();
    if key == "rotate" || !(1..=2).contains(&len) {
        warn(format!("style `{key}` takes one value, or `[x, y]`"));
        return None;
    }
    let mut steps = Vec::with_capacity(len);
    for (i, item) in items.iter().enumerate() {
        let kind = match (translate, i, len) {
            (true, 0, _) => TransformKind::TranslateX,
            (true, _, _) => TransformKind::TranslateY,
            (false, 0, 1) => TransformKind::Scale,
            (false, 0, _) => TransformKind::ScaleX,
            (false, _, _) => axes[1],
        };
        if let Some(node) = item.animated() {
            steps.push((kind, kind.identity(), Some(node)));
            continue;
        }
        let step = match item.kind() {
            Kind::Number(n) => Some((kind, n as f32)),
            Kind::Str(s) if translate => {
                nsh_core::translation(i == 1, &s).map(|op| (op.kind, op.value))
            }
            Kind::Str(s) => {
                let s = s.trim();
                match s.strip_suffix('%') {
                    Some(p) => p.trim().parse::<f32>().ok().map(|p| p / 100.0),
                    None => s.parse().ok(),
                }
                .map(|v| (kind, v))
            }
            _ => None,
        };
        match step {
            Some((kind, value)) => steps.push((kind, value, None)),
            None => {
                // As CSS drops a declaration with an invalid value: the
                // property stays as it was.
                warn(format!("invalid value in style `{key}`"));
                return None;
            }
        }
    }
    Some(steps)
}

/// `transform: [{ perspective: 800 }, { rotateY: animatedValue }]`: steps
/// whose amounts may be animated values, in `transform`'s place.
fn decode_transform_list<V: PropValue>(
    items: &[V],
    style: &mut Style,
    patch: &mut StylePatch,
    warn: &mut dyn FnMut(String),
) {
    let mut steps = Vec::new();
    for item in items {
        item.each(&mut |key, value| {
            let Some(kind) = TransformKind::parse(key) else {
                warn(format!("unsupported transform `{key}`"));
                return;
            };
            // Animated entries keep their place in the list; the animated
            // value replaces the placeholder amount.
            let (amount, node) = match value.animated() {
                Some(node) => (Some(kind.identity()), Some(node)),
                None => (
                    match value.kind() {
                        Kind::Str(s) if kind.is_angle() => parse_angle(&s),
                        Kind::Str(s) => s.trim().parse().ok(),
                        Kind::Number(n) => Some(n as f32),
                        _ => None,
                    },
                    None,
                ),
            };
            match amount {
                Some(amount) => steps.push((kind, amount, node)),
                None => warn(format!("invalid transform `{key}`")),
            }
        });
    }
    let decl = StyleDecl::SetTransform(TransformProperty::Transform, steps.into());
    if patch.push(style, decl).is_err() {
        warn(format!(
            "too many transforms (at most {})",
            nsh_core::MAX_TRANSFORMS
        ));
    }
}

/// `"45deg"` / `"0.5rad"` -> degrees.
fn parse_angle(s: &str) -> Option<f32> {
    let s = s.trim();
    if let Some(deg) = s.strip_suffix("deg") {
        deg.trim().parse().ok()
    } else if let Some(rad) = s.strip_suffix("rad") {
        rad.trim().parse::<f32>().ok().map(f32::to_degrees)
    } else {
        s.parse().ok()
    }
}
