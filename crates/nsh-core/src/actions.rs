//! Named actions, key contexts and the JSON keymap (`nsh/keymap`'s
//! `keymap.load`, `keymap.bind(keys, action)`, `keymap.onAction`).
//!
//! A component no longer matches keys itself: it handles **actions**,
//! commands named `namespace::Name` (`editor::Rename`, `menu::SelectNext`)
//! that may carry JSON arguments. The keymap says which keystroke runs
//! which action, and where: each binding has a **context** predicate
//! (`"Editor"`, `"Editor && !read_only"`, `"Select && mode == multiple"`)
//! tested against the [`KeyContext`]s of the focused element and its
//! ancestors, from the focused element outward. The innermost context that
//! has a binding of the keystroke wins; at the same depth the binding loaded
//! last wins. A binding without a context belongs to the root: it matches
//! after every context.
//!
//! The keymap starts with the platform's defaults ([`ActionKeymap::defaults`],
//! one JSON table per platform, read while compiling), then the app's own
//! tables load over them ([`ActionKeymap::load_json`]): the same keystroke in
//! the same context rebinds it, and `null` unbinds it.
//!
//! ```json
//! [
//!   { "bindings": { "mod+k": "workspace::OpenSearch" } },
//!   { "context": "Editor", "bindings": {
//!       "ctrl+cmd+e": "editor::Rename",
//!       "mod+]": ["editor::Indent", { "levels": 1 }],
//!       "mod+shift+z": null
//!   } }
//! ]
//! ```

use std::{borrow::Cow, fmt, sync::Arc};

use rustc_hash::FxHashSet;
use serde_json::Value;

use crate::{
    keymap::{self, Key, Keystroke, Modifiers, apple_keys},
    platform::Os,
};

/// A named command, `namespace::Name`, with optional JSON arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    name: Cow<'static, str>,
    args: Option<Value>,
}

impl Action {
    /// The action `name` (`"editor::Rename"`): a namespace and a name joined
    /// by `::`, each made of ASCII letters, digits and `_`, the name starting
    /// with a capital letter.
    pub fn new(name: &str) -> Result<Action, ActionError> {
        check_name(name)?;
        Ok(Action {
            name: Cow::Owned(name.to_owned()),
            args: None,
        })
    }

    /// The action with arguments (`{"amount": 10}`).
    pub fn with_args(name: &str, args: Value) -> Result<Action, ActionError> {
        let mut action = Action::new(name)?;
        action.args = (!args.is_null()).then_some(args);
        Ok(action)
    }

    /// Its name (`"editor::Rename"`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its arguments, if it has any.
    pub fn args(&self) -> Option<&Value> {
        self.args.as_ref()
    }
}

fn check_name(name: &str) -> Result<(), ActionError> {
    let ok = |part: &str| {
        !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let err = || {
        ActionError(format!(
            "{name:?} is not an action name: write it as namespace::Name, such as \"editor::Rename\""
        ))
    };
    let (namespace, rest) = name.split_once("::").ok_or_else(err)?;
    if !ok(namespace) || !ok(rest) || !rest.starts_with(|c: char| c.is_ascii_uppercase()) {
        return Err(err());
    }
    Ok(())
}

/// Why an action, a context or a keymap table is not one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionError(pub String);

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ActionError {}

/// What one element on the focus chain says about itself: names
/// (`Editor`) and `key = value` pairs (`mode = single_line`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyContext {
    names: Vec<String>,
    values: Vec<(String, String)>,
}

impl KeyContext {
    /// A context with one name.
    pub fn new(name: &str) -> KeyContext {
        KeyContext::default().named(name)
    }

    /// Parses `"Editor mode=single_line read_only"`: names and
    /// `key=value` pairs separated by spaces.
    pub fn parse(text: &str) -> Result<KeyContext, ActionError> {
        let mut context = KeyContext::default();
        for part in text.split_whitespace() {
            match part.split_once('=') {
                Some((key, value)) if is_ident(key) && is_ident(value) => {
                    context = context.with(key, value);
                }
                None if is_ident(part) => context = context.named(part),
                _ => {
                    return Err(ActionError(format!(
                        "{text:?} is not a key context: {part:?} is neither a name nor key=value"
                    )));
                }
            }
        }
        Ok(context)
    }

    /// Adds a name.
    pub fn named(mut self, name: &str) -> KeyContext {
        self.names.push(name.to_owned());
        self
    }

    /// Adds `key = value`.
    pub fn with(mut self, key: &str, value: &str) -> KeyContext {
        self.values.push((key.to_owned(), value.to_owned()));
        self
    }

    fn has(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name) || self.values.iter().any(|(k, _)| k == name)
    }

    fn value(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A binding's context: `Editor`, `!read_only`, `a && b`, `a || b`,
/// `mode == single_line`, `mode != multiple`, parentheses. It is tested
/// against one [`KeyContext`] of the focus chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextPredicate {
    /// The context has the name (or the key).
    Name(String),
    /// The key has the value.
    Equal(String, String),
    /// The key does not have the value.
    NotEqual(String, String),
    /// Not.
    Not(Box<ContextPredicate>),
    /// Both.
    And(Box<ContextPredicate>, Box<ContextPredicate>),
    /// Either.
    Or(Box<ContextPredicate>, Box<ContextPredicate>),
}

impl ContextPredicate {
    /// Parses a predicate.
    pub fn parse(text: &str) -> Result<ContextPredicate, ActionError> {
        let tokens = tokenize(text)?;
        let mut parser = Parser {
            text,
            tokens,
            at: 0,
            nesting: 0,
        };
        let predicate = parser.or()?;
        if parser.at != parser.tokens.len() {
            return Err(parser.error("unexpected text after the predicate"));
        }
        Ok(predicate)
    }

    /// Whether `context` satisfies it.
    pub fn eval(&self, context: &KeyContext) -> bool {
        match self {
            ContextPredicate::Name(name) => context.has(name),
            ContextPredicate::Equal(k, v) => context.value(k) == Some(v.as_str()),
            ContextPredicate::NotEqual(k, v) => context.value(k) != Some(v.as_str()),
            ContextPredicate::Not(p) => !p.eval(context),
            ContextPredicate::And(a, b) => a.eval(context) && b.eval(context),
            ContextPredicate::Or(a, b) => a.eval(context) || b.eval(context),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Ident(String),
    Not,
    And,
    Or,
    Eq,
    Ne,
    Open,
    Close,
}

fn tokenize(text: &str) -> Result<Vec<Token>, ActionError> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let two = |next: char, chars: &mut std::iter::Peekable<std::str::CharIndices>| {
            chars.next_if(|&(_, n)| n == next).is_some()
        };
        match c {
            c if c.is_whitespace() => {}
            '(' => tokens.push(Token::Open),
            ')' => tokens.push(Token::Close),
            '!' if two('=', &mut chars) => tokens.push(Token::Ne),
            '!' => tokens.push(Token::Not),
            '&' if two('&', &mut chars) => tokens.push(Token::And),
            '|' if two('|', &mut chars) => tokens.push(Token::Or),
            '=' if two('=', &mut chars) => tokens.push(Token::Eq),
            c if c.is_ascii_alphanumeric() || c == '_' || c == '-' => {
                let mut end = i + c.len_utf8();
                while let Some((j, n)) =
                    chars.next_if(|&(_, n)| n.is_ascii_alphanumeric() || n == '_' || n == '-')
                {
                    end = j + n.len_utf8();
                }
                tokens.push(Token::Ident(text[i..end].to_owned()));
            }
            _ => {
                return Err(ActionError(format!(
                    "{text:?} is not a context predicate: unexpected {c:?}"
                )));
            }
        }
    }
    Ok(tokens)
}

/// How deep `!` and parentheses nest in a predicate: parsing it, evaluating
/// it and dropping it recurse into each.
const MAX_NESTING: usize = 64;

/// The longest run of `&&` or `||` kept as a chain, each term one deeper than
/// the next: a longer one is a balanced tree of them, evaluated in the same
/// order.
const MAX_CHAIN: usize = 8;

/// `terms` (at least one) joined by `join`, from the left.
fn join(
    mut terms: Vec<ContextPredicate>,
    join_two: fn(Box<ContextPredicate>, Box<ContextPredicate>) -> ContextPredicate,
) -> ContextPredicate {
    let two = |a, b| join_two(Box::new(a), Box::new(b));
    if terms.len() > MAX_CHAIN {
        let right = terms.split_off(terms.len() / 2);
        return two(join(terms, join_two), join(right, join_two));
    }
    let mut terms = terms.into_iter();
    let first = terms.next().expect("a term");
    terms.fold(first, two)
}

struct Parser<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    at: usize,
    /// How many `!` and parentheses it is inside of.
    nesting: usize,
}

impl Parser<'_> {
    fn error(&self, why: &str) -> ActionError {
        ActionError(format!("{:?} is not a context predicate: {why}", self.text))
    }

    fn eat(&mut self, token: &Token) -> bool {
        if self.tokens.get(self.at) == Some(token) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn nest(&mut self) -> Result<(), ActionError> {
        self.nesting += 1;
        if self.nesting > MAX_NESTING {
            return Err(ActionError(format!(
                "a context predicate nests `!` and parentheses at most {MAX_NESTING} deep"
            )));
        }
        Ok(())
    }

    fn or(&mut self) -> Result<ContextPredicate, ActionError> {
        let mut terms = vec![self.and()?];
        while self.eat(&Token::Or) {
            terms.push(self.and()?);
        }
        Ok(join(terms, ContextPredicate::Or))
    }

    fn and(&mut self) -> Result<ContextPredicate, ActionError> {
        let mut terms = vec![self.unary()?];
        while self.eat(&Token::And) {
            terms.push(self.unary()?);
        }
        Ok(join(terms, ContextPredicate::And))
    }

    fn unary(&mut self) -> Result<ContextPredicate, ActionError> {
        if self.eat(&Token::Not) {
            self.nest()?;
            let inner = self.unary()?;
            self.nesting -= 1;
            return Ok(ContextPredicate::Not(Box::new(inner)));
        }
        if self.eat(&Token::Open) {
            self.nest()?;
            let inner = self.or()?;
            self.nesting -= 1;
            if !self.eat(&Token::Close) {
                return Err(self.error("missing )"));
            }
            return Ok(inner);
        }
        let Some(Token::Ident(name)) = self.tokens.get(self.at).cloned() else {
            return Err(self.error("expected a name"));
        };
        self.at += 1;
        let equal = if self.eat(&Token::Eq) {
            true
        } else if self.eat(&Token::Ne) {
            false
        } else {
            return Ok(ContextPredicate::Name(name));
        };
        let Some(Token::Ident(value)) = self.tokens.get(self.at).cloned() else {
            return Err(self.error("expected a value after == or !="));
        };
        self.at += 1;
        Ok(if equal {
            ContextPredicate::Equal(name, value)
        } else {
            ContextPredicate::NotEqual(name, value)
        })
    }
}

/// One binding of the keymap.
#[derive(Debug, Clone)]
struct Binding {
    keystroke: Keystroke,
    /// Shared by the bindings of a section.
    context: Option<Arc<ContextPredicate>>,
    /// `None`: unbound (`null`).
    action: Option<Action>,
}

/// The table of keystrokes, contexts and actions: the platform's defaults,
/// then the app's tables over them.
#[derive(Debug, Clone)]
pub struct ActionKeymap {
    apple: bool,
    /// Oldest first.
    bindings: Vec<Binding>,
}

impl ActionKeymap {
    /// An empty keymap whose `mod` follows Apple's conventions or not
    /// ([`apple_keys`]).
    pub fn empty(apple: bool) -> ActionKeymap {
        ActionKeymap {
            apple,
            bindings: Vec::new(),
        }
    }

    /// The default keymap of `os` (for a browser, of the platform it runs
    /// on, `apple_keyboard`): macOS's on macOS and iOS (and in a browser on
    /// an Apple platform), Windows's on Windows (and in other browsers),
    /// Linux's on Linux and Android.
    pub fn defaults(os: Os, apple_keyboard: bool) -> ActionKeymap {
        let apple = apple_keys(os, apple_keyboard);
        let mut keymap = ActionKeymap::empty(apple);
        keymap.load_packed(default_table(os, apple));
        keymap
    }

    /// Loads a default table, [`pack`]ed.
    fn load_packed(&mut self, table: &'static str) {
        let mut context = None;
        for line in table.lines() {
            if let Some(names) = line.strip_prefix(' ') {
                let named = |name: &str| ContextPredicate::Name(name.to_owned());
                let both = |a, b| ContextPredicate::And(Box::new(a), Box::new(b));
                let names = names.split(" && ").filter(|name| !name.is_empty());
                context = names.map(named).reduce(both).map(Arc::new);
                continue;
            }
            let (keys, name) = line.split_at(2);
            self.bindings.push(Binding {
                keystroke: unpack_keystroke(keys.as_bytes()),
                context: context.clone(),
                action: Some(Action {
                    name: Cow::Borrowed(name),
                    args: None,
                }),
            });
        }
    }

    /// Loads a JSON table over the keymap: an array of sections, each
    /// `{ "context"?: predicate, "bindings": { keystroke: action } }`, where
    /// an action is its name, `[name, args]`, or `null` to unbind the
    /// keystroke in that context. The table is checked whole before any of
    /// it is kept.
    pub fn load_json(&mut self, json: &str) -> Result<(), ActionError> {
        let value: Value = serde_json::from_str(json)
            .map_err(|e| ActionError(format!("the keymap is not valid JSON: {e}")))?;
        let sections = value
            .as_array()
            .ok_or_else(|| ActionError("the keymap must be an array of sections".into()))?;
        let mut added = Vec::new();
        for section in sections {
            let section = section.as_object().ok_or_else(|| {
                ActionError("each keymap section must be an object with \"bindings\"".into())
            })?;
            let context = match section.get("context") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) => Some(Arc::new(ContextPredicate::parse(text)?)),
                Some(_) => {
                    return Err(ActionError(
                        "a section's \"context\" must be a string".into(),
                    ));
                }
            };
            let bindings = section
                .get("bindings")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    ActionError("each keymap section needs a \"bindings\" object".into())
                })?;
            for (keys, action) in bindings {
                let keystroke = self.keystroke(keys)?;
                let action = match action {
                    Value::Null => None,
                    Value::String(name) => Some(Action::new(name)?),
                    Value::Array(pair) if pair.len() == 2 && pair[0].is_string() => Some(
                        Action::with_args(pair[0].as_str().unwrap_or_default(), pair[1].clone())?,
                    ),
                    _ => {
                        return Err(ActionError(format!(
                            "the action of {keys:?} must be a name, [name, args] or null"
                        )));
                    }
                };
                added.push(Binding {
                    keystroke,
                    context: context.clone(),
                    action,
                });
            }
        }
        self.bindings.extend(added);
        Ok(())
    }

    /// Binds `keys` to `action` (`None` unbinds) in `context` (`None`: the
    /// root), over every binding loaded before.
    pub fn bind(
        &mut self,
        keys: &str,
        action: Option<Action>,
        context: Option<&str>,
    ) -> Result<(), ActionError> {
        let keystroke = self.keystroke(keys)?;
        let context = context
            .map(ContextPredicate::parse)
            .transpose()?
            .map(Arc::new);
        self.bindings.push(Binding {
            keystroke,
            context,
            action,
        });
        Ok(())
    }

    fn keystroke(&self, keys: &str) -> Result<Keystroke, ActionError> {
        Keystroke::parse_with(keys, self.apple).map_err(|e| ActionError(e.to_string()))
    }

    /// The action `keystroke` runs with the focus chain `chain` (the focused
    /// element's context first, then its ancestors'), if any: the innermost
    /// context with a binding of the keystroke decides, and at one depth the
    /// binding loaded last; root bindings (no context) come after every
    /// context. A `null` there means nothing runs.
    pub fn resolve(&self, keystroke: &Keystroke, chain: &[KeyContext]) -> Option<&Action> {
        let of_key = || {
            self.bindings
                .iter()
                .rev()
                .filter(|b| &b.keystroke == keystroke)
        };
        for context in chain {
            if let Some(found) =
                of_key().find(|b| b.context.as_ref().is_some_and(|p| p.eval(context)))
            {
                return found.action.as_ref();
            }
        }
        // Few bindings are at the root, so that is asked before the key is.
        self.bindings
            .iter()
            .rev()
            .find(|b| b.context.is_none() && &b.keystroke == keystroke)
            .and_then(|b| b.action.as_ref())
    }

    /// The keystrokes that run `action` in `chain` now (for a menu's or a
    /// hint's label), in the order they were bound.
    pub fn keystrokes_for(&self, action: &str, chain: &[KeyContext]) -> Vec<Keystroke> {
        let mut out: Vec<Keystroke> = Vec::new();
        for b in &self.bindings {
            if out.contains(&b.keystroke) {
                continue;
            }
            if self
                .resolve(&b.keystroke, chain)
                .is_some_and(|a| a.name() == action)
            {
                out.push(b.keystroke);
            }
        }
        out
    }

    /// Every keystroke the keymap mentions, once each.
    pub fn keystrokes(&self) -> Vec<Keystroke> {
        let mut seen = FxHashSet::default();
        self.bindings
            .iter()
            .map(|b| b.keystroke)
            .filter(|key| seen.insert(*key))
            .collect()
    }
}

/// Writes the default table `json` to `out`, as far as it has room, as the
/// text [`ActionKeymap::load_packed`] reads; returns its length. A line that
/// starts with a space opens a section (then its context: names joined by
/// `&&`, or nothing), every other line is a binding: [`pack_keystroke`]'s two
/// bytes and the action's name.
///
/// This runs while compiling. Reading the JSON at run time cost a page about
/// 1 ms at its first `keymap.bind`, half of it for compiling the JSON, context
/// and keystroke parsers, as a browser does when a function first runs.
///
/// It knows only what the default tables need: bindings to a name, each
/// modifier under its first name, `"context"` before `"bindings"`. A test
/// holds the result to what [`ActionKeymap::load_json`] reads.
const fn pack(json: &str, out: &mut [u8]) -> usize {
    let json = json.as_bytes();
    let (mut len, mut at) = (0, 0);
    let mut context: &[u8] = b"";
    while let Some((string, after)) = next_string(json, at) {
        at = after;
        if matches!(string, b"bindings") {
            len = put(out, len, b" ");
            len = put(out, len, context);
            context = b"";
        } else {
            let Some((value, after)) = next_string(json, at) else {
                panic!("a string without its value");
            };
            at = after;
            if matches!(string, b"context") {
                context = value;
                continue;
            }
            len = put(out, len, &pack_keystroke(string));
            len = put(out, len, value);
        }
        len = put(out, len, b"\n");
    }
    len
}

/// Writes `bytes` to `out` at `at`, as far as it has room; returns their end.
const fn put(out: &mut [u8], at: usize, bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() {
        if at + i < out.len() {
            out[at + i] = bytes[i];
        }
        i += 1;
    }
    at + bytes.len()
}

/// The bytes `from..to` of `bytes`.
const fn slice(bytes: &[u8], from: usize, to: usize) -> &[u8] {
    bytes.split_at(to).0.split_at(from).1
}

/// The next string of `json` from `at` on, as written, and where it ends.
const fn next_string(json: &[u8], mut at: usize) -> Option<(&[u8], usize)> {
    while at < json.len() && json[at] != b'"' {
        assert!(
            matches!(json[at], b'[' | b']' | b'{' | b'}' | b':' | b',')
                || json[at].is_ascii_whitespace(),
            "a default table has only strings"
        );
        at += 1;
    }
    let start = at + 1;
    at = start;
    while at < json.len() {
        match json[at] {
            b'"' => return Some((slice(json, start, at), at + 1)),
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
    None
}

// The bits of a packed keystroke's first byte: the modifiers held, and what
// the second byte is if not the key's character. Both bytes are printable.
const CTRL: u8 = 1;
const ALT: u8 = 2;
const SHIFT: u8 = 4;
const CMD: u8 = 8;
/// A key's place in [`keymap::NAMED`], counted from a space.
const NAMED: u8 = 16;
/// A function key's number, counted from a space.
const FUNCTION: u8 = 32;
/// Always set: no binding starts with a space.
const BINDING: u8 = 64;

/// A keystroke of a default table as two bytes.
const fn pack_keystroke(text: &[u8]) -> [u8; 2] {
    let mut held = BINDING;
    let (mut start, mut at) = (0, 0);
    while at < text.len() {
        if text[at] == b'+' {
            held |= match slice(text, start, at) {
                b"ctrl" => CTRL,
                b"alt" => ALT,
                b"shift" => SHIFT,
                b"cmd" => CMD,
                _ => panic!("not a modifier of a default table"),
            };
            start = at + 1;
        }
        at += 1;
    }
    let key = slice(text, start, text.len());
    let mut i = 0;
    while i < keymap::NAMED.len() {
        let name = keymap::NAMED[i].0.as_bytes();
        let mut same = 0;
        while same < name.len() && same < key.len() && name[same] == key[same] {
            same += 1;
        }
        if same == name.len() && same == key.len() {
            return [held | NAMED, b' ' + i as u8];
        }
        i += 1;
    }
    match key {
        // A backslash, as JSON escapes it.
        b"\\\\" => [held, b'\\'],
        &[c] => [held, c],
        &[b'f', n] => [held | FUNCTION, b' ' + (n - b'0')],
        &[b'f', ten, n] => [held | FUNCTION, b' ' + (ten - b'0') * 10 + (n - b'0')],
        _ => panic!("not a key of a default table"),
    }
}

/// The keystroke [`pack_keystroke`] made `bytes` of.
fn unpack_keystroke(bytes: &[u8]) -> Keystroke {
    let (held, key) = (bytes[0], bytes[1]);
    Keystroke {
        modifiers: Modifiers {
            ctrl: held & CTRL != 0,
            alt: held & ALT != 0,
            shift: held & SHIFT != 0,
            cmd: held & CMD != 0,
            ..Modifiers::default()
        },
        key: match held & (NAMED | FUNCTION) {
            NAMED => keymap::NAMED[usize::from(key - b' ')].1,
            FUNCTION => Key::F(key - b' '),
            _ => Key::Char(char::from(key)),
        },
    }
}

/// The default table in a JSON file, [`pack`]ed.
macro_rules! packed {
    ($file:literal) => {{
        const JSON: &str = include_str!($file);
        const BYTES: [u8; pack(JSON, &mut [])] = {
            let mut bytes = [0; _];
            pack(JSON, &mut bytes);
            bytes
        };
        const TEXT: &str = match std::str::from_utf8(&BYTES) {
            Ok(text) => text,
            Err(_) => panic!("the JSON is UTF-8"),
        };
        TEXT
    }};
}

/// The default table for `os`, [`pack`]ed; `apple`: whether it follows
/// Apple's conventions ([`apple_keys`]), which decides in a browser.
fn default_table(os: Os, apple: bool) -> &'static str {
    match os {
        Os::Linux | Os::Android => packed!("actions/default-linux.json"),
        _ if apple => packed!("actions/default-macos.json"),
        _ => packed!("actions/default-windows.json"),
    }
}

#[cfg(test)]
mod platform_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str, os: Os) -> Keystroke {
        Keystroke::parse(text, os).unwrap()
    }

    fn resolved(keymap: &ActionKeymap, keys: &str, os: Os, chain: &[KeyContext]) -> Option<String> {
        keymap
            .resolve(&key(keys, os), chain)
            .map(|a| a.name().to_owned())
    }

    /// A predicate is read, evaluated and dropped recursively: how deep it
    /// nests is limited, how many terms it joins is not, on the stack of a
    /// small thread too.
    #[test]
    fn a_predicate_nests_to_a_depth_and_joins_any_number_of_terms() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let context = KeyContext::new("a");
                let holds = |text: &str| ContextPredicate::parse(text).unwrap().eval(&context);
                let parens = |n: usize| format!("{}a{}", "(".repeat(n), ")".repeat(n));
                assert!(holds(&format!("{}a", "!".repeat(MAX_NESTING))));
                assert!(holds(&parens(MAX_NESTING)));
                for deep in [
                    format!("{}a", "!".repeat(MAX_NESTING + 1)),
                    format!("{}a", "!".repeat(100_000)),
                    parens(MAX_NESTING + 1),
                    parens(100_000),
                ] {
                    assert!(ContextPredicate::parse(&deep).is_err());
                }
                for n in [1, 7, 8, 9, 100, 20_000] {
                    assert!(holds(&format!("a{}", " && a".repeat(n))), "{n}");
                    assert!(!holds(&format!("a{} && b", " && a".repeat(n))), "{n}");
                    assert!(holds(&format!("b{} || a", " || b".repeat(n))), "{n}");
                    assert!(!holds(&format!("b{}", " || b".repeat(n))), "{n}");
                }
                // Not deeper than the nesting, side by side.
                assert!(holds(&format!("!b{}", " && !(b)".repeat(1_000))));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn defaults_differ_per_platform() {
        let editor = [KeyContext::new("Editor")];
        let mac = ActionKeymap::defaults(Os::MacOs, false);
        let win = ActionKeymap::defaults(Os::Windows, false);
        let linux = ActionKeymap::defaults(Os::Linux, false);
        assert_eq!(
            resolved(&mac, "cmd+shift+z", Os::MacOs, &editor).as_deref(),
            Some("editor::Redo")
        );
        assert_eq!(resolved(&mac, "ctrl+y", Os::MacOs, &editor), None);
        assert_eq!(
            resolved(&win, "ctrl+y", Os::Windows, &editor).as_deref(),
            Some("editor::Redo")
        );
        // Windows also keeps ctrl+shift+z, as its own editors do.
        assert_eq!(
            resolved(&win, "ctrl+shift+z", Os::Windows, &editor).as_deref(),
            Some("editor::Redo")
        );
        assert_eq!(
            resolved(&linux, "ctrl+shift+z", Os::Linux, &editor).as_deref(),
            Some("editor::Redo")
        );
        assert_eq!(resolved(&linux, "ctrl+y", Os::Linux, &editor), None);
        // Rename follows each platform: F2 on Windows and Linux, Xcode's
        // ctrl+cmd+e on macOS, which has no F2 convention.
        for (keymap, os) in [(&win, Os::Windows), (&linux, Os::Linux)] {
            assert_eq!(
                resolved(keymap, "f2", os, &editor).as_deref(),
                Some("editor::Rename")
            );
        }
        assert_eq!(resolved(&mac, "f2", Os::MacOs, &editor), None);
        assert_eq!(
            resolved(&mac, "ctrl+cmd+e", Os::MacOs, &editor).as_deref(),
            Some("editor::Rename")
        );
        // Line and document moves: cmd+arrows on macOS, home/ctrl+home elsewhere.
        assert_eq!(
            resolved(&mac, "cmd+left", Os::MacOs, &editor).as_deref(),
            Some("editor::LineStart")
        );
        assert_eq!(
            resolved(&linux, "ctrl+home", Os::Linux, &editor).as_deref(),
            Some("editor::DocumentStart")
        );
        // A browser follows the platform it runs on.
        let web_mac = ActionKeymap::defaults(Os::Web, true);
        assert_eq!(
            resolved(&web_mac, "cmd+shift+z", Os::MacOs, &editor).as_deref(),
            Some("editor::Redo")
        );
    }

    /// Every built-in component has default bindings on every platform, and
    /// the macOS table uses no function keys.
    #[test]
    fn defaults_cover_built_in_components() {
        let contexts = [
            "Editor",
            "TextField",
            "RichEditor",
            "Slider",
            "NumberInput",
            "TimeField",
            "Tabs",
            "Select",
            "Combobox",
            "Listbox",
            "Tree",
            "DataTable",
            "Calendar",
            "EmojiPicker",
            "Menu",
            "MenuBar",
            "CommandPalette",
            "Dialog",
            "Popover",
            "Sheet",
            "Tooltip",
        ];
        for (file, json) in [
            ("macos", include_str!("actions/default-macos.json")),
            ("windows", include_str!("actions/default-windows.json")),
            ("linux", include_str!("actions/default-linux.json")),
        ] {
            let tables: Vec<Value> = serde_json::from_str(json).unwrap();
            for context in contexts {
                assert!(
                    tables.iter().any(|t| t["context"] == context),
                    "{file} has no {context} bindings"
                );
            }
            if file == "macos" {
                for table in &tables {
                    for keys in table["bindings"].as_object().unwrap().keys() {
                        let fkey = keys.rsplit('+').next().unwrap();
                        assert!(
                            !(fkey.len() > 1
                                && fkey.starts_with('f')
                                && fkey[1..].parse::<u8>().is_ok()),
                            "macOS default {keys} uses a function key"
                        );
                    }
                }
            }
        }
        for os in [Os::MacOs, Os::Windows, Os::Linux] {
            let keymap = ActionKeymap::defaults(os, false);
            let dialog = [KeyContext::new("Dialog")];
            assert_eq!(
                resolved(&keymap, "escape", os, &dialog).as_deref(),
                Some("overlay::Dismiss")
            );
        }
        let slider = [KeyContext::new("Slider")];
        let mac = ActionKeymap::defaults(Os::MacOs, false);
        assert_eq!(
            resolved(&mac, "right", Os::MacOs, &slider).as_deref(),
            Some("slider::Increment")
        );
    }

    #[test]
    fn app_override_rebinds_and_null_unbinds() {
        let os = Os::Windows;
        let editor = [KeyContext::new("Editor")];
        let mut keymap = ActionKeymap::defaults(os, false);
        keymap
            .load_json(
                r#"[{ "context": "Editor", "bindings": {
                "f2": "editor::Find",
                "ctrl+y": null
            } }]"#,
            )
            .unwrap();
        assert_eq!(
            resolved(&keymap, "f2", os, &editor).as_deref(),
            Some("editor::Find")
        );
        assert_eq!(resolved(&keymap, "ctrl+y", os, &editor), None);
        // Untouched defaults stay.
        assert_eq!(
            resolved(&keymap, "ctrl+z", os, &editor).as_deref(),
            Some("editor::Undo")
        );
        // bind() works the same way.
        keymap
            .bind(
                "ctrl+y",
                Some(Action::new("editor::Redo").unwrap()),
                Some("Editor"),
            )
            .unwrap();
        assert_eq!(
            resolved(&keymap, "ctrl+y", os, &editor).as_deref(),
            Some("editor::Redo")
        );
        keymap.bind("ctrl+z", None, Some("Editor")).unwrap();
        assert_eq!(resolved(&keymap, "ctrl+z", os, &editor), None);
    }

    #[test]
    fn inner_context_wins_and_root_comes_last() {
        let os = Os::Linux;
        let mut keymap = ActionKeymap::empty(false);
        keymap
            .load_json(
                r#"[
                { "bindings": { "escape": "workspace::Close", "ctrl+k": "workspace::Search" } },
                { "context": "Dialog", "bindings": { "escape": "overlay::Dismiss" } },
                { "context": "Select && open", "bindings": { "escape": "select::Close" } }
            ]"#,
            )
            .unwrap();
        let select_open = KeyContext::new("Select").named("open");
        let dialog = KeyContext::new("Dialog");
        let chain = [select_open.clone(), dialog.clone()];
        assert_eq!(
            resolved(&keymap, "escape", os, &chain).as_deref(),
            Some("select::Close")
        );
        let chain = [KeyContext::new("Select"), dialog.clone()];
        assert_eq!(
            resolved(&keymap, "escape", os, &chain).as_deref(),
            Some("overlay::Dismiss")
        );
        assert_eq!(
            resolved(&keymap, "escape", os, &[]).as_deref(),
            Some("workspace::Close")
        );
        assert_eq!(
            resolved(&keymap, "ctrl+k", os, &chain).as_deref(),
            Some("workspace::Search")
        );
        // Unbinding in an inner context stops the key there, not outside.
        keymap.bind("escape", None, Some("Dialog")).unwrap();
        assert_eq!(resolved(&keymap, "escape", os, &[dialog]), None);
        assert_eq!(
            resolved(&keymap, "escape", os, &[]).as_deref(),
            Some("workspace::Close")
        );
    }

    #[test]
    fn predicates() {
        let ctx = KeyContext::parse("Editor mode=single_line").unwrap();
        let yes = [
            "Editor",
            "Editor && !read_only",
            "mode == single_line",
            "mode != multi",
            "Tabs || Editor",
            "!(Tabs || Select)",
        ];
        for p in yes {
            assert!(ContextPredicate::parse(p).unwrap().eval(&ctx), "{p}");
        }
        let no = ["Tabs", "Editor && read_only", "mode == multi", "!Editor"];
        for p in no {
            assert!(!ContextPredicate::parse(p).unwrap().eval(&ctx), "{p}");
        }
        for bad in ["", "Editor &&", "(Editor", "a == ", "Editor $"] {
            assert!(ContextPredicate::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn actions_with_args_and_errors() {
        let mut keymap = ActionKeymap::empty(true);
        keymap
            .load_json(r#"[{ "bindings": { "cmd+]": ["editor::Indent", { "levels": 2 }] } }]"#)
            .unwrap();
        let action = keymap.resolve(&key("cmd+]", Os::MacOs), &[]).unwrap();
        assert_eq!(action.args().unwrap()["levels"], 2);
        assert_eq!(
            keymap.keystrokes_for("editor::Indent", &[]),
            vec![key("cmd+]", Os::MacOs)]
        );

        for bad in ["rename", "editor::rename", "::Rename", "editor::"] {
            assert!(Action::new(bad).is_err(), "{bad}");
        }
        let before = keymap.keystrokes().len();
        // A bad table keeps nothing.
        assert!(
            keymap
                .load_json(r#"[{ "bindings": { "f3": "a::B", "nope+x": "a::C" } }]"#)
                .is_err()
        );
        assert!(keymap.load_json(r#"{ "bindings": {} }"#).is_err());
        assert!(
            keymap
                .load_json(r#"[{ "bindings": { "f3": 1 } }]"#)
                .is_err()
        );
        assert_eq!(keymap.keystrokes().len(), before);
    }
}
