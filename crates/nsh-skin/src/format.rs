//! `skin.json` as it is written: every object refuses fields it does not
//! know, so a typo is an error rather than a look that silently differs.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct SkinJson {
    pub(crate) format: u32,
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    pub(crate) tokens: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) images: BTreeMap<String, ImageJson>,
    #[serde(default)]
    pub(crate) shaders: BTreeMap<String, ShaderJson>,
    #[serde(default)]
    pub(crate) sounds: BTreeMap<String, SoundJson>,
    #[serde(default)]
    pub(crate) parts: BTreeMap<String, PartJson>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ImageJson {
    pub(crate) src: String,
    /// Natural size in points, `[width, height]`.
    #[serde(default)]
    pub(crate) size: Option<[f32; 2]>,
    #[serde(default)]
    pub(crate) rendering: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ShaderJson {
    pub(crate) src: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct SoundJson {
    pub(crate) src: String,
    #[serde(default)]
    pub(crate) volume: Option<f32>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct PartJson {
    #[serde(default)]
    pub(crate) style: BTreeMap<String, Value>,
    #[serde(default)]
    pub(crate) states: BTreeMap<String, BTreeMap<String, Value>>,
    #[serde(default)]
    pub(crate) underlay: Vec<LayerJson>,
    #[serde(default)]
    pub(crate) overlay: Vec<LayerJson>,
    #[serde(default)]
    pub(crate) cues: Vec<CueJson>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct LayerJson {
    #[serde(default)]
    pub(crate) style: BTreeMap<String, Value>,
    #[serde(default)]
    pub(crate) image: Option<String>,
    /// Nine slices: one inset or one to four, as CSS's `margin`.
    #[serde(default)]
    pub(crate) slice: Option<Value>,
    #[serde(default)]
    pub(crate) shader: Option<String>,
    #[serde(default)]
    pub(crate) uniforms: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct CueJson {
    pub(crate) on: String,
    #[serde(default)]
    pub(crate) sound: Option<String>,
    #[serde(default)]
    pub(crate) haptic: Option<String>,
}
