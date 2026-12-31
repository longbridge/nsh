//! Native Shell's `Intl` (ECMA-402): numbers, dates, lists and relative
//! times as languages write them, and strings as they sort. The JS engines
//! bind it (`nsh-js`'s `web/format`, `nsh-nshs`'s `intl`): each reads its
//! options objects through [`options::Source`] and makes what
//! `resolvedOptions()` gives of [`resolved`]'s.
//!
//! The language data ([`locale`]) is not CLDR: a language is a JSON file of
//! a few kilobytes (`nsh-i18n`), English's built in.

// (Most names are ECMA-402's own options and their values.)
#![allow(missing_docs)]

pub mod collate;
pub mod date;
pub mod list;
pub mod locale;
pub mod number;
pub mod numbering;
pub mod options;
pub mod plural;
pub mod relative;
pub mod resolved;
pub mod zone;

/// A piece of a formatted value (`formatToParts`).
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub kind: &'static str,
    pub value: String,
}

/// An option's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    Bool(bool),
    Number(f64),
    Text(String),
}

/// The text of `parts`.
pub fn join(parts: &[Part]) -> String {
    let mut text = String::with_capacity(parts.iter().map(|p| p.value.len()).sum());
    for part in parts {
        text.push_str(&part.value);
    }
    text
}

/// The canonical form of each of `tags`, each once, or the first that is no
/// language tag. A calendar this formats and a numbering system the tag
/// asks for stay in it (keywords in order), as browsers keep them in
/// `getCanonicalLocales` and `supportedLocalesOf`.
pub fn canonical_tags(tags: Vec<String>) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(tags.len());
    for tag in tags {
        let Some(t) = nsh_core::platform::Locale::parse(&tag) else {
            return Err(format!("Incorrect locale information provided: {tag}"));
        };
        let calendar = locale::unicode_keyword(&tag, "ca")
            .and_then(locale::Calendar::named)
            .map(|c| format!("ca-{}", c.name()));
        let system =
            locale::numbering_keyword(&tag).map(|s| format!("nu-{}", s.to_ascii_lowercase()));
        let keywords: Vec<String> = calendar.into_iter().chain(system).collect();
        let canonical = if keywords.is_empty() {
            t.as_str().to_owned()
        } else {
            format!("{}-u-{}", t.as_str(), keywords.join("-"))
        };
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    Ok(out)
}
