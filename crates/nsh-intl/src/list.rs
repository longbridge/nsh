//! List formatting (`Intl.ListFormat`): a list joined with the language's
//! conjunction (`apples, oranges and pears`), disjunction (`tea or coffee`)
//! or unit separator (`10 m`), from CLDR's list patterns (`locale.rs`).
//! The output is a list of parts (`formatToParts`); `format` joins them.

use super::{
    Part,
    locale::{Joint, Lists},
};

/// What a list is joined with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Conjunction,
    Disjunction,
    Unit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Long,
    Short,
    Narrow,
}

/// Resolved options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub kind: Type,
    pub style: Style,
}

impl Format {
    fn patterns<'a>(&self, lists: &'a Lists) -> &'a Joint {
        let patterns = match self.kind {
            Type::Conjunction => &lists.conjunction,
            Type::Disjunction => &lists.disjunction,
            Type::Unit => &lists.unit,
        };
        match self.style {
            Style::Long => &patterns.long,
            Style::Short => &patterns.short,
            Style::Narrow => &patterns.narrow,
        }
    }
}

/// The separator of a pattern (`{0}` and `{1}` are the items).
fn separator(pattern: &str) -> &str {
    pattern
        .strip_prefix("{0}")
        .and_then(|p| p.strip_suffix("{1}"))
        .unwrap_or(pattern)
}

/// The separator of `pattern` before the item `next`. Spanish writes `e` for
/// `y` before an `i` sound and `u` for `o` before an `o` sound; CLDR's
/// patterns have only `y` and `o`, and ICU makes the change in code.
fn separator_before<'a>(pattern: &'a str, next: &str, lists: &Lists) -> &'a str {
    let separator = separator(pattern);
    if !lists.spanish {
        return separator;
    }
    match separator {
        " y " if starts_with_i_sound(next) => " e ",
        " o " if starts_with_o_sound(next) => " u ",
        _ => separator,
    }
}

/// `i…` and `hi…` (`hijos`), but not the diphthongs `hia…` and `hie…`
/// (`hielo`): ICU's `shouldChangeToE`.
fn starts_with_i_sound(text: &str) -> bool {
    match text.as_bytes() {
        [b'i' | b'I', ..] => true,
        [b'h' | b'H', b'i' | b'I', rest @ ..] => !matches!(rest, [b'a' | b'A' | b'e' | b'E', ..]),
        _ => false,
    }
}

/// `o…`, `ho…`, and the numbers read so: `8…` (`ocho`) and `11` (`once`):
/// ICU's `shouldChangeToU`.
fn starts_with_o_sound(text: &str) -> bool {
    matches!(
        text.as_bytes(),
        [b'o' | b'O' | b'8', ..]
            | [b'h' | b'H', b'o' | b'O', ..]
            | [b'1', b'1']
            | [b'1', b'1', b' ', ..]
    )
}

/// `items`, joined as `format` asks.
pub fn format(items: &[String], format: &Format, lists: &Lists) -> Vec<Part> {
    let patterns = format.patterns(lists);
    let element = |s: &str| Part {
        kind: "element",
        value: s.to_owned(),
    };
    let literal = |s: &str| Part {
        kind: "literal",
        value: s.to_owned(),
    };
    match items {
        [] => Vec::new(),
        [one] => vec![element(one)],
        [first, second] => vec![
            element(first),
            literal(separator_before(&patterns.pair, second, lists)),
            element(second),
        ],
        [first, second, rest @ ..] => {
            let mut parts = vec![
                element(first),
                literal(separator(&patterns.start)),
                element(second),
            ];
            let last = rest.len() - 1;
            let middle = separator(&patterns.middle);
            for item in &rest[..last] {
                parts.push(literal(middle));
                parts.push(element(item));
            }
            let last = &rest[last];
            parts.push(literal(separator_before(&patterns.end, last, lists)));
            parts.push(element(last));
            parts
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale;

    fn joint(list: &[&str], kind: Type, style: Style, lang: &str) -> String {
        let locale = locale::resolve(&[lang.to_owned()], "en-US");
        let items: Vec<String> = list.iter().map(|s| (*s).to_owned()).collect();
        let format = Format { kind, style };
        super::format(&items, &format, &locale.lists)
            .iter()
            .map(|p| p.value.as_str())
            .collect()
    }

    #[test]
    fn joins_lists_by_their_count() {
        assert_eq!(joint(&[], Type::Conjunction, Style::Long, "en"), "");
        assert_eq!(
            joint(&["apples"], Type::Conjunction, Style::Long, "en"),
            "apples"
        );
        assert_eq!(
            joint(&["apples", "oranges"], Type::Conjunction, Style::Long, "en"),
            "apples and oranges"
        );
        assert_eq!(
            joint(
                &["apples", "oranges", "pears"],
                Type::Conjunction,
                Style::Long,
                "en"
            ),
            "apples, oranges, and pears"
        );
        assert_eq!(
            joint(
                &["apples", "oranges", "pears", "plums"],
                Type::Conjunction,
                Style::Long,
                "en"
            ),
            "apples, oranges, pears, and plums"
        );
    }

    #[test]
    fn every_type_and_style_in_english() {
        let fruits = ["apples", "oranges", "pears"];
        let units = ["10", "m", "s"];
        for (kind, style, list, want) in [
            (
                Type::Conjunction,
                Style::Long,
                &fruits[..],
                "apples, oranges, and pears",
            ),
            (
                Type::Conjunction,
                Style::Short,
                &fruits[..],
                "apples, oranges, & pears",
            ),
            (
                Type::Conjunction,
                Style::Narrow,
                &fruits[..],
                "apples, oranges, pears",
            ),
            (
                Type::Disjunction,
                Style::Long,
                &fruits[..],
                "apples, oranges, or pears",
            ),
            (
                Type::Disjunction,
                Style::Short,
                &fruits[..],
                "apples, oranges, or pears",
            ),
            (
                Type::Disjunction,
                Style::Narrow,
                &fruits[..],
                "apples, oranges, or pears",
            ),
            (Type::Unit, Style::Long, &units[..], "10, m, s"),
            (Type::Unit, Style::Short, &units[..], "10, m, s"),
            (Type::Unit, Style::Narrow, &units[..], "10 m s"),
        ] {
            assert_eq!(joint(list, kind, style, "en"), want, "{kind:?} {style:?}");
        }
    }

    #[test]
    fn languages_join_as_they_say() {
        assert_eq!(
            joint(
                &["Ali", "Ayşe", "Mehmet"],
                Type::Conjunction,
                Style::Long,
                "tr"
            ),
            "Ali, Ayşe ve Mehmet"
        );
        assert_eq!(
            joint(
                &["Ali", "Ayşe", "Mehmet"],
                Type::Conjunction,
                Style::Long,
                "de"
            ),
            "Ali, Ayşe und Mehmet"
        );
        assert_eq!(
            joint(
                &["Ali", "Ayşe", "Mehmet"],
                Type::Conjunction,
                Style::Long,
                "ja"
            ),
            "Ali、Ayşe、Mehmet"
        );
        // Persian's separators carry a right-to-left mark.
        assert_eq!(
            joint(
                &["Ali", "Ayşe", "Mehmet"],
                Type::Conjunction,
                Style::Long,
                "fa"
            ),
            "Ali،\u{200f} Ayşe، و Mehmet"
        );
        assert_eq!(
            joint(&["Ali", "Ayşe"], Type::Conjunction, Style::Long, "fa"),
            "Ali و Ayşe"
        );
        assert_eq!(
            joint(
                &["Ali", "Ayşe", "Mehmet"],
                Type::Disjunction,
                Style::Long,
                "fa"
            ),
            "Ali،\u{200f} Ayşe، یا Mehmet"
        );
        assert_eq!(
            joint(
                &["Ali", "Ayşe", "Mehmet"],
                Type::Conjunction,
                Style::Narrow,
                "fa"
            ),
            "Ali،\u{200f} Ayşe،\u{200f} Mehmet"
        );
        assert_eq!(
            joint(&["10", "m", "s"], Type::Unit, Style::Short, "fa"),
            "10،\u{200f} m، و s"
        );
        assert_eq!(
            joint(&["10", "m", "s"], Type::Unit, Style::Narrow, "fa"),
            "10 m s"
        );
    }

    #[test]
    fn regions_join_as_they_say() {
        use Style::{Long, Narrow, Short};
        use Type::{Conjunction, Disjunction, Unit};
        let abc = |tag, kind, style| joint(&["a", "b", "c"], kind, style, tag);
        for tag in [
            "en-001", "en-150", "en-GB", "en-AU", "en-BE", "en-CA", "en-HK", "en-IE", "en-IN",
            "en-NZ", "en-SG", "en-ZA", "en-ZW",
        ] {
            assert_eq!(abc(tag, Conjunction, Long), "a, b and c", "{tag}");
            assert_eq!(abc(tag, Conjunction, Short), "a, b and c", "{tag}");
            assert_eq!(abc(tag, Conjunction, Narrow), "a, b, c", "{tag}");
            assert_eq!(abc(tag, Disjunction, Long), "a, b or c", "{tag}");
            assert_eq!(abc(tag, Disjunction, Narrow), "a, b or c", "{tag}");
            assert_eq!(abc(tag, Unit, Long), "a, b, c", "{tag}");
        }
        for tag in ["en", "en-US", "en-PH", "en-AE", "en-JP"] {
            assert_eq!(abc(tag, Conjunction, Long), "a, b, and c", "{tag}");
            assert_eq!(abc(tag, Conjunction, Short), "a, b, & c", "{tag}");
            assert_eq!(abc(tag, Disjunction, Long), "a, b, or c", "{tag}");
        }
        for (tag, long, narrow, unit) in [
            ("zh-TW", "a、b和c", "a、b和c", "a b c"),
            ("zh-Hant", "a、b和c", "a、b和c", "a b c"),
            ("zh-HK", "a、b及c", "a、b及c", "a b c"),
            ("zh-MO", "a、b及c", "a、b及c", "a b c"),
            ("zh-CN", "a、b和c", "a、b、c", "abc"),
            ("zh-Hans-HK", "a、b和c", "a、b、c", "abc"),
        ] {
            assert_eq!(abc(tag, Conjunction, Long), long, "{tag}");
            assert_eq!(abc(tag, Conjunction, Narrow), narrow, "{tag}");
            assert_eq!(abc(tag, Disjunction, Long), "a、b或c", "{tag}");
            assert_eq!(abc(tag, Unit, Long), unit, "{tag}");
            assert_eq!(abc(tag, Unit, Narrow), "abc", "{tag}");
        }
        assert_eq!(joint(&["a", "b"], Conjunction, Narrow, "zh-TW"), "a、b");
        assert_eq!(joint(&["a", "b"], Conjunction, Narrow, "zh-HK"), "a及b");
    }

    /// The expected texts are ICU 79.1's.
    #[test]
    fn spanish_changes_y_and_o_before_the_same_sound() {
        let and = |list: &[&str]| joint(list, Type::Conjunction, Style::Long, "es");
        assert_eq!(and(&["Padre", "Iñaki"]), "Padre e Iñaki");
        assert_eq!(and(&["madres", "hijos"]), "madres e hijos");
        assert_eq!(and(&["pan", "vino", "higos"]), "pan, vino e higos");
        assert_eq!(and(&["agua", "hielo"]), "agua y hielo");
        assert_eq!(and(&["diptongo", "hiato"]), "diptongo y hiato");
        // Only the item after the conjunction counts.
        assert_eq!(and(&["Iñaki", "Irene", "Ana"]), "Iñaki, Irene y Ana");

        let or = |list: &[&str]| joint(list, Type::Disjunction, Style::Long, "es");
        assert_eq!(or(&["siete", "ocho"]), "siete u ocho");
        assert_eq!(or(&["minuto", "Hora"]), "minuto u Hora");
        assert_eq!(or(&["6", "7", "8"]), "6, 7 u 8");
        assert_eq!(or(&["10", "11"]), "10 u 11");
        assert_eq!(or(&["10", "11 km"]), "10 u 11 km");
        assert_eq!(or(&["100", "110"]), "100 o 110");
        // Each conjunction has its own sound.
        assert_eq!(and(&["siete", "ocho"]), "siete y ocho");
        assert_eq!(or(&["Ana", "Iñaki"]), "Ana o Iñaki");

        let of = |kind, style, lang: &str| joint(&["a", "i"], kind, style, lang);
        assert_eq!(of(Type::Conjunction, Style::Short, "es-MX"), "a e i");
        assert_eq!(of(Type::Unit, Style::Long, "es"), "a e i");
        assert_eq!(of(Type::Unit, Style::Narrow, "es"), "a i");
        // Italian's `o` stays.
        assert_eq!(
            joint(&["sette", "otto"], Type::Disjunction, Style::Long, "it"),
            "sette o otto"
        );
    }

    #[test]
    fn parts_are_elements_and_literals_in_order() {
        let locale = locale::resolve(&["en".to_owned()], "en-US");
        let items = ["apples", "oranges", "pears"].map(str::to_owned);
        let parts = format(
            &items,
            &Format {
                kind: Type::Conjunction,
                style: Style::Long,
            },
            &locale.lists,
        );
        let parts: Vec<(&str, &str)> = parts.iter().map(|p| (p.kind, p.value.as_str())).collect();
        assert_eq!(
            parts,
            [
                ("element", "apples"),
                ("literal", ", "),
                ("element", "oranges"),
                ("literal", ", and "),
                ("element", "pears"),
            ]
        );
    }
}
