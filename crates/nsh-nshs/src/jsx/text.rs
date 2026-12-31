//! The text of generated code: literals, keys, constants.

use nshs::{
    diagnostics::{Span, names::MemberName},
    syntax::ast::*,
};

/// A string literal.
pub(super) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// An object key: bare when it is an identifier, quoted otherwise.
pub(super) fn key(name: &str) -> String {
    let ident = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if ident { name.to_owned() } else { quote(name) }
}

pub(super) fn number(value: f64) -> String {
    format!("{value}")
}

/// The literal of constant expression `e` (literals, arrays and plain
/// objects of them), written afresh. `None` for anything else.
pub(super) fn constant(e: &Expr) -> Option<String> {
    Some(match &e.kind {
        ExprKind::Str(s) => quote(s),
        ExprKind::Number { value, .. } if value.is_finite() => number(*value),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Null => "null".to_owned(),
        ExprKind::Template { quasis, exprs } if exprs.is_empty() => {
            quote(quasis.first().map_or("", String::as_str))
        }
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => match &expr.kind {
            ExprKind::Number { value, .. } if value.is_finite() => number(-value),
            _ => return None,
        },
        ExprKind::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(constant(item)?);
            }
            format!("[{}]", out.join(", "))
        }
        ExprKind::Object(props) => {
            let mut entries = Vec::with_capacity(props.len());
            for (k, v) in props {
                let name = k.name.as_str();
                if name == "__proto__" || name == "..." || name.is_accessor() {
                    return None;
                }
                entries.push(format!("{}: {}", key(name), constant(v)?));
            }
            format!("{{ {} }}", entries.join(", "))
        }
        _ => return None,
    })
}

/// Several values are an array, one is itself.
pub(super) fn one_or_array<T: AsRef<str>>(values: &[T]) -> String {
    let values: Vec<&str> = values.iter().map(AsRef::as_ref).collect();
    match values.as_slice() {
        [one] => (*one).to_owned(),
        many => format!("[{}]", many.join(", ")),
    }
}

pub(super) fn is_jsx_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// Whether cleaned JSX text is only spacing.
pub(super) fn is_spacing(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' ' | b'\t'))
}

/// The part of `span` (`raw`'s) without the JSX whitespace around it.
pub(super) fn trimmed_span(span: Span, raw: &str) -> Span {
    if (span.end - span.start) as usize != raw.len() {
        return span;
    }
    let trimmed_start = raw.trim_start_matches(is_jsx_whitespace);
    if trimmed_start.is_empty() {
        return span;
    }
    let lead = (raw.len() - trimmed_start.len()) as u32;
    let trimmed = trimmed_start.trim_end_matches(is_jsx_whitespace);
    Span::new(
        span.file,
        span.start + lead,
        span.start + lead + trimmed.len() as u32,
    )
}
