//! Design tokens: colors with a light and a dark value, numbers and font
//! families, by name (`muted-foreground`, `radius`, `font-sans`). The core
//! gives no name a meaning but `font-sans`, the app's default font (as
//! Tailwind's `--font-sans` is a page's), and has none of its own: a UI set
//! brings them (`nsh-base`'s theme, through
//! [`super::Registry::tokens_from`]), an app sets its own, an embedding app
//! its own over those ([`crate::Core::set_host_tokens`]).
//!
//! A name is a CSS custom property's without its `--`: Tailwind classes name
//! every token as they name a theme variable (`bg-muted`, `bg-up/30`,
//! `rounded-(--radius)`, `font-(family-name:--font-mono)`;
//! `tailwind/theme.rs`), TS reads them with `nsh`'s `token()`, and Rust
//! components with [`super::tokens`].

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::style::AdaptiveColor;
use crate::{color::Hsla, style::Color};

/// The app's default font family's token: Tailwind's `--font-sans`.
pub const FONT_SANS: &str = "font-sans";

/// The monospaced font family's token: Tailwind's `--font-mono`.
pub const FONT_MONO: &str = "font-mono";

/// Design tokens by name: colors with a value per appearance, numbers and
/// font families. The default has none.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tokens {
    colors: FxHashMap<Box<str>, AdaptiveColor>,
    /// The colors written with others (`var(--primary)`), as written:
    /// laid over or under other tokens, they are worked out again from
    /// the result ([`Tokens::over`]), as CSS custom properties cascade.
    sources: FxHashMap<Box<str>, ColorSource>,
    numbers: FxHashMap<Box<str>, f32>,
    fonts: FxHashMap<Box<str>, Arc<str>>,
}

/// How a color written with others was written, per appearance (`None`:
/// as no color there; the other appearance's color is both's).
#[derive(Debug, Clone, PartialEq)]
struct ColorSource {
    light: Option<Arc<str>>,
    dark: Option<Arc<str>>,
}

/// A token's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    /// A color, per appearance.
    Color(AdaptiveColor),
    /// A number: a length in points, or a unitless quantity.
    Number(f32),
    /// A font family.
    Font(Arc<str>),
}

/// Makes the tokens of a theme file's content (`Some`), or the defaults
/// (`None`), with what of the file it left out (a value it cannot read):
/// how a UI set reads the app's theme ([`super::Registry::tokens_from`]).
/// `Err`: the content is no theme file at all.
pub type TokenSource = fn(Option<&str>) -> Result<(Tokens, Vec<String>), String>;

/// The tokens a surface is drawn with once the app's theme file reaches its
/// root ([`crate::Core::theme_tokens`]). The entry hands the theme to the
/// renderer in the turn of its first render, before the theme's op reaches
/// the core: JS reads the tokens from here meanwhile, so its first render
/// already has them (`token()` of `nsh`).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ThemeTokens {
    /// How the UI sets read a theme file (`None`: none does).
    source: Option<TokenSource>,
    /// The embedding app's tokens, which win over the app's.
    host: Option<Arc<Tokens>>,
}

impl ThemeTokens {
    pub(crate) fn new(source: Option<TokenSource>, host: Option<Arc<Tokens>>) -> Self {
        Self { source, host }
    }

    /// The tokens drawn with when the app's theme file is `json`: its own
    /// under the embedding app's, as the core makes them. `None`: no UI set
    /// reads themes, or `json` is not one (the core reports it when the
    /// theme reaches it).
    pub fn of(&self, json: &str) -> Option<Tokens> {
        let (app, _) = (self.source?)(Some(json)).ok()?;
        Some(self.under_host(app))
    }

    /// [`ThemeTokens::of`] for a theme file that must be read whole (`nsh`'s
    /// `setTheme`): `Err` names each value it cannot read, `; `-separated.
    /// `None`: no UI set reads themes.
    pub fn checked(&self, json: &str) -> Option<Result<Tokens, String>> {
        Some(match (self.source?)(Some(json)) {
            Ok((app, left_out)) if left_out.is_empty() => Ok(self.under_host(app)),
            Ok((_, left_out)) => Err(left_out.join("; ")),
            Err(e) => Err(e),
        })
    }

    /// `app` under the embedding app's tokens.
    fn under_host(&self, app: Tokens) -> Tokens {
        match &self.host {
            Some(host) => host.over(&app),
            None => app,
        }
    }
}

impl Tokens {
    /// The color named `name`.
    pub fn color(&self, name: &str) -> Option<AdaptiveColor> {
        self.colors.get(name).copied()
    }

    /// Sets the color named `name`.
    pub fn set_color(&mut self, name: &str, color: AdaptiveColor) {
        self.sources.remove(name);
        self.colors.insert(name.into(), color);
    }

    /// Keeps how the color named `name` was written in each appearance
    /// when it names others (`var(--primary)`; `None`: as no color there),
    /// after [`Tokens::set_color`] set what it is now: tokens laid over or
    /// under these work it out again ([`Tokens::over`]). For the UI sets
    /// that read theme files.
    #[doc(hidden)]
    pub fn set_color_source(&mut self, name: &str, light: Option<&str>, dark: Option<&str>) {
        self.sources.insert(
            name.into(),
            ColorSource {
                light: light.map(Arc::from),
                dark: dark.map(Arc::from),
            },
        );
    }

    /// The number named `name`.
    pub fn number(&self, name: &str) -> Option<f32> {
        self.numbers.get(name).copied()
    }

    /// Sets the number named `name`.
    pub fn set_number(&mut self, name: &str, value: f32) {
        self.numbers.insert(name.into(), value);
    }

    /// The font family named `name` ([`FONT_SANS`], [`FONT_MONO`], ...).
    pub fn font(&self, name: &str) -> Option<&Arc<str>> {
        self.fonts.get(name)
    }

    /// Sets the font family named `name`.
    pub fn set_font(&mut self, name: &str, family: impl Into<Arc<str>>) {
        self.fonts.insert(name.into(), family.into());
    }

    /// The token named `name`, of any kind (a color first, as classes take
    /// it).
    pub fn get(&self, name: &str) -> Option<Token> {
        if let Some(c) = self.colors.get(name) {
            return Some(Token::Color(*c));
        }
        if let Some(n) = self.numbers.get(name) {
            return Some(Token::Number(*n));
        }
        self.fonts.get(name).cloned().map(Token::Font)
    }

    /// Whether it has no token.
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty()
            && self.sources.is_empty()
            && self.numbers.is_empty()
            && self.fonts.is_empty()
    }

    /// Each color by name.
    pub fn colors(&self) -> impl Iterator<Item = (&str, AdaptiveColor)> {
        self.colors.iter().map(|(k, c)| (&**k, *c))
    }

    /// Each number by name.
    pub fn numbers(&self) -> impl Iterator<Item = (&str, f32)> {
        self.numbers.iter().map(|(k, n)| (&**k, *n))
    }

    /// Each font family by name.
    pub fn fonts(&self) -> impl Iterator<Item = (&str, &Arc<str>)> {
        self.fonts.iter().map(|(k, f)| (&**k, f))
    }

    /// `self` with the tokens of `base` it does not have. The colors of
    /// either written with others (`var(--primary)`) are worked out again
    /// from the result, as CSS custom properties cascade: `base`'s
    /// `ring: var(--primary)` is `self`'s `primary` when `self` sets one,
    /// and `self`'s `var(--brand)` names `base`'s `brand`. One that names
    /// no color there (or itself) keeps the color it had.
    pub fn over(&self, base: &Tokens) -> Tokens {
        let mut out = base.clone();
        for name in self.colors.keys() {
            out.sources.remove(name);
        }
        out.colors
            .extend(self.colors.iter().map(|(k, c)| (k.clone(), *c)));
        out.sources
            .extend(self.sources.iter().map(|(k, s)| (k.clone(), s.clone())));
        out.numbers
            .extend(self.numbers.iter().map(|(k, n)| (k.clone(), *n)));
        out.fonts
            .extend(self.fonts.iter().map(|(k, f)| (k.clone(), f.clone())));
        out.resolve_sources();
        out
    }

    /// Works out each color written with others from the tokens now.
    fn resolve_sources(&mut self) {
        if self.sources.is_empty() {
            return;
        }
        let mut resolved = FxHashMap::default();
        for name in self.sources.keys() {
            self.resolve_source(name, &mut resolved, &mut FxHashSet::default());
        }
        for (name, color) in resolved {
            if let Some(color) = color {
                self.colors.insert(name, color);
            }
        }
    }

    /// The color named `name`, worked out from how it was written if it
    /// names others (each once: `resolved`). One naming itself through
    /// others (`seen`) names no color.
    fn resolve_source(
        &self,
        name: &str,
        resolved: &mut FxHashMap<Box<str>, Option<AdaptiveColor>>,
        seen: &mut FxHashSet<Box<str>>,
    ) -> Option<AdaptiveColor> {
        if let Some(color) = resolved.get(name) {
            return *color;
        }
        let Some(source) = self.sources.get(name) else {
            return self.colors.get(name).copied();
        };
        if !seen.insert(name.into()) {
            return None;
        }
        let mut appearance = |value: Option<&str>, dark: bool| {
            resolve_color_vars(name, value?, |var| {
                let color = self.resolve_source(var, resolved, seen);
                Ok(color.map(|c| if dark { c.dark } else { c.light }))
            })
            .ok()
            .flatten()
        };
        let light = appearance(source.light.as_deref(), false);
        let dark = appearance(source.dark.as_deref(), true);
        seen.remove(name);
        let color = match (light, dark) {
            (Some(light), Some(dark)) => Some(AdaptiveColor { light, dark }),
            (Some(color), None) | (None, Some(color)) => Some(color.into()),
            (None, None) => self.colors.get(name).copied(),
        };
        resolved.insert(name.into(), color);
        color
    }
}

/// The color CSS value `value` (token `name`'s) is, each `var(--x)` in it
/// (`var(--x, fallback)`, in `color-mix()` too) the color `var` gives for
/// `x`, else its fallback. `None`: it is no color, or a `var()` names no
/// color and has no fallback. `Err`: a `var()` that does not read, or
/// what `var` returns. For the UI sets that read theme files.
#[doc(hidden)]
pub fn resolve_color_vars(
    name: &str,
    value: &str,
    mut var: impl FnMut(&str) -> Result<Option<Hsla>, String>,
) -> Result<Option<Hsla>, String> {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find("var(") {
        out.push_str(&rest[..start]);
        let inner = &rest[start + 4..];
        let mut depth = 1;
        let end = inner
            .char_indices()
            .find(|&(_, c)| {
                depth += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                depth == 0
            })
            .map(|(i, _)| i)
            .ok_or_else(|| format!("`{name}`: unclosed var()"))?;
        let (name_of, fallback) = match inner[..end].split_once(',') {
            Some((v, f)) => (v.trim(), Some(f.trim())),
            None => (inner[..end].trim(), None),
        };
        let Some(named) = name_of.strip_prefix("--") else {
            return Err(format!("`{name}`: var() names no `--` variable"));
        };
        match var(named)? {
            Some(c) => out.push_str(&format!("#{:08x}", Color::from(c).0)),
            None => match fallback {
                Some(f) => out.push_str(f),
                None => return Ok(None),
            },
        }
        rest = &inner[end + 1..];
    }
    out.push_str(rest);
    Ok(Color::parse(&out).map(Hsla::from))
}

/// Tokens as apps have them (`nsh-base`'s default theme's and a few of an
/// app's own), for the core's tests.
#[cfg(test)]
pub(crate) fn sample() -> Tokens {
    let mut tokens = Tokens::default();
    for (key, light, dark) in [
        ("background", 0xffffff, 0x0a0a0a),
        ("foreground", 0x0a0a0a, 0xfafafa),
        ("border", 0xe5e5e5, 0x262626),
        ("ring", 0xa3a3a3, 0x525252),
        ("muted", 0xf5f5f5, 0x262626),
        ("muted-foreground", 0x737373, 0xa3a3a3),
        ("accent", 0xf5f5f5, 0x262626),
        ("primary", 0x171717, 0xfafafa),
        ("primary-active", 0x0a0a0a, 0xe5e5e5),
        ("primary-foreground", 0xfafafa, 0x171717),
        ("popover", 0xffffff, 0x0a0a0a),
        ("popover-foreground", 0x0a0a0a, 0xfafafa),
    ] {
        tokens.set_color(key, AdaptiveColor::rgb(light, dark));
    }
    for (key, n) in [("radius", 12.0), ("radius-lg", 16.0), ("font-size", 16.0)] {
        tokens.set_number(key, n);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb;

    #[test]
    fn tokens_over_others_win_and_keep_the_rest() {
        let mut base = Tokens::default();
        base.set_color("primary", rgb(0x111111).into());
        base.set_color("ring", rgb(0x222222).into());
        base.set_number("radius", 12.0);
        base.set_font(FONT_SANS, "Inter");
        let mut top = Tokens::default();
        top.set_color("primary", rgb(0x333333).into());
        top.set_number("radius-card", 10.0);
        top.set_font(FONT_MONO, "Iosevka");
        let tokens = top.over(&base);
        assert_eq!(tokens.color("primary"), Some(rgb(0x333333).into()));
        assert_eq!(tokens.color("ring"), Some(rgb(0x222222).into()));
        assert_eq!(tokens.number("radius"), Some(12.0));
        assert_eq!(tokens.number("radius-card"), Some(10.0));
        assert_eq!(tokens.font(FONT_SANS).map(|f| &**f), Some("Inter"));
        assert_eq!(tokens.font(FONT_MONO).map(|f| &**f), Some("Iosevka"));
        assert!(Tokens::default().is_empty());
    }

    /// A color with a source: `light` / `dark` as written, `color` what it
    /// is now.
    fn derived(tokens: &mut Tokens, name: &str, color: AdaptiveColor, light: &str, dark: &str) {
        tokens.set_color(name, color);
        tokens.set_color_source(name, Some(light), Some(dark));
    }

    #[test]
    fn colors_written_with_others_are_worked_out_again_over_and_under() {
        let mut base = Tokens::default();
        base.set_color("primary", rgb(0x0000ff).into());
        base.set_color("brand", AdaptiveColor::rgb(0x00ff00, 0x008800));
        derived(
            &mut base,
            "ring",
            rgb(0x0000ff).into(),
            "var(--primary)",
            "var(--primary)",
        );
        derived(
            &mut base,
            "edge",
            rgb(0x0000ff).into(),
            "color-mix(in srgb, var(--ring) 50%, transparent)",
            "var(--ring)",
        );
        let mut top = Tokens::default();
        top.set_color("primary", AdaptiveColor::rgb(0xff0000, 0xaa0000));
        // Names a color only `base` has: none of its own yet.
        top.set_color_source("accent", Some("var(--brand)"), Some("var(--brand)"));
        assert!(!top.is_empty());

        let tokens = top.over(&base);
        // `base`'s derivations follow `top`, per appearance and through
        // others.
        assert_eq!(
            tokens.color("ring"),
            Some(AdaptiveColor::rgb(0xff0000, 0xaa0000))
        );
        let edge = tokens.color("edge").unwrap();
        assert_eq!(Color::from(edge.light).0 >> 8, 0xff0000);
        assert!((edge.light.a - 0.5).abs() < 0.01);
        assert_eq!(Color::from(edge.dark).0 >> 8, 0xaa0000);
        // `top`'s names `base`'s.
        assert_eq!(
            tokens.color("accent"),
            Some(AdaptiveColor::rgb(0x00ff00, 0x008800))
        );
        // Laid under others again, they still follow.
        let mut again = Tokens::default();
        again.set_color("brand", rgb(0x123456).into());
        assert_eq!(
            again.over(&tokens).color("accent"),
            Some(rgb(0x123456).into())
        );

        // A plain color wins over a derivation, and stays plain under
        // others.
        let mut plain = Tokens::default();
        plain.set_color("ring", rgb(0x654321).into());
        let tokens = plain.over(&base);
        assert_eq!(tokens.color("ring"), Some(rgb(0x654321).into()));
        assert_eq!(top.over(&tokens).color("ring"), Some(rgb(0x654321).into()));
        // `set_color` drops the source.
        let mut set = base.clone();
        set.set_color("ring", rgb(0x111111).into());
        assert_eq!(top.over(&set).color("ring"), Some(rgb(0x111111).into()));
    }

    #[test]
    fn a_color_naming_nothing_or_itself_keeps_what_it_had() {
        let mut base = Tokens::default();
        derived(&mut base, "a", rgb(0x111111).into(), "var(--b)", "var(--b)");
        base.set_color("b", rgb(0x111111).into());
        derived(
            &mut base,
            "lost",
            rgb(0x222222).into(),
            "var(--gone)",
            "var(--gone)",
        );
        derived(
            &mut base,
            "fallback",
            rgb(0x333333).into(),
            "var(--gone, #444444)",
            "var(--gone, #444444)",
        );
        // One appearance only: that color is both's.
        derived(&mut base, "half", rgb(0x555555).into(), "var(--b)", "12px");
        let mut top = Tokens::default();
        // `b` names `a`, which names `b`.
        top.set_color_source("b", Some("var(--a)"), Some("var(--a)"));
        top.set_color("c", rgb(0x666666).into());
        let tokens = top.over(&base);
        assert_eq!(tokens.color("lost"), Some(rgb(0x222222).into()));
        assert_eq!(tokens.color("fallback"), Some(rgb(0x444444).into()));
        assert_eq!(tokens.color("a"), Some(rgb(0x111111).into()));
        assert_eq!(tokens.color("b"), Some(rgb(0x111111).into()));
        assert_eq!(tokens.color("half"), Some(rgb(0x111111).into()));
        assert_eq!(tokens.color("c"), Some(rgb(0x666666).into()));
        // `resolve_color_vars`' errors.
        let none = |_: &str| Ok(None);
        assert!(resolve_color_vars("x", "var(--a", none).is_err());
        assert!(resolve_color_vars("x", "var(a)", none).is_err());
        assert_eq!(resolve_color_vars("x", "var(--a)", none), Ok(None));
    }
}
