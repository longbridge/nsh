//! What `TextView`'s code blocks and the `Editor` share of syntax
//! highlighting: the kinds of token and their colors, Allsum's reading
//! palette, and (feature `highlight`) syntect's syntaxes, the lookup of a
//! language's syntax and the mapping of TextMate scopes to tokens.
//!
//! Syntect names what it matched with TextMate scopes
//! (`keyword.control.rust`, `string.quoted.double`). Those map to a few
//! kinds of token, each with a light and a dark color, so one parse gives
//! the styles of both appearances and the colors follow the appearance
//! without highlighting again. What maps to nothing keeps the code's own
//! color (the app's).

use std::{cell::RefCell, sync::Arc};

use nsh_core::{
    element::{StyleRefinement, Tokens},
    prelude::*,
};

/// The prefix of the syntax group's tokens: the theme file's
/// `"syntax": { "keyword": { "color": … } }` is token `syntax-keyword`
/// ([`crate::theme`]).
pub(crate) const SYNTAX: &str = "syntax-";
/// The suffix of a key's `font_style` token: 1 italic, 0 normal.
pub(crate) const ITALIC: &str = "-italic";
/// The suffix of a key's `font_weight` token.
pub(crate) const WEIGHT: &str = "-font-weight";

nsh_core::pooled_thread_local! {
    /// The tokens' styles for the tokens last read, by [`Token`].
    static PALETTE: RefCell<Option<(Arc<Tokens>, [StyleRefinement; 12])>> = const { RefCell::new(None) };
}

#[cfg(all(
    feature = "highlight",
    feature = "link-gates",
    not(target_arch = "wasm32")
))]
pub(crate) use self::syntect_syntaxes::install;
#[cfg(all(feature = "highlight", target_arch = "wasm32"))]
pub(crate) use self::syntect_syntaxes::load_async;
#[cfg(feature = "highlight")]
pub(crate) use self::syntect_syntaxes::{
    Parse, find_syntax, loaded, parse_line, plain, scope_token, syntaxes, without_loops,
};

/// What a span of code is, colored alike (as Allsum's `--hl-*` tokens
/// color highlight.js's classes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Without the feature nothing parses code, so nothing makes tokens.
#[cfg_attr(not(feature = "highlight"), allow(dead_code))]
pub(crate) enum Token {
    Comment,
    /// Keywords, the words of operators (`as`, `typeof`), headings.
    Keyword,
    /// Strings, regular expressions, escapes, a diff's added lines.
    String,
    /// Numbers, constants and literals (`true`, `null`).
    Number,
    /// Names of functions and classes.
    Title,
    /// Attributes, parameters, properties, keys, shell variables,
    /// `self` / `this`.
    Attr,
    /// Built-ins: types, functions; tags.
    Built,
    /// A diff's removed lines.
    Deletion,
    Bold,
    Italic,
    /// An operator that is a word (Rust's `as`, `typeof`): colored as a
    /// keyword unless the theme's `syntax.operator` sets its own. One that
    /// is a symbol (`=`) is plain, no token ([`Token::settle`]), so code
    /// is not split into more spans for it.
    Operator,
    /// A grammar's plain `storage.type`, which some give declarations
    /// and types alike (Rust's `let` and `f32`). Settled by its text.
    Storage,
}

#[cfg_attr(not(feature = "highlight"), allow(dead_code))]
impl Token {
    /// The style of the token: the theme's `syntax` group
    /// ([`crate::theme`], GPUI Kit's `SyntaxColors` keys) where it sets the
    /// token's key, else Allsum's reading palette ([`Token::built_in`]).
    /// Reading it subscribes to the theme, as [`nsh_core::element::tokens`]
    /// does; outside an engine (a unit test) it is the built-in palette.
    pub(crate) fn style(self) -> StyleRefinement {
        if nsh_core::element::try_os().is_none() {
            return self.built_in();
        }
        let tokens = nsh_core::element::tokens();
        PALETTE.with_borrow_mut(|palette| match palette {
            Some((of, styles)) if Arc::ptr_eq(of, &tokens) => styles[self as usize].clone(),
            _ => {
                let styles = Self::ALL.map(|t| t.themed(&tokens));
                let style = styles[self as usize].clone();
                *palette = Some((tokens, styles));
                style
            }
        })
    }

    const ALL: [Token; 12] = [
        Self::Comment,
        Self::Keyword,
        Self::String,
        Self::Number,
        Self::Title,
        Self::Attr,
        Self::Built,
        Self::Deletion,
        Self::Bold,
        Self::Italic,
        Self::Operator,
        Self::Storage,
    ];

    /// The key of the token in the theme's `syntax` group (GPUI Kit's
    /// `SyntaxColors` names). A diff's removed lines keep the built-in
    /// color; bold and italic text has no color.
    pub(crate) fn syntax_key(self) -> Option<&'static str> {
        Some(match self {
            Self::Comment => "comment",
            Self::Keyword | Self::Storage => "keyword",
            Self::String => "string",
            Self::Number => "number",
            Self::Title => "title",
            Self::Attr => "attribute",
            Self::Built => "type",
            Self::Operator => "operator",
            Self::Deletion | Self::Bold | Self::Italic => return None,
        })
    }

    /// The token's style in `tokens`: what the theme's `syntax` group
    /// sets for its key, the built-in style for what it leaves out.
    fn themed(self, tokens: &Tokens) -> StyleRefinement {
        let Some(key) = self.syntax_key() else {
            return self.built_in();
        };
        // A word operator takes what the theme sets for keywords when it
        // sets nothing for operators.
        let keys: &[&str] = match self {
            Self::Operator => &[key, "keyword"],
            _ => &[key],
        };
        let color = |suffix: &str| {
            keys.iter()
                .find_map(|k| tokens.color(&format!("{SYNTAX}{k}{suffix}")))
        };
        let number = |suffix: &str| {
            keys.iter()
                .find_map(|k| tokens.number(&format!("{SYNTAX}{k}{suffix}")))
        };
        let color = color("").or(self.built_in_color());
        let italic = number(ITALIC).map_or(self == Self::Comment, |n| n != 0.0);
        let weight = number(WEIGHT);
        let mut s = StyleRefinement::default();
        if let Some(c) = color {
            s = s.text_color(c);
        }
        if italic {
            s = s.italic();
        }
        if let Some(w) = weight {
            s = s.font_weight(FontWeight(w.clamp(1.0, 1000.0) as u16));
        }
        s
    }

    /// The built-in color of the token, light and dark.
    fn built_in_color(self) -> Option<AdaptiveColor> {
        let color = AdaptiveColor::rgb;
        Some(match self {
            Self::Comment => color(0x6e7781, 0x7d7a72),
            Self::Keyword | Self::Operator => color(0x8250df, 0xc4a7ff),
            Self::String => color(0x116329, 0x9fd68a),
            Self::Number => color(0x953800, 0xf5b27a),
            Self::Title => color(0x0550ae, 0x82b8ff),
            Self::Attr => color(0x7d4e00, 0xf0c674),
            Self::Built => color(0x0a7285, 0x6fd3d8),
            Self::Deletion => color(0xcf222e, 0xf87171),
            Self::Bold | Self::Italic | Self::Storage => return None,
        })
    }

    /// Allsum's reading palette (its `--hl-*` tokens), light and dark.
    pub(crate) fn built_in(self) -> StyleRefinement {
        let mut s = StyleRefinement::default();
        if let Some(c) = self.built_in_color() {
            s = s.text_color(c);
        }
        match self {
            Self::Comment | Self::Italic => s.italic(),
            Self::Bold => s.font_weight(FontWeight::BOLD),
            _ => s,
        }
    }

    /// The token of `text` for the tokens its scope leaves open.
    fn settle(self, text: &str) -> Option<Self> {
        const DECLARING: &[&str] = &[
            "let",
            "const",
            "var",
            "static",
            "mut",
            "fn",
            "func",
            "function",
            "def",
            "class",
            "struct",
            "enum",
            "union",
            "trait",
            "impl",
            "type",
            "interface",
            "module",
            "mod",
            "namespace",
            "typedef",
            "val",
            "extern",
            "async",
        ];
        match self {
            Self::Operator => text
                .chars()
                .all(|c| c.is_ascii_alphabetic())
                .then_some(Self::Operator),
            Self::Storage if DECLARING.contains(&text) => Some(Self::Keyword),
            Self::Storage => Some(Self::Built),
            token => Some(token),
        }
    }
}

#[cfg(feature = "highlight")]
mod syntect_syntaxes {
    use std::{
        borrow::Cow,
        cell::RefCell,
        collections::HashMap,
        sync::{LazyLock, OnceLock},
    };

    use syntect::parsing::{
        ParseState, Scope, ScopeStack, ScopeStackOp, SyntaxReference, SyntaxSet,
    };

    use super::Token;

    /// Where parsing stands: syntect's parser and the scopes open there,
    /// what the next line is parsed on from.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct Parse {
        pub(crate) state: ParseState,
        pub(crate) scopes: ScopeStack,
    }

    impl Parse {
        /// At the start of a text in `syntax`.
        pub(crate) fn new(syntax: &SyntaxReference) -> Parse {
            Parse {
                state: ParseState::new(syntax),
                scopes: ScopeStack::new(),
            }
        }
    }

    // SAFETY: with Oniguruma's regexes a parser keeps the captures of the
    // match that pushed a context as an `onig::Region`, which holds raw
    // pointers to arrays it allocated and frees alone; nothing in it is
    // shared or tied to a thread, so it can move to another one (the
    // editor's jobs, `TextView`'s cache). fancy-regex's state is `Send`
    // already.
    unsafe impl Send for Parse {}

    /// Deserializing the syntaxes takes about a millisecond (tens on the
    /// web): once per process, on a blocking thread where the caller can.
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();

    /// What an object's key is in, its quotes included.
    static JSON_KEY: LazyLock<Scope> =
        LazyLock::new(|| Scope::new("meta.mapping.key.json").expect("a scope's name"));

    nsh_core::pooled_thread_local! {
        /// The token of each scope met (building a scope's name is slow).
        static TOKENS: RefCell<HashMap<Scope, Option<Token>>> = RefCell::default();
    }

    /// bat's syntaxes (two-face's), loaded on the first call: syntaxes
    /// that expect each line with its line break.
    #[cfg(not(any(target_arch = "wasm32", feature = "link-gates")))]
    pub(crate) fn syntaxes() -> &'static SyntaxSet {
        SYNTAXES.get_or_init(two_face::syntax::extra_newlines)
    }

    /// What [`parse_line`] reads.
    type Operations = Vec<(usize, ScopeStackOp)>;

    /// What `line` does to the scopes open, by where in it; `None` for a
    /// line syntect cannot parse.
    #[cfg(not(all(feature = "link-gates", not(target_arch = "wasm32"))))]
    pub(crate) fn parse_line(
        state: &mut ParseState,
        line: &str,
        set: &SyntaxSet,
    ) -> Option<Operations> {
        state.parse_line(line, set).ok()
    }

    #[cfg(all(feature = "link-gates", not(target_arch = "wasm32")))]
    pub(crate) use self::gated::{install, parse_line, syntaxes};

    /// The syntaxes' data and the parser with its regexes (Oniguruma), nearly
    /// all of the feature's size, reached only once [`install`] ran: a runner
    /// linked without it has neither, and every language is plain.
    #[cfg(all(feature = "link-gates", not(target_arch = "wasm32")))]
    mod gated {
        use super::{OnceLock, Operations, ParseState, SYNTAXES, SyntaxSet};

        struct Syntect {
            load: fn() -> SyntaxSet,
            parse_line: fn(&mut ParseState, &str, &SyntaxSet) -> Option<Operations>,
        }

        static SYNTECT: OnceLock<Syntect> = OnceLock::new();

        /// The gate's work (`crate::gates::enable_highlight`).
        pub(crate) fn install() {
            // `black_box`: the optimizer would call the only functions ever
            // stored here directly, and the linker could not drop them.
            let _ = SYNTECT.set(std::hint::black_box(Syntect {
                load: two_face::syntax::extra_newlines,
                parse_line: |state, line, set| state.parse_line(line, set).ok(),
            }));
        }

        /// bat's syntaxes, loaded on the first call; none in a runner
        /// linked without them.
        pub(crate) fn syntaxes() -> &'static SyntaxSet {
            SYNTAXES.get_or_init(|| match SYNTECT.get() {
                Some(syntect) => (syntect.load)(),
                None => {
                    crate::syntax::warn_no_highlight();
                    SyntaxSet::default()
                }
            })
        }

        pub(crate) fn parse_line(
            state: &mut ParseState,
            line: &str,
            set: &SyntaxSet,
        ) -> Option<Operations> {
            (SYNTECT.get()?.parse_line)(state, line, set)
        }
    }

    /// `line` as [`parse_line`] reads it: as long, and without what it would
    /// never leave in `syntax` (#9771). In a type, Scala's syntax takes `@`
    /// before an operator for an annotation, which it then does not find,
    /// and syntect 5.3.0 tries the two for good. `~` is an operator's
    /// character too, and starts no annotation. To be removed with a syntect
    /// that ends such lines (trishume/syntect#705, not released yet).
    pub(crate) fn without_loops<'a>(syntax: &SyntaxReference, line: &'a str) -> Cow<'a, str> {
        let mut read = Cow::Borrowed(line);
        if syntax.name == "Scala" {
            for (at, _) in line.match_indices('@') {
                if starts_scala_operator(&line[at + 1..]) {
                    read.to_mut().replace_range(at..at + 1, "~");
                }
            }
        }
        read
    }

    /// Whether `text` starts with an operator that is not one of Scala's
    /// reserved ones (`=`, `=>`, `<-`, ...).
    fn starts_scala_operator(text: &str) -> bool {
        let mut operator = text.chars().take_while(|c| match c {
            '_' | '`' | '\'' | '"' | '.' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' => false,
            // Letters in circles: symbols to the syntax.
            '\u{24B6}'..='\u{24E9}' | '\u{1F130}'..='\u{1F189}' => true,
            c => !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control(),
        });
        // `$` starts a word, and goes on with an operator.
        !matches!(
            (operator.next(), operator.next(), operator.next()),
            (None | Some('$'), ..)
                | (Some('=' | ':' | '@' | '#' | '←' | '⇒'), None, _)
                | (Some('='), Some('>'), None)
                | (Some('<'), Some('-'), None)
        )
    }

    /// bat's syntaxes once [`load_async`] has them, else none (every
    /// language is plain): the web runtime does not carry them.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn syntaxes() -> &'static SyntaxSet {
        static NONE: OnceLock<SyntaxSet> = OnceLock::new();
        SYNTAXES
            .get()
            .unwrap_or_else(|| NONE.get_or_init(SyntaxSet::default))
    }

    /// Loads the syntaxes on the web: from the page's copy of two-face's
    /// dump (`nsh-syntaxes.bin`, which the runtime leaves out), fetched
    /// the first time, after the frame that shows the code plain. False
    /// when the page has none or it is not a dump this syntect reads: code
    /// stays plain.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn load_async() -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};

        /// The page's dump could not be read: not tried again.
        static FAILED: AtomicBool = AtomicBool::new(false);
        // Deserializing blocks the page for tens of milliseconds.
        nsh_core::prelude::next_frame().await;
        if loaded() {
            return true;
        }
        if FAILED.load(Ordering::Relaxed) {
            return false;
        }
        let Some(bytes) = nsh_core::runtime_data::load("syntaxes").await else {
            return false;
        };
        if !loaded() {
            match syntect::dumps::from_uncompressed_data::<SyntaxSet>(&bytes) {
                Ok(set) => {
                    let _ = SYNTAXES.set(set);
                }
                Err(err) => {
                    FAILED.store(true, Ordering::Relaxed);
                    log::warn!("the syntaxes the page has cannot be read: {err}");
                    return false;
                }
            }
        }
        true
    }

    /// Whether the syntaxes are loaded ([`syntaxes`] returns at once).
    pub(crate) fn loaded() -> bool {
        SYNTAXES.get().is_some()
    }

    /// Languages that are plain text.
    pub(crate) fn plain(language: &str) -> bool {
        ["", "text", "txt", "plain", "plaintext"]
            .iter()
            .any(|plain| language.eq_ignore_ascii_case(plain))
    }

    /// The syntax of a language: an extension or a name (case-insensitive),
    /// or one of the other names code fences use. A whole info string
    /// (`ts title="a.ts"`, `rust,ignore`, `ts{1,3}`, `{.python}`) that names
    /// none is read by its first word, as CommonMark, Pandoc and Quarto read
    /// a fence's. Loads the syntaxes.
    pub(crate) fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
        let language = language.trim();
        // The whole string first: some syntaxes' names hold spaces
        // (`Git Commit`).
        named(language).or_else(|| {
            let rest = match language.strip_prefix('{') {
                Some(braced) => braced.strip_prefix('.').unwrap_or(braced),
                None => language,
            };
            let first = rest
                .split(|c: char| c.is_whitespace() || matches!(c, ',' | '{' | '}'))
                .next()?;
            (!first.is_empty()
                && first.len() < language.len()
                && !first.bytes().all(|b| b.is_ascii_digit()))
            .then(|| named(first))
            .flatten()
        })
    }

    fn named(language: &str) -> Option<&'static SyntaxReference> {
        if plain(language) {
            return None;
        }
        // Mostly highlight.js's names, for the languages bat's set has a
        // syntax of.
        let alias = match language.to_ascii_lowercase().as_str() {
            "shell" | "console" | "shellscript" | "shellsession" => "sh",
            "golang" => "go",
            // TSX reads JSX too (no JSX grammar of its own here).
            "jsx" | "javascriptreact" => "tsx",
            "mjs" | "cjs" => "js",
            "c++" => "cpp",
            "c#" | "csharp" => "cs",
            // `fs` is GLSL's extension too.
            "f#" | "fsharp" => "F#",
            "jsonc" | "json5" => "json",
            "objective-c" | "objectivec" | "objc" | "obj-c" => "m",
            "obj-c++" => "mm",
            "docker" | "containerfile" => "Dockerfile",
            "make" => "Makefile",
            "vue" | "svelte" => "html",
            "plist" | "xsl" | "atom" | "xjb" | "wsf" => "xml",
            "mkd" | "mkdown" | "gfm" | "mdx" => "md",
            "ipython" | "python3" => "py",
            "php-template" => "php",
            "nginxconf" => "nginx",
            "apache" | "apacheconf" => "htaccess",
            "fortran" => "f90",
            "scheme" => "scm",
            "delphi" => "pas",
            "x86asm" => "asm",
            "dos" => "bat",
            "osascript" => "applescript",
            "django" => "jinja",
            _ => language,
        };
        syntaxes()
            .find_syntax_by_token(alias)
            .filter(|syntax| syntax.name != "Plain Text")
    }

    /// The token of `text` (what syntect matched) under `scopes`: that of
    /// its innermost scope that has one, settled by the text.
    pub(crate) fn scope_token(scopes: &ScopeStack, text: &str) -> Option<Token> {
        let token = TOKENS.with_borrow_mut(|names| {
            scopes
                .as_slice()
                .iter()
                .rev()
                .find_map(|scope| *names.entry(*scope).or_insert_with(|| token(*scope)))
        });
        // A JSON key is a string inside its own scope: the string is the innermost.
        let token = match token {
            Some(Token::String) if scopes.as_slice().contains(&*JSON_KEY) => Some(Token::Attr),
            token => token,
        };
        token.and_then(|token| token.settle(text.trim()))
    }

    /// The token of a TextMate scope, or `None` to let an enclosing scope
    /// decide. The website's Shiki themes (`website/src/*.theme.json`)
    /// color the same scopes alike.
    fn token(scope: Scope) -> Option<Token> {
        let scope = scope.build_string();
        let is = |prefix: &str| {
            scope
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        let token = if is("meta.object-literal.key") || is("meta.mapping.key") {
            Token::Attr
        } else if is("punctuation") || is("invalid") || is("meta") || is("source") || is("text") {
            // Delimiters belong to what they delimit; the rest are
            // containers with no color of their own.
            return None;
        } else if is("comment") {
            Token::Comment
        } else if is("string") || is("constant.character.escape") {
            Token::String
        } else if is("constant")
            || is("support.constant")
            || is("variable.other.constant")
            || is("entity.name.constant")
        {
            Token::Number
        } else if is("support.type.property-name")
            || is("entity.other.attribute-name")
            || is("variable.parameter")
            || is("variable.language")
            || is("variable.other.property")
            || is("variable.other.object.property")
            || is("variable.other.member")
            || is("entity.name.tag.yaml")
            || is("entity.name.tag.toml")
            || (is("variable.other") && scope.ends_with(".shell"))
        {
            Token::Attr
        } else if is("support.function.builtin")
            || is("support.macro")
            || is("support.type")
            || is("entity.name.tag")
        {
            Token::Built
        } else if is("keyword.operator") {
            // Words are keywords (`as`, `typeof`, `in`), symbols are plain.
            Token::Operator
        } else if is("storage.type") {
            // `storage.type.function.rust` declares, `storage.type.numeric.go`
            // is a type, `storage.type.rust` is either.
            match scope.split('.').count() {
                ..=3 => Token::Storage,
                _ if [
                    "class",
                    "enum",
                    "function",
                    "impl",
                    "interface",
                    "module",
                    "namespace",
                    "struct",
                    "trait",
                    "type.type",
                    "union",
                    "def",
                    "fn",
                ]
                .iter()
                .any(|kind| scope[13..].starts_with(kind)) =>
                {
                    Token::Keyword
                }
                _ => Token::Built,
            }
        } else if is("keyword")
            || is("storage")
            || is("entity.name.section")
            || is("markup.heading")
        {
            Token::Keyword
        } else if is("entity.name")
            || is("entity.other.inherited-class")
            || is("support.function")
            || is("support.class")
            || is("variable.function")
        {
            Token::Title
        } else if is("markup.inserted") {
            Token::String
        } else if is("markup.deleted") {
            Token::Deletion
        } else if is("markup.bold") {
            Token::Bold
        } else if is("markup.italic") {
            Token::Italic
        } else {
            return None;
        };
        Some(token)
    }
}

/// Logs once that code is shown plain because the feature `highlight` is off.
#[cfg(any(not(feature = "highlight"), feature = "link-gates"))]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn warn_no_highlight() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        log::warn!(
            "code is shown unhighlighted: `features` in nsh.json leaves `highlight` out, or nsh-base was built without it"
        )
    });
}

#[cfg(test)]
mod theme_tests {
    use nsh_core::{element::StyleRefinement, prelude::*};

    use super::Token;

    fn tokens(json: &str) -> nsh_core::element::Tokens {
        let (tokens, ignored) = crate::theme::read_tokens(Some(json)).unwrap();
        assert!(ignored.is_empty(), "{ignored:?}");
        tokens
    }

    #[test]
    fn the_syntax_group_colors_its_keys_and_leaves_the_rest_built_in() {
        let t = tokens(
            r##"{ "cssVars": {
                "light": { "syntax": {
                    "keyword": { "color": "#d73a49" },
                    "comment": { "color": "#6a737d", "font_style": "normal" },
                    "title": { "font_weight": 600 }
                } },
                "dark": { "syntax": { "keyword": { "color": "#ff7b72" } } }
            } }"##,
        );
        let s = StyleRefinement::default();
        let keyword = s.clone().text_color(AdaptiveColor::rgb(0xd73a49, 0xff7b72));
        assert_eq!(Token::Keyword.themed(&t), keyword);
        // Storage words and operators are keywords in GPUI Kit's names.
        assert_eq!(Token::Storage.themed(&t), keyword);
        // A word operator follows keywords while `operator` is unset.
        assert_eq!(Token::Operator.themed(&t), keyword);
        assert_eq!(
            Token::Comment.themed(&t),
            s.clone().text_color(AdaptiveColor::rgb(0x6a737d, 0x6a737d))
        );
        // Only the weight is set: the color stays the built-in one.
        assert_eq!(
            Token::Title.themed(&t),
            s.clone()
                .text_color(AdaptiveColor::rgb(0x0550ae, 0x82b8ff))
                .font_weight(FontWeight(600))
        );
        for token in [
            Token::String,
            Token::Number,
            Token::Attr,
            Token::Built,
            Token::Deletion,
        ] {
            assert_eq!(token.themed(&t), token.built_in(), "{token:?}");
        }
    }

    #[test]
    fn a_word_operator_takes_the_operator_key_over_the_keyword_one() {
        let t = tokens(
            r##"{ "cssVars": { "theme": { "syntax": {
                "keyword": { "color": "#d73a49" },
                "operator": { "color": "#005cc5", "font_style": "italic" }
            } } } }"##,
        );
        assert_eq!(
            Token::Operator.themed(&t),
            StyleRefinement::default()
                .text_color(AdaptiveColor::rgb(0x005cc5, 0x005cc5))
                .italic()
        );
    }

    #[test]
    fn without_a_syntax_group_every_token_is_built_in() {
        let t = crate::theme::read_tokens(None).unwrap().0;
        for token in Token::ALL {
            assert_eq!(token.themed(&t), token.built_in(), "{token:?}");
        }
    }

    #[test]
    fn what_the_syntax_group_cannot_read_is_left_out() {
        let (t, ignored) = crate::theme::read_tokens(Some(
            r#"{ "cssVars": { "light": { "syntax": {
                "tag": { "color": "red" },
                "string": { "color": "red", "font_style": "oblique" }
            } } } }"#,
        ))
        .unwrap();
        assert_eq!(ignored.len(), 2, "{ignored:?}");
        assert!(t.color("syntax-string").is_some());
        assert!(t.color("syntax-tag").is_none());
    }
}
