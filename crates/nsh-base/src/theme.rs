//! The theme of NSH apps' UI: shadcn/ui's design tokens, exactly. The
//! surfaces and roles (`background`, `card`, `popover`, `primary`,
//! `secondary`, `muted`, `accent`), each with the color of what is drawn on
//! it (`-foreground`), `destructive`, `border`, `input`, `ring`, the charts'
//! colors (`chart-1` to `chart-5`), the sidebar's (`sidebar`, ...), each
//! with a light and a dark value, and the corner radius (`radius`): the
//! fields of [`Theme`], with its fonts, Tailwind's `font-sans` and
//! `font-mono`, which the default leaves to the system.
//!
//! A theme file is shadcn's `cssVars`, as a registry item has them (what
//! tweakcn and shadcn's themes export): `{ "cssVars": { "theme": { … },
//! "light": { "primary": "oklch(0.205 0 0)", … }, "dark": { … } } }`,
//! values as CSS writes them (colors, `var(--ring)`, `color-mix()`,
//! lengths in `rem` or `px`, font family lists). An app's
//! (`nsh.json` `"theme"`) goes over the default ([`DEFAULT_THEME`], shadcn's
//! `neutral`); names it adds (`surface`, `up`, `radius-card`) are the app's
//! own tokens, as variables a CSS theme adds are.
//!
//! The core keeps the result as design tokens ([`Tokens`]), which Tailwind
//! classes name (`bg-primary`, `bg-up/30`, `rounded-(--radius)`) and TS
//! reads (`token()` of `nsh`); it reads `nsh.json`'s theme with
//! [`tokens_of`], which `nsh/base`'s registry brings. What draws with them
//! is the app's: no component of `nsh/base` reads them, but for the
//! default reading typography of `TextView`.

use std::sync::{Arc, LazyLock};

use nsh_core::{
    Color, JsonValue,
    color::Hsla,
    element::{AdaptiveColor, FONT_MONO, FONT_SANS, SharedString, Tokens},
    geometry::{Points, px},
};
use rustc_hash::{FxHashMap, FxHashSet};

/// The default theme file: shadcn/ui's `neutral` theme.
pub const DEFAULT_THEME: &str = include_str!("default-theme.json");

static DEFAULT: LazyLock<Theme> = LazyLock::new(|| Theme::of(Arc::new(DEFAULT_TOKENS.clone())));

/// Points per `rem`, as Tailwind's theme has them.
const REM: f32 = 16.0;

/// A theme file that does not parse.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeError(pub String);

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ThemeError {}

thread_local! {
    /// The theme of the tokens last read: `theme()` makes one only when
    /// the tokens change.
    static CURRENT: std::cell::RefCell<Option<Arc<Theme>>> = const { std::cell::RefCell::new(None) };
}

/// The theme the app is drawn with (reading it subscribes: a new theme
/// reaches what read it).
pub fn theme() -> Arc<Theme> {
    let tokens = nsh_core::element::tokens();
    CURRENT.with_borrow_mut(|current| match current {
        Some(theme) if Arc::ptr_eq(&theme.tokens, &tokens) => theme.clone(),
        _ => current.insert(Arc::new(Theme::of(tokens))).clone(),
    })
}

/// The tokens of theme file `json` over the default's (`None`: the
/// default's); what it cannot read is logged and left out.
pub fn tokens_of(json: Option<&str>) -> Result<Tokens, String> {
    let (tokens, ignored) = read_tokens(json)?;
    for what in ignored {
        log::warn!("theme: {what}, ignored");
    }
    Ok(tokens)
}

/// [`tokens_of`] with what it left out: how the core reads `nsh.json`'s
/// `"theme"`, and checks one an app sets while it runs (`setTheme`)
/// ([`nsh_core::element::Registry::tokens_from`]).
pub(crate) fn read_tokens(json: Option<&str>) -> Result<(Tokens, Vec<String>), String> {
    match json {
        Some(json) => {
            let (theme, ignored) = Theme::from_json_lenient(json).map_err(|e| e.0)?;
            Ok((theme.into_tokens(), ignored))
        }
        None => Ok((Theme::default().into_tokens(), Vec::new())),
    }
}

macro_rules! theme {
    ($( $(#[doc = $doc:literal])* $name:ident = $key:literal ),* $(,)?) => {
        /// A theme: shadcn/ui's tokens, each a field, and the app's own
        /// ones by name ([`Theme::color`], [`Theme::number`],
        /// [`Theme::font`]).
        #[derive(Debug, Clone, PartialEq)]
        #[non_exhaustive]
        pub struct Theme {
            $(
                $(#[doc = $doc])*
                #[doc = concat!("\n\nToken `", $key, "`.")]
                pub $name: AdaptiveColor,
            )*
            /// The corner radius.
            ///
            /// Token `radius`.
            pub radius: Points,
            /// The app's font family, which text is drawn with unless it
            /// sets its own (`None`: the system's): Tailwind's `--font-sans`,
            /// which a theme may set.
            ///
            /// Token `font-sans`.
            pub font_sans: Option<SharedString>,
            /// The monospaced font family (`None`: the system's): Tailwind's
            /// `--font-mono`.
            ///
            /// Token `font-mono`.
            pub font_mono: Option<SharedString>,
            tokens: Arc<Tokens>,
        }

        impl Theme {
            /// The theme of `tokens`: shadcn's tokens they leave out
            /// (an embedding app's may) are the default's.
            fn of(tokens: Arc<Tokens>) -> Self {
                let default = |name: &str| DEFAULT_TOKENS.color(name);
                let color = |name: &str| {
                    tokens
                        .color(name)
                        .or_else(|| default(name))
                        .unwrap_or(AdaptiveColor::TRANSPARENT)
                };
                Theme {
                    $( $name: color($key), )*
                    radius: px(tokens
                        .number("radius")
                        .or_else(|| DEFAULT_TOKENS.number("radius"))
                        .unwrap_or(0.0)),
                    font_sans: tokens.font(FONT_SANS).cloned().map(SharedString::from),
                    font_mono: tokens.font(FONT_MONO).cloned().map(SharedString::from),
                    tokens,
                }
            }
        }
    };
}

/// The default theme's tokens, which [`Theme::of`] falls back on (the
/// default [`Theme`] is made of them).
static DEFAULT_TOKENS: LazyLock<Tokens> = LazyLock::new(|| {
    let mut tokens = Tokens::default();
    let ignored = apply(&mut tokens, DEFAULT_THEME).expect("the default theme parses");
    debug_assert!(ignored.is_empty(), "the default theme: {ignored:?}");
    tokens
});

theme! {
    /// The app's background.
    background = "background",
    /// Text and icons on [`Theme::background`].
    foreground = "foreground",
    /// Cards.
    card = "card",
    /// Text on [`Theme::card`].
    card_foreground = "card-foreground",
    /// Popovers, menus, tooltips.
    popover = "popover",
    /// Text on [`Theme::popover`].
    popover_foreground = "popover-foreground",
    /// The main action.
    primary = "primary",
    /// Text on [`Theme::primary`].
    primary_foreground = "primary-foreground",
    /// Secondary actions.
    secondary = "secondary",
    /// Text on [`Theme::secondary`].
    secondary_foreground = "secondary-foreground",
    /// Muted surfaces.
    muted = "muted",
    /// Secondary text: hints, captions, placeholders.
    muted_foreground = "muted-foreground",
    /// What is hovered or focused: menu items, list rows.
    accent = "accent",
    /// Text on [`Theme::accent`].
    accent_foreground = "accent-foreground",
    /// Destructive actions and errors.
    destructive = "destructive",
    /// Borders and dividers.
    border = "border",
    /// The borders of inputs.
    input = "input",
    /// Focus rings.
    ring = "ring",
    /// A chart's first series.
    chart_1 = "chart-1",
    /// A chart's second series.
    chart_2 = "chart-2",
    /// A chart's third series.
    chart_3 = "chart-3",
    /// A chart's fourth series.
    chart_4 = "chart-4",
    /// A chart's fifth series.
    chart_5 = "chart-5",
    /// The sidebar.
    sidebar = "sidebar",
    /// Text on [`Theme::sidebar`].
    sidebar_foreground = "sidebar-foreground",
    /// The sidebar's main action.
    sidebar_primary = "sidebar-primary",
    /// Text on [`Theme::sidebar_primary`].
    sidebar_primary_foreground = "sidebar-primary-foreground",
    /// What is hovered or focused in the sidebar.
    sidebar_accent = "sidebar-accent",
    /// Text on [`Theme::sidebar_accent`].
    sidebar_accent_foreground = "sidebar-accent-foreground",
    /// The sidebar's borders.
    sidebar_border = "sidebar-border",
    /// Focus rings in the sidebar.
    sidebar_ring = "sidebar-ring",
}

impl Default for Theme {
    /// The default theme ([`DEFAULT_THEME`]).
    fn default() -> Self {
        DEFAULT.clone()
    }
}

impl Theme {
    /// The default theme with theme file `json` over it. What it cannot
    /// read (a section or value of a form it does not know, a color naming
    /// itself) is left out and the rest applies: a bundle made by a newer
    /// NSH keeps its theme on an older runtime. Only text that is not JSON
    /// is an error.
    pub fn from_json(json: &str) -> Result<Self, ThemeError> {
        Self::from_json_lenient(json).map(|(theme, _)| theme)
    }

    /// [`Theme::from_json`], with what it left out, which the toolchain
    /// warns of (a newer NSH's, or a typo) and the runtime logs.
    pub fn from_json_lenient(json: &str) -> Result<(Self, Vec<String>), ThemeError> {
        let mut tokens = DEFAULT_TOKENS.clone();
        let ignored = apply(&mut tokens, json)?;
        Ok((Self::of(Arc::new(tokens)), ignored))
    }

    /// The color named `name` (any the theme sets: shadcn's, the app's).
    pub fn color(&self, name: &str) -> Option<AdaptiveColor> {
        self.tokens.color(name)
    }

    /// The highlight of a selection, the one every component draws: the
    /// app's `selection` color if the theme sets one, else `primary` at
    /// 22 %.
    pub fn selection(&self) -> AdaptiveColor {
        self.color("selection")
            .unwrap_or_else(|| self.primary.opacity(0.22))
    }

    /// The number named `name` (any the theme sets).
    pub fn number(&self, name: &str) -> Option<f32> {
        self.tokens.number(name)
    }

    /// The font family named `name` (any the theme sets; its sans and mono
    /// ones are [`Theme::font_sans`] and [`Theme::font_mono`]).
    pub fn font(&self, name: &str) -> Option<Arc<str>> {
        self.tokens.font(name).cloned()
    }

    /// Sets the color named `name` (one of shadcn's sets its field).
    pub fn set_color(&mut self, name: &str, color: AdaptiveColor) {
        self.edit(|t| t.set_color(name, color));
    }

    /// Sets the number named `name` (`radius` sets its field).
    pub fn set_number(&mut self, name: &str, value: f32) {
        self.edit(|t| t.set_number(name, value));
    }

    /// Sets the font family named `name`.
    pub fn set_font(&mut self, name: &str, family: impl Into<Arc<str>>) {
        self.edit(|t| t.set_font(name, family));
    }

    /// Its design tokens.
    pub fn tokens(&self) -> &Tokens {
        &self.tokens
    }

    /// Its design tokens, for the core ([`nsh_core::element::Root::tokens`],
    /// an engine's host theme).
    pub fn into_tokens(self) -> Tokens {
        Arc::unwrap_or_clone(self.tokens)
    }

    /// Changes the tokens with `f`, and the fields with them.
    fn edit(&mut self, f: impl FnOnce(&mut Tokens)) {
        let mut tokens = std::mem::take(&mut self.tokens);
        f(Arc::make_mut(&mut tokens));
        *self = Self::of(tokens);
    }
}

impl From<Theme> for Tokens {
    fn from(theme: Theme) -> Self {
        theme.into_tokens()
    }
}

/// Whether `value` is written as a color, which a theme means as one: a hex
/// color, a CSS color function or a `var()` alone. A value of no kind a
/// token has (a shadow, a length in `em`) is not.
fn written_as_color(value: &str) -> bool {
    let value = value.trim();
    if value.starts_with('#') {
        return true;
    }
    let Some((function, rest)) = value.split_once('(') else {
        return false;
    };
    if !matches!(
        function.trim().to_ascii_lowercase().as_str(),
        "rgb"
            | "rgba"
            | "hsl"
            | "hsla"
            | "hwb"
            | "lab"
            | "lch"
            | "oklab"
            | "oklch"
            | "color"
            | "color-mix"
            | "light-dark"
            | "var"
    ) {
        return false;
    }
    if value.ends_with(')') {
        return true;
    }
    // A shadow may start with a color function. Its next component need
    // not be separated by whitespace, but an attached bare name other than inset
    // cannot follow the color.
    let mut depth = 1;
    for (i, c) in rest.char_indices() {
        depth += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        if depth == 0 {
            let suffix = &rest[i + 1..];
            let end = suffix
                .find(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .unwrap_or(suffix.len());
            let (name, tail) = suffix.split_at(end);
            return name
                .trim_start_matches('-')
                .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || !c.is_ascii())
                && !name.eq_ignore_ascii_case("inset")
                && !tail.starts_with(['(', '\\']);
        }
    }
    true
}

/// A CSS length in points: `0.625rem`, `10px`, `10`.
fn length(value: &str) -> Option<f32> {
    let value = value.trim();
    let (number, scale) = if let Some(n) = value.strip_suffix("rem") {
        (n, REM)
    } else if let Some(n) = value.strip_suffix("px") {
        (n, 1.0)
    } else {
        (value, 1.0)
    };
    number
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
        .map(|n| n * scale)
}

/// The family of a CSS `font-family` list that the platform draws with:
/// its first, unquoted (`None`: a generic family, the system's font).
fn font_family(value: &str) -> Option<&str> {
    let first = value.split(',').next()?.trim().trim_matches(['"', '\'']);
    let generic = matches!(
        first,
        "" | "sans-serif"
            | "serif"
            | "system-ui"
            | "ui-sans-serif"
            | "ui-serif"
            | "-apple-system"
            | "BlinkMacSystemFont"
    );
    (!generic).then_some(first)
}

/// The tokens theme file `json` sets, and only those: an embedding app's
/// overrides of the app's theme (the platforms' `AppView`s, the iOS and
/// Android SDKs), which win over the app's tokens of the same names and
/// leave its others as they are (`Core::set_host_tokens`). The file is the
/// one [`Theme::from_json`] reads, shadcn's `cssVars`.
///
/// Laid over the app's tokens ([`Tokens::over`]), the overrides go over
/// its theme as written, and what derives from them follows, as CSS custom
/// properties cascade: the app's `ring: var(--primary)` is the overrides'
/// `primary` when they set one, a color they name (`var(--brand)`) and do
/// not set is the app's, and one they give only in `dark` keeps the app's
/// light color. Read alone, what they leave to the app is the default
/// theme's, or none when the default has no such color.
pub fn theme_overrides(json: &str) -> Result<Tokens, ThemeError> {
    let mut tokens = Tokens::default();
    for what in apply_onto(&mut tokens, &DEFAULT_TOKENS, json, Layer::Overrides)? {
        log::warn!("theme overrides: {what}, ignored");
    }
    Ok(tokens)
}

/// What a theme file is read as.
#[derive(Clone, Copy, PartialEq)]
enum Layer {
    /// A whole theme, over the default.
    Theme,
    /// An embedding app's overrides, laid over the app's tokens later: a
    /// color they name may be the app's, so one `base` does not have is
    /// not reported.
    Overrides,
}

/// Applies theme file `json` (shadcn's `cssVars`) over `tokens`.
fn apply(tokens: &mut Tokens, json: &str) -> Result<Vec<String>, ThemeError> {
    let base = tokens.clone();
    apply_onto(tokens, &base, json, Layer::Theme)
}

/// Sets the tokens of theme file `json` in `tokens`; a color it names and
/// does not set is `base`'s. Returns what it left out.
fn apply_onto(
    tokens: &mut Tokens,
    base: &Tokens,
    json: &str,
    layer: Layer,
) -> Result<Vec<String>, ThemeError> {
    let value: JsonValue =
        serde_json::from_str(json).map_err(|e| ThemeError(format!("not JSON: {e}")))?;
    let mut ignored = Vec::new();
    match value.get("cssVars") {
        Some(vars) if vars.is_object() => apply_css_vars(tokens, base, vars, layer, &mut ignored),
        Some(_) => ignored.push("cssVars: expected an object".into()),
        None => ignored.push("no shadcn `{ \"cssVars\": { ... } }`".into()),
    }
    Ok(ignored)
}

/// Applies shadcn's `cssVars`: `theme`'s values in both appearances,
/// `light`'s in the light one (and the dark one when `dark` leaves them
/// out), `dark`'s in the dark one. A color may name another
/// (`var(--ring)`, in `color-mix()` too) of the same appearance: the
/// file's or the one under it. Values of no kind a token has (shadows,
/// letter spacing) are left out, as they are of no Tailwind utility NSH
/// draws with a token. A value written as a color that is none is left
/// out, and one that is no color where the other appearance has a color
/// gives way to that color; both are listed in `ignored`. A color naming
/// others, or an override's given in `dark` only, keeps how it was written
/// ([`Tokens::set_color_source`]), so it follows the tokens laid over or
/// under these, per appearance.
fn apply_css_vars(
    tokens: &mut Tokens,
    base: &Tokens,
    vars: &JsonValue,
    layer: Layer,
    ignored: &mut Vec<String>,
) {
    let mut section = |name: &str| -> FxHashMap<String, String> {
        let Some(v) = vars.get(name) else {
            return FxHashMap::default();
        };
        let JsonValue::Object(fields) = v else {
            ignored.push(format!("cssVars.{name}: expected an object"));
            return FxHashMap::default();
        };
        let mut out = FxHashMap::default();
        for (key, value) in fields {
            match value {
                JsonValue::Null => {}
                JsonValue::String(s) => {
                    out.insert(key.clone(), s.clone());
                }
                JsonValue::Number(n) => {
                    out.insert(key.clone(), n.to_string());
                }
                v => ignored.push(format!(
                    "cssVars.{name}.{key}: expected a CSS value, got {v}"
                )),
            }
        }
        out
    };
    let (both, light, dark) = (section("theme"), section("light"), section("dark"));
    let mut light_vars = both.clone();
    light_vars.extend(light.iter().map(|(k, v)| (k.clone(), v.clone())));
    let mut dark_vars = light_vars.clone();
    dark_vars.extend(dark.iter().map(|(k, v)| (k.clone(), v.clone())));

    let mut names: Vec<&String> = light_vars.keys().chain(dark.keys()).collect();
    names.sort();
    names.dedup();
    for name in names {
        let value = dark_vars.get(name).or_else(|| light_vars.get(name));
        let Some(value) = value else { continue };
        if name.starts_with("font-") {
            if let Some(family) = font_family(value) {
                tokens.set_font(name, family);
            }
            continue;
        }
        let resolve = |vars: &FxHashMap<String, String>, dark: bool| {
            resolve_color(name, vars, base, dark, &mut FxHashSet::default())
        };
        let (light, dark) = match (resolve(&light_vars, false), resolve(&dark_vars, true)) {
            (Ok(light), Ok(dark)) => (light, dark),
            (Err(e), _) | (_, Err(e)) => {
                ignored.push(e.0);
                continue;
            }
        };
        // An override's `var()` naming a color `base` does not have may
        // name the app's: it is worked out when laid over them. One naming
        // a number (`var(--radius)`) is no color anywhere.
        let deferred = |v: &str| {
            layer == Layer::Overrides && v.contains("var(") && !names_a_non_color(v, base)
        };
        let reported = |v: &str| !deferred(v);
        match (light, dark) {
            (Some(l), Some(d)) => tokens.set_color(name, AdaptiveColor { light: l, dark: d }),
            (Some(c), None) | (None, Some(c)) => {
                // Set in one appearance only, the color is both's; given in
                // the other too, that value is no color.
                let (other, vars) = match light {
                    Some(_) => ("dark", &dark_vars),
                    None => ("light", &light_vars),
                };
                if let Some(v) = vars.get(name).filter(|v| reported(v)) {
                    ignored.push(format!(
                        "`{name}`: {v} is no color in the {other} appearance"
                    ));
                }
                tokens.set_color(name, c.into());
            }
            (None, None) => {
                if let Some(n) = length(value) {
                    tokens.set_number(name, n);
                }
                let mut given: Vec<&String> = [light_vars.get(name), dark_vars.get(name)]
                    .into_iter()
                    .flatten()
                    .collect();
                given.dedup();
                for v in given
                    .into_iter()
                    .filter(|v| written_as_color(v) && reported(v))
                {
                    ignored.push(format!("`{name}`: {v} is no color"));
                }
            }
        }
        let (light_value, dark_value) = (light_vars.get(name), dark_vars.get(name));
        let given = [light_value, dark_value].into_iter().flatten();
        let mut derived = given.filter(|v| v.contains("var(") && written_as_color(v));
        let colored = light.is_some() || dark.is_some();
        // Given in `dark` only, an override's light color is the app's.
        let dark_only = layer == Layer::Overrides && light_value.is_none() && colored;
        if derived.any(|v| colored || deferred(v)) || dark_only {
            // Not written in `light`: an override leaves it to the tokens
            // it is laid over; a whole theme has what is under it now (the
            // default's), which stays its own over others' tokens.
            let light_value = match (light_value, layer) {
                (Some(value), _) => Some(value.clone()),
                (None, Layer::Overrides) => None,
                (None, Layer::Theme) => tokens
                    .color(name)
                    .map(|c| format!("#{:08x}", Color::from(c.light).0)),
            };
            tokens.set_color_source(name, light_value.as_deref(), dark_value.map(String::as_str));
        }
    }
}

/// Whether CSS value `value` names a token of `base` that is no color (a
/// number, a font family).
fn names_a_non_color(value: &str, base: &Tokens) -> bool {
    let mut found = false;
    let _ = nsh_core::element::resolve_color_vars("", value, |var| {
        found |= base.color(var).is_none() && base.get(var).is_some();
        Ok(Some(Hsla::default()))
    });
    found
}

/// The color `name` is in `vars` (of one appearance), with the colors it
/// names (`var(--x)`, `var(--x, fallback)`) resolved: the file's, else
/// `base`'s. `None` when it is no color. A name that names itself is an
/// error.
fn resolve_color(
    name: &str,
    vars: &FxHashMap<String, String>,
    base: &Tokens,
    dark: bool,
    seen: &mut FxHashSet<String>,
) -> Result<Option<Hsla>, ThemeError> {
    let Some(value) = vars.get(name) else {
        return Ok(base
            .color(name)
            .map(|c| if dark { c.dark } else { c.light }));
    };
    if !seen.insert(name.to_owned()) {
        return Err(ThemeError(format!("`{name}` names itself")));
    }
    let color = nsh_core::element::resolve_color_vars(name, value, |var| {
        resolve_color(var, vars, base, dark, seen).map_err(|e| e.0)
    })
    .map_err(ThemeError)?;
    seen.remove(name);
    Ok(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(c: Hsla) -> u32 {
        Color::from(c).0 >> 8
    }

    /// shadcn's names, every one: the default theme has these and no
    /// other.
    const SHADCN: &[&str] = &[
        "background",
        "foreground",
        "card",
        "card-foreground",
        "popover",
        "popover-foreground",
        "primary",
        "primary-foreground",
        "secondary",
        "secondary-foreground",
        "muted",
        "muted-foreground",
        "accent",
        "accent-foreground",
        "destructive",
        "border",
        "input",
        "ring",
        "chart-1",
        "chart-2",
        "chart-3",
        "chart-4",
        "chart-5",
        "sidebar",
        "sidebar-foreground",
        "sidebar-primary",
        "sidebar-primary-foreground",
        "sidebar-accent",
        "sidebar-accent-foreground",
        "sidebar-border",
        "sidebar-ring",
    ];

    #[test]
    fn the_default_theme_is_shadcns_neutral() {
        let theme = Theme::default();
        let mut colors: Vec<&str> = theme.tokens().colors().map(|(k, _)| k).collect();
        colors.sort_unstable();
        let mut expected = SHADCN.to_vec();
        expected.sort_unstable();
        assert_eq!(colors, expected);
        let numbers: Vec<_> = theme.tokens().numbers().collect();
        assert_eq!(numbers, [("radius", 10.0)]);
        assert_eq!(theme.tokens().fonts().count(), 0);
        // oklch(0.205 0 0) / oklch(0.922 0 0).
        assert_eq!(hex(theme.primary.light), 0x171717);
        assert_eq!(hex(theme.primary.dark), 0xe5e5e5);
        assert_eq!(theme.radius, px(10.0));
        // oklch(1 0 0 / 10%).
        assert!((theme.border.dark.a - 0.1).abs() < 0.01);
        // Tokens without them read the defaults.
        assert_eq!(Theme::of(Arc::default()).ring, theme.ring);
        assert_eq!(theme.font_sans, None);
    }

    #[test]
    fn css_vars_go_over_the_default() {
        let theme = Theme::from_json(
            r##"{ "cssVars": {
                "theme": { "font-sans": "Inter, sans-serif", "font-mono": "'JetBrains Mono', monospace",
                           "radius-card": "14px", "shadow-sm": "0 1px 2px #0000" },
                "light": { "primary": "#7c3aed", "surface": "#ffffff", "up": "#138a5a",
                           "up-subtle": "color-mix(in srgb, var(--up) 50%, transparent)",
                           "sidebar-ring": "var(--primary)", "radius": "0.5rem" },
                "dark": { "surface": "#18191c" }
            } }"##,
        )
        .unwrap();
        assert_eq!(hex(theme.primary.light), 0x7c3aed);
        // Only light: both.
        assert_eq!(hex(theme.primary.dark), 0x7c3aed);
        let surface = theme.color("surface").unwrap();
        assert_eq!(
            (hex(surface.light), hex(surface.dark)),
            (0xffffff, 0x18191c)
        );
        assert_eq!(hex(theme.sidebar_ring.light), 0x7c3aed);
        assert_eq!(theme.radius, px(8.0));
        assert_eq!(theme.number("radius-card"), Some(14.0));
        assert_eq!(theme.font_sans.as_deref(), Some("Inter"));
        assert_eq!(theme.font_mono.as_deref(), Some("JetBrains Mono"));
        // Of no kind a token has.
        assert_eq!(theme.tokens().get("shadow-sm"), None);
        // Keys left out keep the default.
        assert_eq!(theme.muted, Theme::default().muted);
        assert!(Theme::from_json("not json").is_err());
    }

    #[test]
    fn what_it_cannot_read_is_left_out() {
        let (theme, mut ignored) = Theme::from_json_lenient(
            r##"{ "cssVars": {
                "theme": { "radius": "0.5rem" },
                "light": { "a": "var(--b)", "b": "var(--a)", "primary": "#e11d48", "odd": [1] },
                "dark": "nope"
            } }"##,
        )
        .unwrap();
        assert_eq!(hex(theme.primary.light), 0xe11d48);
        assert_eq!(theme.color("a"), None);
        ignored.sort();
        assert_eq!(
            ignored,
            [
                "`a` names itself",
                "`b` names itself",
                "cssVars.dark: expected an object",
                "cssVars.light.odd: expected a CSS value, got [1]",
            ]
        );
        // Another form of theme (a newer NSH's): the default's tokens.
        let (theme, ignored) = Theme::from_json_lenient(r#"{ "colors": {} }"#).unwrap();
        assert_eq!(theme, Theme::default());
        assert_eq!(ignored.len(), 1);
    }

    #[test]
    fn a_non_object_css_vars_is_listed() {
        for vars in ["null", "[]", "true", "12", r#""light""#] {
            let json = format!(r#"{{ "cssVars": {vars} }}"#);
            let (_, ignored) = Theme::from_json_lenient(&json).unwrap();
            assert_eq!(ignored, ["cssVars: expected an object"], "{json}");
        }
        let (_, ignored) = Theme::from_json_lenient(r#"{ "cssVars": {} }"#).unwrap();
        assert!(ignored.is_empty());
    }

    #[test]
    fn an_unclosed_color_function_is_listed() {
        for value in [
            "rgb(255 0 0",
            "oklch(0.7 0.1",
            "color-mix(in srgb, rgb(255 0 0), #fff",
        ] {
            let json = format!(r#"{{ "cssVars": {{ "light": {{ "brand": "{value}" }} }} }}"#);
            let (_, ignored) = Theme::from_json_lenient(&json).unwrap();
            assert_eq!(ignored, [format!("`brand`: {value} is no color")]);
        }
        let (_, ignored) = Theme::from_json_lenient(
            r#"{ "cssVars": { "theme": { "shadow-sm": "rgb(0 0 0 / 0.1) 0px 1px 2px" } } }"#,
        )
        .unwrap();
        assert!(ignored.is_empty());
    }

    #[test]
    fn an_identifier_attached_to_a_color_function_is_listed() {
        for value in [
            "rgb(255 0 0)garbage",
            "RGB(255 0 0)garbage",
            "oklch(0.7 0.1 30)junk",
            "color-mix(in srgb, rgb(255 0 0), #fff)garbage",
            "rgb(255 0 0)inset-x 0 1px",
            "rgb(255 0 0)inset2 0 1px",
            "rgb(255 0 0)_junk",
            "rgb(255 0 0)--junk",
        ] {
            let json = format!(r#"{{ "cssVars": {{ "light": {{ "brand": "{value}" }} }} }}"#);
            let (theme, ignored) = Theme::from_json_lenient(&json).unwrap();
            assert_eq!(ignored, [format!("`brand`: {value} is no color")]);
            assert_eq!(theme.color("brand"), None);
        }
    }

    #[test]
    fn shadows_after_a_color_function_keep_their_import_behavior() {
        for value in [
            "rgb(0 0 0 / 0.1) 0px 1px 2px",
            "rgb(0 0 0 / 0.1)0px 1px 2px",
            "rgb(0 0 0 / 0.1)-1px 1px 2px",
            "rgb(0 0 0 / 0.1)0 .1em .2em",
            "rgb(0 0 0 / 0.1)inset 0 1px",
            "rgb(0 0 0 / 0.1)INSET 0 1px",
            "rgb(0 0 0 / 0.1)i\\6e set 0 1px",
            "rgb(0 0 0 / 0.1)var(--shadow-x) 1px",
            "rgb(0 0 0 / 0.1)calc(1px + 1em) 2px",
            "rgb(0 0 0 / 0.1)0 1px 2px, inset 0 1px 1px #000",
        ] {
            let json = serde_json::json!({"cssVars": {"light": {"shadow-sm": value}}}).to_string();
            let (theme, ignored) = Theme::from_json_lenient(&json).unwrap();
            assert!(ignored.is_empty(), "{value}: {ignored:?}");
            assert_eq!(theme.tokens().get("shadow-sm"), None);
        }
    }

    #[test]
    fn a_dark_length_does_not_hide_an_unreadable_light_color() {
        let (theme, ignored) = Theme::from_json_lenient(
            r##"{ "cssVars": { "light": { "brand": "#zz" }, "dark": { "brand": "12px" } } }"##,
        )
        .unwrap();
        assert_eq!(ignored, ["`brand`: #zz is no color"]);
        assert_eq!(theme.number("brand"), Some(12.0));
    }

    #[test]
    fn a_color_that_is_none_is_listed() {
        let (theme, mut ignored) = Theme::from_json_lenient(
            r##"{ "cssVars": {
                "theme": { "shadow-sm": "0 1px 2px #0000", "letter-spacing": "0em" },
                "light": { "brand": "#e11d48", "edge": "#zzz", "glow": "lab(50% 40 59)",
                           "ink": "var(--nothing)", "accent": "#7c3aed" },
                "dark": { "brand": "#12", "accent": "oklch(0.7 0.1" }
            } }"##,
        )
        .unwrap();
        ignored.sort();
        assert_eq!(
            ignored,
            [
                "`accent`: oklch(0.7 0.1 is no color in the dark appearance",
                "`brand`: #12 is no color in the dark appearance",
                "`edge`: #zzz is no color",
                "`glow`: lab(50% 40 59) is no color",
                "`ink`: var(--nothing) is no color",
            ]
        );
        // As before: a color given in one appearance only is both's, and
        // what is none of a token's kinds is left out.
        let brand = theme.color("brand").unwrap();
        assert_eq!((hex(brand.light), hex(brand.dark)), (0xe11d48, 0xe11d48));
        assert_eq!(theme.color("edge"), None);
        assert_eq!(theme.tokens().get("shadow-sm"), None);
        // A file read whole lists nothing.
        let (_, ignored) = read_tokens(Some(DEFAULT_THEME)).unwrap();
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    #[test]
    fn a_var_falls_back() {
        let theme = Theme::from_json(
            r##"{ "cssVars": { "light": { "edge": "var(--nothing, #ff0000)", "line": "var(--border)" } } }"##,
        )
        .unwrap();
        assert_eq!(hex(theme.color("edge").unwrap().light), 0xff0000);
        // The default's, in each appearance.
        assert_eq!(theme.color("line").unwrap(), Theme::default().border);
    }

    #[test]
    fn overrides_are_the_tokens_the_file_sets() {
        let tokens = theme_overrides(
            r##"{ "cssVars": {
                "theme": { "radius": "0.75rem" },
                "light": { "primary": "#e11d48", "ring": "var(--primary)", "focus": "var(--border)" },
                "dark": { "primary": "#fb7185" }
            } }"##,
        )
        .unwrap();
        let primary = tokens.color("primary").unwrap();
        assert_eq!(
            (hex(primary.light), hex(primary.dark)),
            (0xe11d48, 0xfb7185)
        );
        // The file's own, per appearance.
        assert_eq!(tokens.color("ring").unwrap(), primary);
        // One it does not set: the default's.
        assert_eq!(tokens.color("focus").unwrap(), Theme::default().border);
        assert_eq!(tokens.number("radius"), Some(12.0));
        // Nothing else: the app's tokens stay.
        assert_eq!(tokens.colors().count(), 3);
        assert_eq!(tokens.color("background"), None);
        assert_eq!(theme_overrides("{}").unwrap().colors().count(), 0);
        assert!(theme_overrides("not json").is_err());
    }

    /// Overrides laid over an app's tokens go over its theme as written:
    /// what the app derives from a color they set follows them, and a
    /// color they name is the app's (#4234).
    #[test]
    fn overrides_go_over_the_apps_theme_as_written() {
        let app = Theme::from_json(
            r##"{ "cssVars": { "light": {
                "primary": "#0000ff", "ring": "var(--primary)", "brand": "#00ff00"
            } } }"##,
        )
        .unwrap()
        .into_tokens();
        // What the core does with an embedding app's overrides
        // (`ThemeTokens::under_host`, `Core::set_host_tokens`).
        let host = theme_overrides(
            r##"{ "cssVars": { "light": {
                "primary": "#ff0000", "accent": "var(--brand)"
            } } }"##,
        )
        .unwrap();
        let combined = host.over(&app);
        let rgb = |name: &str| {
            let c = combined.color(name).unwrap();
            (hex(c.light), hex(c.dark))
        };
        assert_eq!(rgb("primary"), (0xff0000, 0xff0000));
        assert_eq!(rgb("ring"), (0xff0000, 0xff0000));
        assert_eq!(rgb("accent"), (0x00ff00, 0x00ff00));
        assert_eq!(rgb("brand"), (0x00ff00, 0x00ff00));
    }

    #[test]
    fn overrides_follow_the_app_per_appearance_and_keep_what_they_cannot_name() {
        let app = Theme::from_json(
            r##"{ "cssVars": {
                "light": { "success": "#00aa00", "x-chart-up": "var(--success)",
                           "edge": "color-mix(in srgb, var(--primary) 50%, transparent)" },
                "dark": { "success": "#00ff00" }
            } }"##,
        )
        .unwrap()
        .into_tokens();
        let host = theme_overrides(
            r##"{ "cssVars": {
                "light": { "success": "#0000aa", "primary": "#ff0000",
                           "ring": "var(--x-chart-up)", "accent": "var(--nothing)" },
                "dark": { "success": "#0000ff" }
            } }"##,
        )
        .unwrap();
        let combined = host.over(&app);
        let rgb = |name: &str| {
            let c = combined.color(name).unwrap();
            (hex(c.light), hex(c.dark))
        };
        // The app's derivations follow the host, per appearance, through
        // `color-mix()` too.
        assert_eq!(rgb("x-chart-up"), (0x0000aa, 0x0000ff));
        assert_eq!(rgb("ring"), (0x0000aa, 0x0000ff));
        let edge = combined.color("edge").unwrap();
        assert_eq!(hex(edge.light), 0xff0000);
        assert!((edge.light.a - 0.5).abs() < 0.01);
        // An override naming no color anywhere leaves the app's.
        assert_eq!(combined.color("accent"), app.color("accent"));
        // A plain override wins over an app's derivation, and overrides
        // that do not touch what it derives from leave it.
        let ring = theme_overrides(r##"{ "cssVars": { "light": { "ring": "#123456" } } }"##)
            .unwrap()
            .over(&app);
        assert_eq!(hex(ring.color("ring").unwrap().light), 0x123456);
        let other = theme_overrides(r##"{ "cssVars": { "light": { "muted": "#123456" } } }"##)
            .unwrap()
            .over(&app);
        assert_eq!(other.color("x-chart-up"), app.color("x-chart-up"));
        // Overrides naming a color only the app may have are not reported.
        let mut tokens = Tokens::default();
        let ignored = apply_onto(
            &mut tokens,
            &DEFAULT_TOKENS,
            r##"{ "cssVars": { "light": { "accent": "var(--brand)" }, "dark": { "ring": "var(--brand)" } } }"##,
            Layer::Overrides,
        )
        .unwrap();
        assert!(ignored.is_empty(), "{ignored:?}");
        assert_eq!(tokens.color("accent"), None);
    }

    /// An override given in `dark` only keeps the app's light color, as
    /// CSS's `.dark { }` does: plain, named by the app's derivations, or
    /// itself a `var()`.
    #[test]
    fn a_dark_only_override_keeps_the_apps_light() {
        let app = Theme::from_json(
            r##"{ "cssVars": {
                "light": { "primary": "#0000ff", "ring": "var(--primary)",
                           "success": "#00aa00", "brand": "#00ff00" },
                "dark": { "primary": "#000088", "success": "#008800", "brand": "#008800" }
            } }"##,
        )
        .unwrap()
        .into_tokens();
        let over = |json: &str| {
            let tokens = theme_overrides(json).unwrap().over(&app);
            move |name: &str| {
                let c = tokens.color(name).unwrap();
                (hex(c.light), hex(c.dark))
            }
        };
        // Plain: a default theme's token and one only the app has.
        let rgb =
            over(r##"{ "cssVars": { "dark": { "primary": "#ff0000", "success": "#0000ff" } } }"##);
        assert_eq!(rgb("primary"), (0x0000ff, 0xff0000));
        assert_eq!(rgb("ring"), (0x0000ff, 0xff0000));
        assert_eq!(rgb("success"), (0x00aa00, 0x0000ff));
        // A `var()`: the light is the app's `var(--primary)`.
        let rgb = over(r##"{ "cssVars": { "dark": { "ring": "var(--brand)" } } }"##);
        assert_eq!(rgb("ring"), (0x0000ff, 0x008800));
        // ... which follows a light override.
        let rgb = over(
            r##"{ "cssVars": { "light": { "primary": "#ff0000" }, "dark": { "ring": "var(--brand)" } } }"##,
        );
        assert_eq!(rgb("ring"), (0xff0000, 0x008800));
        // Overrides naming a number keep no color source.
        let mut tokens = Tokens::default();
        let ignored = apply_onto(
            &mut tokens,
            &DEFAULT_TOKENS,
            r##"{ "cssVars": { "light": { "radius-card": "var(--radius)" } } }"##,
            Layer::Overrides,
        )
        .unwrap();
        assert_eq!(ignored, ["`radius-card`: var(--radius) is no color"]);
        assert!(tokens.is_empty());
    }

    /// A whole theme's color given in `dark` only keeps its light (the
    /// default's) over an app's tokens: a GPUI host's theme
    /// (`set_theme_json`), laid over the app's like overrides are.
    #[test]
    fn a_whole_themes_dark_only_color_keeps_its_light_over_an_app() {
        let host = Theme::from_json(
            r##"{ "cssVars": { "light": { "brand": "#00ff00" }, "dark": { "ring": "var(--brand)" } } }"##,
        )
        .unwrap();
        let default_ring = Theme::default().ring;
        assert_eq!(hex(host.ring.light), hex(default_ring.light));
        let app = Theme::from_json(
            r##"{ "cssVars": { "light": { "ring": "#0000ff" }, "dark": { "ring": "#000088" } } }"##,
        )
        .unwrap()
        .into_tokens();
        let ring = host.tokens().over(&app).color("ring").unwrap();
        assert_eq!(hex(ring.light), hex(default_ring.light));
        assert_eq!(hex(ring.dark), 0x00ff00);
        // Overrides over it, and the result over the app (GPUI's
        // `Surface::host_tokens`, then the core): the same.
        let overrides =
            theme_overrides(r##"{ "cssVars": { "light": { "muted": "#123456" } } }"##).unwrap();
        let ring = overrides
            .over(host.tokens())
            .over(&app)
            .color("ring")
            .unwrap();
        assert_eq!(hex(ring.light), hex(default_ring.light));
        assert_eq!(hex(ring.dark), 0x00ff00);
    }
}
