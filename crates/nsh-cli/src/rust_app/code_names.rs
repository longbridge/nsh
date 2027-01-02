//! Which of `nsh-base`'s and `nsh-core`'s optional parts a Rust app's code
//! names ([`rust_code_features`]).
//!
//! It reads the code's tokens, not its text: comments, string literals and
//! `#[cfg(test)]` items name nothing, and a name counts whole. A part whose
//! feature gates its Rust API (`editor`, `term`, …) can only be named
//! through `nsh_base`, so the app's own `fn editor` or `update_ready` keeps
//! none (#9476), unless the app imports `nsh_base::*`.

use std::collections::HashSet;

use super::*;

/// The platform crate features a Rust app's own code may need, by the names
/// the source files under its crates' directories spell:
///
/// - a name in a path or `use` of `nsh_base` ([`base_features`]), under
///   whatever name the app gives the crate, or a bare one once some file
///   imports `nsh_base::*`;
/// - `shader`: a name that [`makes_shader`];
/// - `highlight` and `math`: also a text view or Markdown element of another
///   crate ([`shows_text`]). Without them the app builds and shows code and
///   formulas plain, so these err on keeping;
/// - `updater` and `websocket`: `nsh-core`'s own names for them
///   ([`core_features`]).
///
/// A feature missed leaves a component out of the app; one kept by mistake
/// only makes it larger.
pub(crate) fn rust_code_features(app: &RustApp) -> Vec<&'static str> {
    features_of(app, &app_sources(app))
}

/// [`rust_code_features`] of the app's `sources` ([`app_sources`]).
pub(super) fn features_of(app: &RustApp, sources: &[String]) -> Vec<&'static str> {
    let mut roots = HashSet::from(["nsh_base".to_owned()]);
    for dir in &app.watched {
        renamed_dependencies(dir, &mut roots);
    }
    code_features(sources, roots)
}

/// The text of the Rust files of the app's crates.
pub(super) fn app_sources(app: &RustApp) -> Vec<String> {
    let mut sources = Vec::new();
    for dir in &app.watched {
        read_sources(dir, &mut sources);
    }
    sources
}

/// The text of the Rust files under `dir`, except build output.
fn read_sources(dir: &Path, sources: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            if name != "target" && !name.to_string_lossy().starts_with('.') {
                read_sources(&path, sources);
            }
        } else if path.extension().is_some_and(|x| x == "rs")
            && let Ok(source) = fs::read_to_string(&path)
        {
            sources.push(source);
        }
    }
}

/// Adds to `roots` the names the crate in `dir` gives `nsh-base` in its
/// manifest or its workspace's (`ui = { package = "nsh-base", … }`).
fn renamed_dependencies(dir: &Path, roots: &mut HashSet<String>) {
    for manifest in dir.ancestors().map(|dir| dir.join("Cargo.toml")) {
        let Ok(manifest) = fs::read_to_string(manifest) else {
            continue;
        };
        for (table, line) in toml_tables(&manifest) {
            // `ui = { package = "nsh-base" }`, or `ui.package = "nsh-base"`.
            let package = toml_string(line, "package")
                .or_else(|| toml_string(line.split_once('.')?.1, "package"));
            if package.as_deref() != Some("nsh-base") {
                continue;
            }
            roots.insert(dependency_key(table, line).replace('-', "_"));
        }
    }
}

/// [`rust_code_features`] of the files `sources`, where `roots` name
/// `nsh-base`.
pub(super) fn code_features(sources: &[String], mut roots: HashSet<String>) -> Vec<&'static str> {
    let files: Vec<Vec<&str>> = sources.iter().map(|s| without_tests(tokens(s))).collect();
    let names: Vec<Name> = files.iter().flat_map(|tokens| names(tokens)).collect();
    // What `use` calls the crate (`nsh_base as ui`, `nsh_base::{self as ui}`,
    // and `ui as u` after it) and its `parts`; `_` names nothing.
    loop {
        let before = roots.len();
        for name in &names {
            let of_root = name.path.iter().any(|part| roots.contains(*part));
            let parts = name.word == "parts" && of_root;
            let root = parts
                || roots.contains(name.word)
                || name.word == "self" && name.parent().is_some_and(|p| roots.contains(p));
            match name.alias {
                Some(alias) if root && alias != "_" => roots.insert(alias.to_owned()),
                None if parts => roots.insert(name.word.to_owned()),
                _ => false,
            };
        }
        if roots.len() == before {
            break;
        }
    }
    let in_base = |name: &Name| name.path.iter().any(|part| roots.contains(*part));
    // Of the crate itself or its `parts`: `nsh_base::plot::*` gives no other
    // part's names.
    let base_glob = names
        .iter()
        .any(|name| name.word == "*" && name.parent().is_some_and(|p| roots.contains(p)));
    let declared = |module: bool| -> HashSet<&str> {
        names
            .iter()
            .filter(|name| name.declared && name.module == module)
            .map(|name| name.word)
            .collect()
    };
    let (own_modules, own_items) = (declared(true), declared(false));

    let mut found = Vec::new();
    let mut keep = |features: &[&'static str]| {
        for feature in features {
            if !found.contains(feature) {
                found.push(*feature);
            }
        }
    };
    for name in &names {
        // A variant (`Pane::Editor`) is of the app's type.
        let of_type = name
            .parent()
            .is_some_and(|parent| parent.starts_with(char::is_uppercase));
        if in_base(name) || base_glob && !name.declared && !name.method && !of_type {
            keep(base_features(name.word));
        }
        // A function's name alone may be a variable's or a field's.
        let used = !name.declared
            && (name.invoked
                || name.continued
                || !name.path.is_empty()
                || name.word.starts_with(char::is_uppercase));
        // The app's own item, unless the path is another crate's: a wrapper
        // may have the name of what it wraps. A module is not what a call
        // calls.
        let owned = (own_items.contains(name.word)
            || own_modules.contains(name.word) && !name.invoked)
            && name.path.first().is_none_or(|root| {
                matches!(*root, "crate" | "self" | "super" | "Self")
                    || own_items.contains(root)
                    || own_modules.contains(root)
            });
        if used && !owned && shows_text(name.word) {
            keep(&["highlight", "math"]);
        }
        if makes_shader(name.word) {
            keep(&["shader"]);
        }
        keep(core_features(name));
    }
    found
}

/// The features of the part of `nsh-base` that `word`, a name in it,
/// belongs to: its module, its function or one of its types.
fn base_features(word: &str) -> &'static [&'static str] {
    let is = |name: &str, prefix: &str| word == name || word.starts_with(prefix);
    if is("rich_editor", "RichEditor") {
        &["rich-editor", "editor", "highlight", "math"]
    } else if is("editor", "Editor") || is("diff_view", "Diff") || word == "diff" {
        &["editor", "highlight"]
    } else if is("text_view", "TextView") || is("CodeHighlighter", "Markdown") {
        &["highlight", "math"]
    } else if is("emoji_picker", "Emoji") {
        &["emoji-picker"]
    } else if word == "plot" {
        &["plot"]
    } else if is("terminal", "Terminal") || word == "term" || word == "VtEmulator" {
        &["term"]
    } else {
        &[]
    }
}

/// Whether `word` may make a text view, `nsh-base`'s or one of another
/// crate over it: it has `text_view` or `markdown`, in either case.
fn shows_text(word: &str) -> bool {
    let word = word.replace('_', "").to_ascii_lowercase();
    word.contains("textview") || word.contains("markdown")
}

/// The features `nsh-core`'s names need: those of its updater, and of its
/// WebSocket connections. They are its own, so they count wherever they are.
fn core_features(name: &Name) -> &'static [&'static str] {
    match name.word {
        "prompt_for_update"
        | "set_update_presenter"
        | "UpdatePrompt"
        | "UpdatePromptOptions"
        | "PackageVersion"
        | "UpdaterHost"
        | "UpdaterSink"
        | "UpdaterTransport"
        | "updater_transport"
        | "set_updater_transport"
        | "AndroidUpdater"
        | "AndroidInstallOutcome"
        | "set_android_updater"
        | "nsh_updater" => &["updater"],
        "install_native_websocket"
        | "__websocket"
        | "WebSocketTask"
        | "WebSocketData"
        | "WebSocketRequest"
        | "WebSocketEvent"
        | "WebSocketTransport" => &["websocket"],
        "websocket" if name.path.contains(&"nsh_core") => &["websocket"],
        _ => {
            if name.path.contains(&"nsh_updater") {
                &["updater"]
            } else {
                &[]
            }
        }
    }
}

/// A name in the code: one part of a path, or of a `use` tree.
#[derive(Debug)]
struct Name<'a> {
    /// The parts before it: `["nsh_base", "plot"]` of `line` in
    /// `use nsh_base::{plot::{line, pie}}`.
    path: Vec<&'a str>,
    /// The name; `*` for a glob, and for what only a macro knows
    /// (`nsh_base::$name`).
    word: &'a str,
    /// The name it takes here (`as ui`).
    alias: Option<&'a str>,
    /// The code declares an item by it: `fn editor`, `struct Editor`.
    declared: bool,
    /// That item is a module.
    module: bool,
    /// It follows a `.`: a method or a field.
    method: bool,
    /// It is called: `markdown(…)`, `markdown!(…)`.
    invoked: bool,
    /// A path goes on from it.
    continued: bool,
}

impl<'a> Name<'a> {
    fn parent(&self) -> Option<&'a str> {
        self.path.last().copied()
    }
}

/// The words an item's name follows.
const ITEMS: &[&str] = &[
    "fn", "struct", "enum", "union", "trait", "type", "mod", "const", "static",
];

/// The names of the code `tokens`.
fn names<'a>(tokens: &[&'a str]) -> Vec<Name<'a>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        if is_word(tokens[at]) {
            at = path_names(tokens, at, &[], &mut out);
        } else {
            at += 1;
        }
    }
    out
}

/// Adds the names of the path or `use` tree at `at`, a word, whose parts
/// before it are `prefix`; returns where it ends.
fn path_names<'a>(
    tokens: &[&'a str],
    mut at: usize,
    prefix: &[&'a str],
    out: &mut Vec<Name<'a>>,
) -> usize {
    let token = |at: usize| tokens.get(at).copied().unwrap_or_default();
    let back = |by: usize| at.checked_sub(by).map(token).unwrap_or_default();
    let (before, two_before) = (back(1), back(2));
    let mut path = prefix.to_vec();
    loop {
        let word = token(at);
        let next = token(at + 1);
        let first = path.is_empty();
        out.push(Name {
            path: path.clone(),
            word,
            alias: (next == "as" && is_word(token(at + 2))).then(|| token(at + 2)),
            // Not the type of a pointer, `*const T`.
            declared: first && ITEMS.contains(&before) && two_before != "*",
            module: before == "mod",
            // Not the end of a range, `0..rows`.
            method: first && before == "." && two_before != ".",
            invoked: next == "(" || next == "!" && token(at + 2) != "=",
            continued: next == "::",
        });
        at += 1;
        if next != "::" {
            return at;
        }
        path.push(word);
        at += 1;
        match token(at) {
            "{" => {
                at += 1;
                while at < tokens.len() && token(at) != "}" {
                    if is_word(token(at)) {
                        at = path_names(tokens, at, &path, out);
                    } else {
                        if matches!(token(at), "*" | "$") {
                            out.push(glob(path.clone()));
                        }
                        at += 1;
                    }
                }
                return at + 1;
            }
            "*" | "$" => {
                out.push(glob(path));
                return at + 1;
            }
            next if is_word(next) => {}
            // `Vec::<T>`: what is in it is read by itself.
            _ => return at,
        }
    }
}

fn glob(path: Vec<&str>) -> Name<'_> {
    Name {
        path,
        word: "*",
        alias: None,
        declared: false,
        module: false,
        method: false,
        invoked: false,
        continued: false,
    }
}

fn is_word(token: &str) -> bool {
    token.starts_with(|c: char| c == '_' || c.is_alphanumeric())
}

/// `tokens` without the items under `#[cfg(test)]`.
fn without_tests(tokens: Vec<&str>) -> Vec<&str> {
    const TEST: &[&str] = &["#", "[", "cfg", "(", "test", ")", "]"];
    let mut out = Vec::with_capacity(tokens.len());
    let mut at = 0;
    while at < tokens.len() {
        if !tokens[at..].starts_with(TEST) {
            out.push(tokens[at]);
            at += 1;
            continue;
        }
        at += TEST.len();
        // An item ends with its `;` or its block; a field or a match arm,
        // with its `,` or the end of what it is in.
        let item = starts_item(&tokens[at..]);
        let mut depth = 0usize;
        while let Some(token) = tokens.get(at) {
            match *token {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" if depth == 0 => break,
                ")" | "]" | "}" => depth -= 1,
                _ => {}
            }
            at += 1;
            if depth == 0 && (matches!(*token, ";" | "}") || *token == "," && !item) {
                break;
            }
        }
    }
    out
}

/// Whether `tokens`, after an attribute, start an item or a `let`, rather
/// than a field, a variant or a match arm.
fn starts_item(tokens: &[&str]) -> bool {
    let mut at = 0;
    // Its other attributes and its visibility (`pub(in a::b)`).
    loop {
        let open = match tokens.get(at) {
            Some(&"#") => at + 1,
            Some(&"pub") if tokens.get(at + 1) == Some(&"(") => at + 1,
            Some(&"pub") => {
                at += 1;
                continue;
            }
            _ => break,
        };
        let mut depth = 0usize;
        at = open;
        while let Some(token) = tokens.get(at) {
            at += 1;
            match *token {
                "(" | "[" => depth += 1,
                ")" | "]" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
    }
    let first = tokens.get(at).copied().unwrap_or_default();
    // `r#type: T` is a field.
    tokens.get(at + 1) != Some(&":")
        && (ITEMS.contains(&first)
            || matches!(
                first,
                "use" | "impl" | "let" | "unsafe" | "async" | "extern"
            ))
}

/// The tokens of the Rust code `source`: its words (raw identifiers without
/// `r#`), `::` and each other character. Comments, string and character
/// literals and lifetimes are left out.
pub(super) fn tokens(source: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        let len = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            block_comment(rest)
        } else if c == '"' {
            string(rest)
        } else if c == '\'' {
            quote(rest)
        } else if is_word(rest) {
            let word = rest
                .find(|c: char| c != '_' && !c.is_alphanumeric())
                .unwrap_or(rest.len());
            let after = &rest[word..];
            match &rest[..word] {
                "r" | "br" | "cr" if raw_string(after).is_some() => {
                    word + raw_string(after).unwrap_or_default()
                }
                "r" if after.starts_with('#') => word + 1,
                "b" | "c" if after.starts_with('"') => word,
                "b" if after.starts_with('\'') => word,
                name => {
                    out.push(name);
                    word
                }
            }
        } else {
            let len = if rest.starts_with("::") {
                2
            } else {
                c.len_utf8()
            };
            if !c.is_whitespace() {
                out.push(&rest[..len]);
            }
            len
        };
        rest = &rest[len..];
    }
    out
}

/// The length of the block comment `code` starts with; they nest.
fn block_comment(code: &str) -> usize {
    let mut depth = 0;
    let mut at = 0;
    while let Some(found) = code[at..].find(['/', '*']) {
        at += found;
        if code[at..].starts_with("/*") {
            depth += 1;
            at += 2;
        } else if code[at..].starts_with("*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    code.len()
}

/// The length of the string literal `code` starts with.
fn string(code: &str) -> usize {
    let mut escaped = false;
    for (at, c) in code.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    code.len()
}

/// The length of the raw string whose `r` is before `code` (`#"…"#`), if
/// it is one and not a raw identifier.
fn raw_string(code: &str) -> Option<usize> {
    let hashes = code.len() - code.trim_start_matches('#').len();
    let body = code[hashes..].strip_prefix('"')?;
    let end = format!("\"{}", &code[..hashes]);
    Some(
        body.find(&end)
            .map_or(code.len(), |at| hashes + 1 + at + end.len()),
    )
}

/// The length of the character literal `code` starts with, or of the `'` of
/// a lifetime and its name.
fn quote(code: &str) -> usize {
    let mut chars = code.char_indices().skip(1);
    match (chars.next(), chars.next()) {
        (Some((_, '\\')), Some((_, escaped))) => {
            // `'\''`, `'\n'`, `'\u{1F600}'`.
            let from = 2 + escaped.len_utf8();
            code[from..]
                .find('\'')
                .map_or(code.len(), |at| from + at + 1)
        }
        (Some(_), Some((at, '\''))) => at + 1,
        _ => {
            1 + code[1..]
                .find(|c: char| c != '_' && !c.is_alphanumeric())
                .unwrap_or(code.len() - 1)
        }
    }
}
