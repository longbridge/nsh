//! Restricted CSS arithmetic, sharing the theme number parser without its
//! permissive mixed dimensions, variable resolution or comparison functions.

use crate::element::tokens::{NumberKind, arithmetic};

/// Evaluates an entire `calc(...)` length, converting px/rem/pt to pixels.
/// Callers resolve variables and enforce property-specific ranges.
pub(crate) fn length(value: &str, rem: f32) -> Option<f32> {
    let value = value.trim();
    if !value.starts_with("calc(") {
        return None;
    }
    let n = arithmetic(value, rem)?;
    (n.kind == NumberKind::Length).then_some(if n.value == 0.0 { 0.0 } else { n.value })
}

/// Evaluates an entire CSS number or unitless `pow(...)` / `calc(...)`.
pub(crate) fn number(value: &str) -> Option<f32> {
    let n = arithmetic(value.trim(), 16.0)?;
    (n.kind == NumberKind::Unitless).then_some(if n.value == 0.0 { 0.0 } else { n.value })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_arithmetic() {
        for (expression, expected) in [
            ("calc(10px)", 10.0),
            ("calc((1rem + 6pt) * pow(2, 2) / 3)", 32.0),
            ("calc(1e1PX+2px*3)", 16.0),
            ("calc(calc(10px+4px))", 14.0),
            (
                "calc(60px * (1 - pow(0.5, 1 / 2)) / (1 - pow(0.5, 1 / pow(2, 2))))",
                110.45378,
            ),
            ("calc(2px-10px)", -8.0),
        ] {
            let actual = length(expression, 16.0).unwrap();
            assert!((actual - expected).abs() < 0.0001, "{expression}: {actual}");
        }
        assert_eq!(length("calc(1rem*2)", 20.0), Some(40.0));
        assert_eq!(length("calc(-0px)", 16.0), Some(0.0));
        for (expression, expected) in [
            ("+.5e1", 5.0),
            ("pow(2, 2)", 4.0),
            ("pow(-2, 3)", -8.0),
            ("calc(1+2*3)", 7.0),
            ("calc((1+2)*3)", 9.0),
            ("calc(pow(2,2)/2)", 2.0),
        ] {
            assert_eq!(number(expression), Some(expected), "{expression}");
        }
    }

    #[test]
    fn rejects_invalid_arithmetic() {
        for expression in [
            "10px",
            "calc(2*4)",
            "calc(10px*2px)",
            "calc(10px/2px)",
            "calc(2/10px)",
            "calc(10px+2)",
            "calc(100%-2px)",
            "calc(10em)",
            "calc(10px/0)",
            "calc(1e38px*10)",
            "calc(10px -4px)",
            "calc(10px- 4px)",
            "calc(10px*pow(-2,0.5))",
            "calc(10px*pow(0,-1))",
            "calc(10px*pow(2px,2))",
            "calc(10px*pow(2,2px))",
            "calc(10px*pow(2))",
            "calc(10px*pow(2,2,2))",
            "calc(10px*pow(1e20,2))",
            "calc(10px*var(--x))",
            "calc(min(1px,2px))",
            "calc()",
            "calc(10px))",
            "calc(10px)junk",
            "calc(10px+)",
        ] {
            assert_eq!(length(expression, 16.0), None, "{expression}");
        }
        for expression in [
            "NaN",
            "inf",
            "1e100",
            "1.",
            "1+2",
            "(2)",
            "2px",
            "20%",
            "calc(2px)",
            "calc(2px/1px)",
            "calc(1/0)",
            "pow(-2,.5)",
            "pow(0,-1)",
            "pow(2,2)junk",
            "pow(2,,2)",
            "pow(2,2,2)",
            "min(1,2)",
            "var(--x)",
        ] {
            assert_eq!(number(expression), None, "{expression}");
        }
        assert_eq!(length("calc(1rem)", f32::INFINITY), None);
    }

    #[test]
    fn bounded_work() {
        let deep = format!("calc({}1px{})", "(".repeat(32), ")".repeat(32));
        assert_eq!(length(&deep, 16.0), None);
        let wide = format!("calc(1px{})", "+1px".repeat(512));
        assert_eq!(length(&wide, 16.0), None);
        let long = format!("calc(1px{})", " ".repeat(4096));
        assert_eq!(length(&long, 16.0), None);
    }
}
