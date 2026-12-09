//! Skins: look sets an app swaps at runtime, as data.
//!
//! A skin is a directory (or a verified `.nshpkg`'s files) holding a
//! `skin.json` and the images, WGSL shaders and sounds it names, and no
//! code. It gives each **part** an app's styled components draw (`button`,
//! `tabs.tab`, ...) a style, styles for its states (hover, pressed,
//! focused, checked, ...), decorative **layers** under and over its content
//! (images drawn whole or as nine slices, crisp or smooth; shaders, which
//! may follow the pointer with `nsh.pointer`), and **cues** (a sound, a
//! haptic) for what happens to it.
//!
//! The skin configures the app's styled layer; it does not restyle
//! components behind the app's back. `nsh-core` and `nsh-base` stay
//! unstyled: a component opts in by asking the skin for its part and
//! applying it ([`Part::apply`], [`Part::underlay`], [`Part::overlay`]).
//! Everything is resolved in Rust when the skin loads ([`Skin::load`]):
//! style properties are parsed by the core's style parser (unknown
//! properties and invalid values are errors, never reinterpreted), shaders
//! compile and their uniforms are checked, files are read through
//! [`SkinFiles`] within size limits and no path leaves the skin. Hover and
//! press then ride the core's native state styles: no JS, no re-resolution
//! per state change.
//!
//! Swapping skins is swapping a [`Skin`] value (cheap to clone, on the UI
//! thread): a
//! component that reads it from a signal re-applies its part, and its state
//! is untouched. A screen transition (`screen_transition()` with the skin's
//! id as its value) can cross the swap with a shader.
//!
//! ```
//! use nsh_skin::{MemoryFiles, Skin};
//!
//! let files = MemoryFiles::new().with(
//!     "skin.json",
//!     br##"{
//!         "format": 1,
//!         "id": "graphite",
//!         "tokens": { "accent": "#f5c518" },
//!         "parts": {
//!             "button": {
//!                 "style": { "borderRadius": 6, "backgroundColor": "#2b2b2b" },
//!                 "states": { "active": { "backgroundColor": "#1f1f1f" },
//!                             "checked": { "backgroundColor": "$accent" } }
//!             }
//!         }
//!     }"##
//!     .to_vec(),
//! );
//! let skin = Skin::load(&files).unwrap();
//! assert!(skin.part("button").is_some());
//! ```
//!
//! The format is `docs/dev/skins.md`'s.

mod apply;
mod files;
mod format;
mod load;

pub use apply::LayerSlot;
#[cfg(feature = "package")]
pub use files::PackageFiles;
pub use files::{DirFiles, MemoryFiles, SkinFiles};
pub use load::{
    Cue, CueTrigger, Haptic, Layer, LayerContent, MAX_FILE_BYTES, MAX_IMAGE_BYTES, MAX_LAYERS,
    MAX_PARTS, MAX_SKIN_BYTES, Part, PartState, Skin, SkinError, SkinImage, SkinSound,
};
