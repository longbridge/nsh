//! Loading a skin: `skin.json` read, parsed and checked, and every file it
//! names read, within limits, into a [`Skin`].

use std::{collections::BTreeMap, fmt, rc::Rc, sync::Arc};

use nsh_core::{
    Color, ImageRendering, PropertyValue, StyleKey, StyleValue,
    geometry::{Edges, Points, Size, px},
    shader::{Shader, ShaderLayer, UniformValue},
};
use serde_json::Value;

use crate::{
    files::{SkinFiles, check_path},
    format::{CueJson, LayerJson, PartJson, SkinJson},
};

/// The most bytes `skin.json` may have.
pub const MAX_SKIN_BYTES: usize = 1 << 20;
/// The most bytes one image may have.
pub const MAX_IMAGE_BYTES: usize = 4 << 20;
/// The most bytes a skin's files may have in all (`skin.json`, images,
/// shaders and sounds).
pub const MAX_FILE_BYTES: usize = 32 << 20;
/// The most parts a skin may style.
pub const MAX_PARTS: usize = 512;
/// The most layers a part may have under and over its content, each.
pub const MAX_LAYERS: usize = 8;

/// Why a skin did not load: where in it (`parts.button.style.color`, a
/// file's path) and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SkinError {
    /// Where: a path into `skin.json`, or a file's.
    pub at: String,
    /// What.
    pub message: String,
}

impl SkinError {
    fn new(at: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            at: at.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for SkinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.at.is_empty() {
            write!(f, "skin: {}", self.message)
        } else {
            write!(f, "skin: {}: {}", self.at, self.message)
        }
    }
}

impl std::error::Error for SkinError {}

/// A state of a part, whose style applies over the part's own while it
/// holds (the core's state styles: native, no JS per change).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum PartState {
    /// `hover`: a pointer is over it.
    Hover,
    /// `active`: it is being pressed.
    Active,
    /// `focus`: it has the focus.
    Focus,
    /// `focusVisible`: it has the focus and shows it (the keyboard moved it).
    FocusVisible,
    /// `disabled`.
    Disabled,
    /// `selected`.
    Selected,
    /// `checked`.
    Checked,
    /// `expanded`.
    Expanded,
    /// `pressed`: a toggle that is on (`aria-pressed`).
    Pressed,
}

impl PartState {
    /// Every state, as `skin.json` names them.
    pub const ALL: [(&'static str, PartState); 9] = [
        ("hover", PartState::Hover),
        ("active", PartState::Active),
        ("focus", PartState::Focus),
        ("focusVisible", PartState::FocusVisible),
        ("disabled", PartState::Disabled),
        ("selected", PartState::Selected),
        ("checked", PartState::Checked),
        ("expanded", PartState::Expanded),
        ("pressed", PartState::Pressed),
    ];

    /// The state `name` is in `skin.json`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
    }
}

/// What a part's cue answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CueTrigger {
    /// `press`: a press ended on it.
    Press,
    /// `hover`: a pointer came over it.
    Hover,
    /// `focus`: it took the focus.
    Focus,
    /// `checked` / `unchecked`: it was checked, or no longer is.
    Checked(bool),
    /// `selected`: it was selected.
    Selected,
    /// `expanded` / `collapsed`.
    Expanded(bool),
}

impl CueTrigger {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "press" => CueTrigger::Press,
            "hover" => CueTrigger::Hover,
            "focus" => CueTrigger::Focus,
            "checked" => CueTrigger::Checked(true),
            "unchecked" => CueTrigger::Checked(false),
            "selected" => CueTrigger::Selected,
            "expanded" => CueTrigger::Expanded(true),
            "collapsed" => CueTrigger::Expanded(false),
            _ => return None,
        })
    }
}

/// A haptic a cue plays (where the device has them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Haptic {
    /// A selection changed.
    Selection,
    /// A light impact.
    Light,
    /// A medium impact.
    Medium,
    /// A heavy impact.
    Heavy,
    /// A success notification.
    Success,
    /// A warning notification.
    Warning,
    /// An error notification.
    Error,
}

impl Haptic {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "selection" => Haptic::Selection,
            "light" => Haptic::Light,
            "medium" => Haptic::Medium,
            "heavy" => Haptic::Heavy,
            "success" => Haptic::Success,
            "warning" => Haptic::Warning,
            "error" => Haptic::Error,
            _ => return None,
        })
    }
}

/// A sound of the skin: where it loads from and its volume (0 to 1).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SkinSound {
    /// Its path in the skin.
    pub path: String,
    /// The URI it loads from ([`SkinFiles::uri`]).
    pub uri: String,
    /// Volume, 0 to 1.
    pub volume: f32,
}

/// What a part does when something happens to it: a sound and/or a haptic,
/// which the app plays (`Sound`, `Haptics`), so the skin carries no code.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Cue {
    /// What it answers.
    pub on: CueTrigger,
    /// The sound it plays.
    pub sound: Option<Arc<SkinSound>>,
    /// The haptic it plays.
    pub haptic: Option<Haptic>,
}

/// An image of the skin.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SkinImage {
    /// Its path in the skin.
    pub path: String,
    /// The URI it loads from ([`SkinFiles::uri`]).
    pub uri: String,
    /// Its natural size in points, when `skin.json` gives it (layout knows
    /// it before the image loads; its pixels over this are its scale).
    pub size: Option<Size<Points>>,
    /// How its pixels scale (`"pixelated"` for pixel art).
    pub rendering: ImageRendering,
}

/// What a layer draws.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum LayerContent {
    /// Its style alone (a fill, a gradient, a border, a shadow).
    Plain,
    /// An image filling the layer, whole or as nine slices (insets in the
    /// image's points).
    Image {
        /// The image.
        image: Arc<SkinImage>,
        /// Nine slices, if any.
        slice: Option<Edges<Points>>,
    },
    /// A shader filling the layer, with its uniforms (checked against the
    /// program when the skin loaded).
    Shader {
        /// The program.
        shader: Shader,
        /// Its uniforms, by name.
        uniforms: Vec<(Arc<str>, UniformValue)>,
    },
}

/// A decorative layer of a part, under or over its content: absolutely
/// placed (filling the part unless its style says otherwise), taking no
/// touches and hidden from accessibility.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Layer {
    /// Its style's declarations, after the fill-the-part defaults.
    pub style: Vec<(StyleKey, PropertyValue)>,
    /// What it draws.
    pub content: LayerContent,
}

/// How a skin draws one part.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Part {
    /// Its style's declarations, in order.
    pub style: Vec<(StyleKey, PropertyValue)>,
    /// Its states' styles, by state.
    pub states: BTreeMap<PartState, Vec<(StyleKey, PropertyValue)>>,
    /// Layers under its content, bottom first.
    pub underlay: Vec<Layer>,
    /// Layers over its content, bottom first.
    pub overlay: Vec<Layer>,
    /// Its cues.
    pub cues: Vec<Cue>,
}

impl Part {
    /// Its cues for `trigger`.
    pub fn cues_for(&self, trigger: CueTrigger) -> impl Iterator<Item = &Cue> {
        self.cues.iter().filter(move |c| c.on == trigger)
    }
}

struct SkinInner {
    id: String,
    name: Option<String>,
    tokens: BTreeMap<String, String>,
    parts: BTreeMap<String, Part>,
    images: BTreeMap<String, Arc<SkinImage>>,
    sounds: BTreeMap<String, Arc<SkinSound>>,
}

/// A loaded skin ([`Skin::load`]): cheap to clone, equal to another when
/// it is the same load. Its styles are the core's values, which the UI
/// thread applies: a skin stays on the thread that loaded it.
#[derive(Clone)]
pub struct Skin(Rc<SkinInner>);

impl fmt::Debug for Skin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Skin")
            .field("id", &self.0.id)
            .field("parts", &self.0.parts.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl PartialEq for Skin {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Skin {
    /// Loads the skin in `files` (its `skin.json` and what that names),
    /// checking everything: see the crate's documentation.
    pub fn load(files: &impl SkinFiles) -> Result<Skin, SkinError> {
        Loader {
            files,
            total: 0,
            shaders: BTreeMap::new(),
        }
        .load()
    }

    /// Its id (`skin.json`'s `id`), unique among an app's skins: what a
    /// screen transition across a swap keys on.
    pub fn id(&self) -> &str {
        &self.0.id
    }

    /// Its display name, if it has one.
    pub fn name(&self) -> Option<&str> {
        self.0.name.as_deref()
    }

    /// Part `name`, if the skin styles it.
    pub fn part(&self, name: &str) -> Option<&Part> {
        self.0.parts.get(name)
    }

    /// The names of the parts it styles.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        self.0.parts.keys().map(String::as_str)
    }

    /// Token `name` (`tokens`): a CSS value the skin's styles use as
    /// `"$name"`, for an app's own styles to match.
    pub fn token(&self, name: &str) -> Option<&str> {
        self.0.tokens.get(name).map(String::as_str)
    }

    /// Image `name` (`images`).
    pub fn image(&self, name: &str) -> Option<&Arc<SkinImage>> {
        self.0.images.get(name)
    }

    /// Sound `name` (`sounds`).
    pub fn sound(&self, name: &str) -> Option<&Arc<SkinSound>> {
        self.0.sounds.get(name)
    }
}

/// Names of parts, images, shaders, sounds and tokens: `[a-z0-9]` then
/// `[a-zA-Z0-9._-]`, at most 64.
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 64
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

struct Loader<'a, F: SkinFiles> {
    files: &'a F,
    total: usize,
    shaders: BTreeMap<String, Shader>,
}

impl<F: SkinFiles> Loader<'_, F> {
    /// Reads `path` (at most `limit` bytes), counting it in the total.
    fn read(&mut self, at: &str, path: &str, limit: usize) -> Result<Vec<u8>, SkinError> {
        if !check_path(path) {
            return Err(SkinError::new(
                at,
                format!("`{path}` is not a path inside the skin"),
            ));
        }
        let bytes = self.files.read(path, limit).ok_or_else(|| {
            SkinError::new(at, format!("no file `{path}` of at most {limit} bytes"))
        })?;
        if bytes.len() > limit {
            return Err(SkinError::new(
                at,
                format!("`{path}` has {} bytes; at most {limit}", bytes.len()),
            ));
        }
        self.total += bytes.len();
        if self.total > MAX_FILE_BYTES {
            return Err(SkinError::new(
                at,
                format!("the skin's files have more than {MAX_FILE_BYTES} bytes"),
            ));
        }
        Ok(bytes.into_owned())
    }

    fn load(mut self) -> Result<Skin, SkinError> {
        let json = self.read("", "skin.json", MAX_SKIN_BYTES)?;
        let skin: SkinJson = serde_json::from_slice(&json)
            .map_err(|e| SkinError::new("skin.json", e.to_string()))?;
        if skin.format != 1 {
            return Err(SkinError::new(
                "format",
                format!("format {} is not one this runtime reads (1)", skin.format),
            ));
        }
        if !valid_name(&skin.id) {
            return Err(SkinError::new(
                "id",
                format!("`{}` is not a valid id", skin.id),
            ));
        }
        if skin.parts.len() > MAX_PARTS {
            return Err(SkinError::new(
                "parts",
                format!("at most {MAX_PARTS} parts"),
            ));
        }
        for (name, value) in &skin.tokens {
            if !valid_name(name) || value.is_empty() || value.len() > 256 || value.starts_with('$')
            {
                return Err(SkinError::new(
                    format!("tokens.{name}"),
                    "a token is a name and a CSS value of at most 256 bytes",
                ));
            }
        }
        let mut images = BTreeMap::new();
        for (name, image) in &skin.images {
            let at = format!("images.{name}");
            check_name(&at, name)?;
            check_extension(
                &at,
                &image.src,
                &["png", "jpg", "jpeg", "webp", "gif", "svg"],
            )?;
            let bytes = self.read(&at, &image.src, MAX_IMAGE_BYTES)?;
            let rendering = match image.rendering.as_deref() {
                None | Some("auto") => ImageRendering::Auto,
                Some("pixelated") => ImageRendering::Pixelated,
                Some(other) => {
                    return Err(SkinError::new(
                        format!("{at}.rendering"),
                        format!("`{other}`: \"auto\" or \"pixelated\""),
                    ));
                }
            };
            let size = match image.size {
                Some([w, h]) if w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite() => {
                    Some(Size::new(px(w), px(h)))
                }
                Some(_) => {
                    return Err(SkinError::new(
                        format!("{at}.size"),
                        "a size is two positive numbers of points",
                    ));
                }
                None => None,
            };
            images.insert(
                name.clone(),
                Arc::new(SkinImage {
                    path: image.src.clone(),
                    uri: self.files.uri(&image.src, &bytes),
                    size,
                    rendering,
                }),
            );
        }
        for (name, shader) in &skin.shaders {
            let at = format!("shaders.{name}");
            check_name(&at, name)?;
            check_extension(&at, &shader.src, &["wgsl"])?;
            let bytes = self.read(&at, &shader.src, nsh_core::shader::MAX_SOURCE_BYTES)?;
            let source = std::str::from_utf8(&bytes)
                .map_err(|_| SkinError::new(&at, "a shader's source is UTF-8"))?;
            let compiled = Shader::compile(source)
                .map_err(|e| SkinError::new(format!("{} ({at})", shader.src), e.to_string()))?;
            self.shaders.insert(name.clone(), compiled);
        }
        let mut sounds = BTreeMap::new();
        for (name, sound) in &skin.sounds {
            let at = format!("sounds.{name}");
            check_name(&at, name)?;
            check_extension(&at, &sound.src, &["wav", "mp3", "ogg", "m4a"])?;
            let bytes = self.read(&at, &sound.src, nsh_core::audio::MAX_SOUND_BYTES)?;
            let volume = sound.volume.unwrap_or(1.0);
            if !(0.0..=1.0).contains(&volume) {
                return Err(SkinError::new(format!("{at}.volume"), "a volume is 0 to 1"));
            }
            sounds.insert(
                name.clone(),
                Arc::new(SkinSound {
                    path: sound.src.clone(),
                    uri: self.files.uri(&sound.src, &bytes),
                    volume,
                }),
            );
        }
        let cx = Cx {
            tokens: &skin.tokens,
            images: &images,
            shaders: &self.shaders,
            sounds: &sounds,
        };
        let mut parts = BTreeMap::new();
        for (name, part) in &skin.parts {
            let at = format!("parts.{name}");
            if !name.split('.').all(valid_name) {
                return Err(SkinError::new(&at, "a part's name is names joined by dots"));
            }
            parts.insert(name.clone(), cx.part(&at, part)?);
        }
        Ok(Skin(Rc::new(SkinInner {
            id: skin.id,
            name: skin.name,
            tokens: skin.tokens,
            parts,
            images,
            sounds,
        })))
    }
}

fn check_name(at: &str, name: &str) -> Result<(), SkinError> {
    if valid_name(name) {
        Ok(())
    } else {
        Err(SkinError::new(at, format!("`{name}` is not a valid name")))
    }
}

fn check_extension(at: &str, path: &str, allowed: &[&str]) -> Result<(), SkinError> {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    if ext.as_deref().is_some_and(|e| allowed.contains(&e)) {
        Ok(())
    } else {
        Err(SkinError::new(
            at,
            format!("`{path}`: one of {}", allowed.join(", ")),
        ))
    }
}

/// What a part's resolution refers to.
struct Cx<'a> {
    tokens: &'a BTreeMap<String, String>,
    images: &'a BTreeMap<String, Arc<SkinImage>>,
    shaders: &'a BTreeMap<String, Shader>,
    sounds: &'a BTreeMap<String, Arc<SkinSound>>,
}

impl Cx<'_> {
    fn part(&self, at: &str, part: &PartJson) -> Result<Part, SkinError> {
        let style = self.style(&format!("{at}.style"), &part.style)?;
        let mut states = BTreeMap::new();
        for (name, decls) in &part.states {
            let state = PartState::parse(name).ok_or_else(|| {
                SkinError::new(
                    format!("{at}.states.{name}"),
                    format!("not a state: {}", PartState::ALL.map(|(n, _)| n).join(", ")),
                )
            })?;
            states.insert(state, self.style(&format!("{at}.states.{name}"), decls)?);
        }
        let layers = |which: &str, list: &[LayerJson]| -> Result<Vec<Layer>, SkinError> {
            if list.len() > MAX_LAYERS {
                return Err(SkinError::new(
                    format!("{at}.{which}"),
                    format!("at most {MAX_LAYERS} layers"),
                ));
            }
            list.iter()
                .enumerate()
                .map(|(i, l)| self.layer(&format!("{at}.{which}[{i}]"), l))
                .collect()
        };
        let underlay = layers("underlay", &part.underlay)?;
        let overlay = layers("overlay", &part.overlay)?;
        let cues = part
            .cues
            .iter()
            .enumerate()
            .map(|(i, c)| self.cue(&format!("{at}.cues[{i}]"), c))
            .collect::<Result<_, _>>()?;
        Ok(Part {
            style,
            states,
            underlay,
            overlay,
            cues,
        })
    }

    /// A style object's declarations, in order, each parsed by the core:
    /// an unknown property or an invalid value is an error. `"$name"` is
    /// token `name`'s value.
    fn style(
        &self,
        at: &str,
        decls: &BTreeMap<String, Value>,
    ) -> Result<Vec<(StyleKey, PropertyValue)>, SkinError> {
        decls
            .iter()
            .map(|(name, value)| {
                let at = format!("{at}.{name}");
                let key = StyleKey::parse(name)
                    .ok_or_else(|| SkinError::new(&at, "not a style property"))?;
                let token;
                let value = match value {
                    Value::Number(n) => StyleValue::Number(n.as_f64().unwrap_or(f64::NAN) as f32),
                    Value::String(s) => match s.strip_prefix('$') {
                        Some(name) => {
                            token = self
                                .tokens
                                .get(name)
                                .ok_or_else(|| SkinError::new(&at, format!("no token `{name}`")))?;
                            StyleValue::Str(token)
                        }
                        None => StyleValue::Str(s),
                    },
                    Value::Null => StyleValue::Null,
                    _ => return Err(SkinError::new(&at, "a style value is a number or a string")),
                };
                let parsed = key
                    .parse_value(value)
                    .map_err(|_| SkinError::new(&at, "invalid value"))?;
                Ok((key, parsed))
            })
            .collect()
    }

    fn layer(&self, at: &str, layer: &LayerJson) -> Result<Layer, SkinError> {
        let style = self.style(&format!("{at}.style"), &layer.style)?;
        let content = match (&layer.image, &layer.shader) {
            (Some(_), Some(_)) => {
                return Err(SkinError::new(
                    at,
                    "a layer draws an image or a shader, not both",
                ));
            }
            (Some(name), None) => {
                let image = self
                    .images
                    .get(name)
                    .ok_or_else(|| {
                        SkinError::new(format!("{at}.image"), format!("no image `{name}`"))
                    })?
                    .clone();
                let slice = layer
                    .slice
                    .as_ref()
                    .map(|v| slice(&format!("{at}.slice"), v))
                    .transpose()?;
                LayerContent::Image { image, slice }
            }
            (None, Some(name)) => {
                if layer.slice.is_some() {
                    return Err(SkinError::new(
                        format!("{at}.slice"),
                        "only an image is sliced",
                    ));
                }
                let shader = self
                    .shaders
                    .get(name)
                    .ok_or_else(|| {
                        SkinError::new(format!("{at}.shader"), format!("no shader `{name}`"))
                    })?
                    .clone();
                let values = layer
                    .uniforms
                    .iter()
                    .map(|(name, v)| {
                        uniform(&format!("{at}.uniforms.{name}"), v, self.tokens)
                            .map(|u| (Arc::<str>::from(name.as_str()), u))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut warnings = Vec::new();
                ShaderLayer::new(shader.clone(), &values, &mut warnings);
                if let Some(w) = warnings.first() {
                    return Err(SkinError::new(format!("{at}.uniforms"), w.clone()));
                }
                LayerContent::Shader {
                    shader,
                    uniforms: values,
                }
            }
            (None, None) => {
                if layer.slice.is_some() || !layer.uniforms.is_empty() {
                    return Err(SkinError::new(
                        at,
                        "`slice` and `uniforms` go with an image or a shader",
                    ));
                }
                LayerContent::Plain
            }
        };
        Ok(Layer { style, content })
    }

    fn cue(&self, at: &str, cue: &CueJson) -> Result<Cue, SkinError> {
        let on = CueTrigger::parse(&cue.on).ok_or_else(|| {
            SkinError::new(
                format!("{at}.on"),
                "press, hover, focus, checked, unchecked, selected, expanded or collapsed",
            )
        })?;
        let sound = cue
            .sound
            .as_ref()
            .map(|name| {
                self.sounds.get(name).cloned().ok_or_else(|| {
                    SkinError::new(format!("{at}.sound"), format!("no sound `{name}`"))
                })
            })
            .transpose()?;
        let haptic = cue
            .haptic
            .as_ref()
            .map(|h| {
                Haptic::parse(h).ok_or_else(|| {
                    SkinError::new(
                        format!("{at}.haptic"),
                        "selection, light, medium, heavy, success, warning or error",
                    )
                })
            })
            .transpose()?;
        if sound.is_none() && haptic.is_none() {
            return Err(SkinError::new(at, "a cue plays a sound or a haptic"));
        }
        Ok(Cue { on, sound, haptic })
    }
}

/// An image layer's `slice`: one inset, or one to four as CSS's `margin`
/// (top, right, bottom, left), in the image's points, none negative.
fn slice(at: &str, value: &Value) -> Result<Edges<Points>, SkinError> {
    let bad = || SkinError::new(at, "one to four insets of zero or more points");
    let numbers: Vec<f32> = match value {
        Value::Number(n) => vec![n.as_f64().ok_or_else(bad)? as f32],
        Value::Array(items) if (1..=4).contains(&items.len()) => items
            .iter()
            .map(|v| v.as_f64().map(|n| n as f32).ok_or_else(bad))
            .collect::<Result<_, _>>()?,
        _ => return Err(bad()),
    };
    if numbers.iter().any(|n| !n.is_finite() || *n < 0.0) {
        return Err(bad());
    }
    let v = |i: usize| px(numbers[i]);
    let [t, r, b, l] = match numbers.len() {
        1 => [v(0); 4],
        2 => [v(0), v(1), v(0), v(1)],
        3 => [v(0), v(1), v(2), v(1)],
        _ => [v(0), v(1), v(2), v(3)],
    };
    Ok(Edges::from([t, r, b, l]))
}

/// A uniform's value: a number, a color (a CSS color or `"$token"`), or a
/// list of numbers.
fn uniform(
    at: &str,
    value: &Value,
    tokens: &BTreeMap<String, String>,
) -> Result<UniformValue, SkinError> {
    match value {
        Value::Number(n) => Ok(UniformValue::Number(n.as_f64().unwrap_or(f64::NAN) as f32)),
        Value::String(s) => {
            let s = match s.strip_prefix('$') {
                Some(name) => tokens
                    .get(name)
                    .ok_or_else(|| SkinError::new(at, format!("no token `{name}`")))?,
                None => s,
            };
            Color::parse(s)
                .map(UniformValue::Color)
                .ok_or_else(|| SkinError::new(at, format!("`{s}` is not a color")))
        }
        Value::Array(items) => items
            .iter()
            .map(|v| {
                v.as_f64()
                    .map(|n| UniformValue::Number(n as f32))
                    .ok_or_else(|| SkinError::new(at, "a list of numbers"))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(UniformValue::List),
        _ => Err(SkinError::new(at, "a number, a color or a list of numbers")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryFiles;

    const CHROME: &str = "struct Uniforms { tint: vec4f }\n\
        fn shade(uv: vec2f) -> vec4f {\n\
          let d = distance(uv, nsh.pointer);\n\
          return uniforms.tint * (1.0 - clamp(d, 0.0, 1.0));\n\
        }";

    fn files(json: &str) -> MemoryFiles {
        MemoryFiles::new()
            .with("skin.json", json.as_bytes().to_vec())
            .with("keys.png", vec![0u8; 64])
            .with("chrome.wgsl", CHROME.as_bytes().to_vec())
            .with("tick.wav", vec![0u8; 32])
    }

    fn load(json: &str) -> Result<Skin, SkinError> {
        Skin::load(&files(json))
    }

    const FULL: &str = r##"{
        "format": 1,
        "id": "graphite",
        "name": "Graphite",
        "tokens": { "accent": "#f5c518" },
        "images": { "keys": { "src": "keys.png", "size": [8, 8], "rendering": "pixelated" } },
        "shaders": { "chrome": { "src": "chrome.wgsl" } },
        "sounds": { "tick": { "src": "tick.wav", "volume": 0.4 } },
        "parts": {
            "button": {
                "style": { "borderRadius": 6, "backgroundColor": "#2b2b2b", "imageRendering": "pixelated" },
                "states": {
                    "active": { "backgroundColor": "#1f1f1f" },
                    "checked": { "backgroundColor": "$accent" }
                },
                "underlay": [
                    { "image": "keys", "slice": [2, 3] },
                    { "shader": "chrome", "uniforms": { "tint": "$accent" } }
                ],
                "overlay": [ { "style": { "top": 4, "bottom": null, "height": 2, "backgroundColor": "#ffffff10" } } ],
                "cues": [ { "on": "press", "sound": "tick", "haptic": "light" } ]
            },
            "tabs.tab": { "style": { "paddingHorizontal": 12 } }
        }
    }"##;

    #[test]
    fn loads_a_whole_skin() {
        let skin = load(FULL).unwrap();
        assert_eq!(skin.id(), "graphite");
        assert_eq!(skin.name(), Some("Graphite"));
        assert_eq!(skin.token("accent"), Some("#f5c518"));
        assert_eq!(skin.parts().collect::<Vec<_>>(), ["button", "tabs.tab"]);
        let button = skin.part("button").unwrap();
        assert_eq!(button.style.len(), 3);
        // The token became the color.
        let checked = &button.states[&PartState::Checked];
        assert_eq!(checked[0].0, StyleKey::BackgroundColor);
        assert_eq!(
            checked[0].1,
            StyleKey::BackgroundColor
                .parse_value(StyleValue::Str("#f5c518"))
                .unwrap()
        );
        match &button.underlay[0].content {
            LayerContent::Image { image, slice } => {
                assert_eq!(image.rendering, ImageRendering::Pixelated);
                assert!(image.uri.starts_with("data:image/png;base64,"));
                assert_eq!(
                    *slice,
                    Some(Edges::from([px(2.0), px(3.0), px(2.0), px(3.0)]))
                );
            }
            other => panic!("{other:?}"),
        }
        match &button.underlay[1].content {
            LayerContent::Shader { shader, uniforms } => {
                assert!(shader.reads_pointer());
                assert_eq!(uniforms.len(), 1);
            }
            other => panic!("{other:?}"),
        }
        let cue = button.cues_for(CueTrigger::Press).next().unwrap();
        assert_eq!(cue.haptic, Some(Haptic::Light));
        assert_eq!(cue.sound.as_ref().unwrap().volume, 0.4);
        assert_eq!(button.cues_for(CueTrigger::Hover).count(), 0);
        // A clone is the same skin; another load is another.
        assert_eq!(skin.clone(), skin);
        assert_ne!(load(FULL).unwrap(), skin);
    }

    fn error(json: &str) -> SkinError {
        load(json).expect_err("refused")
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        // A field no object has, a style property, a value, a state.
        let typo = error(r#"{ "format": 1, "id": "a", "partz": {} }"#);
        assert_eq!(typo.at, "skin.json");
        assert!(typo.message.contains("partz"), "{typo}");
        let prop = error(
            r#"{ "format": 1, "id": "a", "parts": { "b": { "style": { "colour": "red" } } } }"#,
        );
        assert_eq!(prop.at, "parts.b.style.colour");
        let value = error(
            r#"{ "format": 1, "id": "a", "parts": { "b": { "style": { "imageRendering": "crisp-edges" } } } }"#,
        );
        assert_eq!(value.at, "parts.b.style.imageRendering");
        let state = error(
            r#"{ "format": 1, "id": "a", "parts": { "b": { "states": { "pressedd": {} } } } }"#,
        );
        assert_eq!(state.at, "parts.b.states.pressedd");
        let token = error(
            r#"{ "format": 1, "id": "a", "parts": { "b": { "style": { "color": "$nope" } } } }"#,
        );
        assert!(token.message.contains("nope"), "{token}");
        let format = error(r#"{ "format": 2, "id": "a" }"#);
        assert_eq!(format.at, "format");
        let id = error(r#"{ "format": 1, "id": "../x" }"#);
        assert_eq!(id.at, "id");
    }

    #[test]
    fn files_stay_inside_the_skin_and_within_limits() {
        let escape =
            error(r#"{ "format": 1, "id": "a", "images": { "k": { "src": "../keys.png" } } }"#);
        assert_eq!(escape.at, "images.k");
        let url = error(
            r#"{ "format": 1, "id": "a", "images": { "k": { "src": "https://x/keys.png" } } }"#,
        );
        assert_eq!(url.at, "images.k");
        let missing =
            error(r#"{ "format": 1, "id": "a", "images": { "k": { "src": "nope.png" } } }"#);
        assert!(missing.message.contains("nope.png"), "{missing}");
        let kind =
            error(r#"{ "format": 1, "id": "a", "images": { "k": { "src": "chrome.wgsl" } } }"#);
        assert_eq!(kind.at, "images.k");
        let big = Skin::load(
            &MemoryFiles::new()
                .with(
                    "skin.json",
                    br#"{ "format": 1, "id": "a", "images": { "k": { "src": "big.png" } } }"#
                        .to_vec(),
                )
                .with("big.png", vec![0u8; MAX_IMAGE_BYTES + 1]),
        )
        .unwrap_err();
        assert!(big.message.contains("at most"), "{big}");
    }

    #[test]
    fn shaders_compile_and_uniforms_fit_them() {
        let bad = Skin::load(
            &MemoryFiles::new()
                .with(
                    "skin.json",
                    br#"{ "format": 1, "id": "a", "shaders": { "s": { "src": "s.wgsl" } } }"#
                        .to_vec(),
                )
                .with(
                    "s.wgsl",
                    b"fn shade(uv: vec2f) -> vec4f {\n  return vec4f(uv, 0.0);\n}".to_vec(),
                ),
        )
        .unwrap_err();
        assert!(bad.at.starts_with("s.wgsl"), "{bad}");
        assert!(bad.message.contains('2'), "the line: {bad}");
        let uniform = error(
            r#"{ "format": 1, "id": "a", "shaders": { "c": { "src": "chrome.wgsl" } },
                 "parts": { "b": { "underlay": [ { "shader": "c", "uniforms": { "glow": 1 } } ] } } }"#,
        );
        assert_eq!(uniform.at, "parts.b.underlay[0].uniforms");
        let both = error(
            r#"{ "format": 1, "id": "a", "images": { "k": { "src": "keys.png" } }, "shaders": { "c": { "src": "chrome.wgsl" } },
                 "parts": { "b": { "underlay": [ { "image": "k", "shader": "c" } ] } } }"#,
        );
        assert_eq!(both.at, "parts.b.underlay[0]");
        let slice = error(
            r#"{ "format": 1, "id": "a", "images": { "k": { "src": "keys.png" } },
                 "parts": { "b": { "underlay": [ { "image": "k", "slice": [1, -2] } ] } } }"#,
        );
        assert_eq!(slice.at, "parts.b.underlay[0].slice");
    }

    #[test]
    fn cues_name_what_the_skin_has() {
        let sound = error(
            r#"{ "format": 1, "id": "a", "parts": { "b": { "cues": [ { "on": "press", "sound": "x" } ] } } }"#,
        );
        assert_eq!(sound.at, "parts.b.cues[0].sound");
        let empty = error(
            r#"{ "format": 1, "id": "a", "parts": { "b": { "cues": [ { "on": "press" } ] } } }"#,
        );
        assert_eq!(empty.at, "parts.b.cues[0]");
        let on = error(
            r#"{ "format": 1, "id": "a", "parts": { "b": { "cues": [ { "on": "tap", "haptic": "light" } ] } } }"#,
        );
        assert_eq!(on.at, "parts.b.cues[0].on");
    }

    #[test]
    fn parts_apply_to_elements() {
        use nsh_core::element::{ParentElement, view};
        let skin = load(FULL).unwrap();
        let button = skin.part("button").unwrap();
        assert_eq!(button.underlay().len(), 2);
        assert_eq!(button.overlay().len(), 1);
        // Builds the styled root with its layers around its content.
        let _root = button
            .apply(view())
            .children(button.underlay())
            .children(button.overlay());
    }
}
