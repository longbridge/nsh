//! The Cargo features of a native release runner that an app needs,
//! worked out from what its bundle imports ([`linked_gates`]): `nsh
//! package` builds an app's own runner with them (#1878).

use std::{fmt, sync::Mutex};

use serde::{Deserialize, Deserializer, de};

use crate::{package::PackageTarget, ui, web::linked_gates};

/// A runner feature and why it is kept or left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    pub feature: &'static str,
    pub keep: bool,
    pub why: String,
}

/// `nsh.json`'s `"features"`: the features a package keeps whatever the app
/// is seen to use, as a list (`["plot"]`), or each feature with whether it
/// is kept (`{ "plot": true, "math": false }`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AppFeatures {
    pub keep: Vec<String>,
    /// Those left out though the app may use them, of [`LEAVABLE`] only
    /// ([`Self::check`]).
    pub leave_out: Vec<String>,
}

/// The features an app may leave out of its package: without them code and
/// formulas show as plain text. Without any other, what needs it fails.
const LEAVABLE: &[&str] = &["highlight", "math"];

impl AppFeatures {
    /// Drops what cannot be left out, saying so in `ignored`.
    pub(crate) fn check(&mut self, ignored: &mut Vec<String>) {
        self.leave_out.retain(|name| {
            let can = LEAVABLE.contains(&name.as_str());
            if !can {
                ignored.push(format!(
                    "features.{name}: only `highlight` and `math` can be left out"
                ));
            }
            can
        });
    }

    pub(crate) fn keeps(&self, feature: &str) -> bool {
        self.keep.iter().any(|f| f == feature)
    }

    /// Says what a runner linked without the parts `linked_out` goes without
    /// as `nsh.json` asks, and what it has all the same.
    pub(crate) fn note_left_out(&self, linked_out: &[String]) {
        ui::debug(format!("left out: {}", linked_out.join(", ")));
        for feature in &self.leave_out {
            match linked_out.contains(feature) {
                true => note_left_out(feature),
                false => warn_kept(feature, "this runner cannot go without it"),
            }
        }
    }

    /// Warns of what `nsh.json` leaves out and a package made just now has,
    /// where nothing said so: its runner is a prebuilt one used as it is.
    pub(crate) fn warn_unsettled(&self) {
        for feature in &self.leave_out {
            if !said(feature) {
                warn_kept(feature, "its runner is the prebuilt one, with every part");
            }
        }
    }

    /// Whether a package has `feature`, which its app is seen to need
    /// (`used`) or not.
    pub(crate) fn settle(&self, feature: &str, used: bool) -> bool {
        (used || self.keeps(feature)) && !self.leaves_out(feature)
    }

    pub(crate) fn leaves_out(&self, feature: &str) -> bool {
        self.leave_out.iter().any(|f| f == feature)
    }
}

/// The features this command said a package has or goes without: a runner
/// built for several architectures says it once.
static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn said(feature: &str) -> bool {
    SAID.lock().unwrap().iter().any(|f| f == feature)
}

/// Whether this is the first time the command says what became of `feature`.
fn say(feature: &str) -> bool {
    let first = !said(feature);
    if first {
        SAID.lock().unwrap().push(feature.to_owned());
    }
    first
}

/// Warns that the package has `feature`, which `nsh.json` leaves out.
pub(crate) fn warn_kept(feature: &str, why: &str) {
    if say(feature) {
        ui::warn(format!(
            "nsh.json leaves `{feature}` out, but the package has it: {why}"
        ));
    }
}

/// Says that the package shows plain text for `feature`: `nsh run` does not.
pub(crate) fn note_left_out(feature: &str) {
    if !say(feature) {
        return;
    }
    let plain = match feature {
        "math" => "formulas show as their TeX",
        _ => "code shows without colors",
    };
    ui::note(format!(
        "left out `{feature}`, as nsh.json says: {plain} in the package"
    ));
}

/// A list of the features kept.
impl<const N: usize> From<[&str; N]> for AppFeatures {
    fn from(keep: [&str; N]) -> Self {
        Self {
            keep: keep.map(str::to_owned).into(),
            leave_out: Vec::new(),
        }
    }
}

// By hand, not an untagged enum: an entry that does not read then fails at
// its own path, and `nsh.json`'s reader drops it alone, not every feature.
impl<'de> Deserialize<'de> for AppFeatures {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = AppFeatures;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of features, or an object of features with true or false")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<AppFeatures, A::Error> {
                let mut features = AppFeatures::default();
                while let Some(name) = seq.next_element()? {
                    features.keep.push(name);
                }
                Ok(features)
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<AppFeatures, A::Error> {
                let mut features = AppFeatures::default();
                while let Some((name, keep)) = map.next_entry::<String, bool>()? {
                    match keep {
                        true => features.keep.push(name),
                        false => features.leave_out.push(name),
                    }
                }
                Ok(features)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// The optional runner features and the gates ([`linked_gates`]) that
/// need each. An empty list: no import tells, so the feature is kept.
const BY_GATE: &[(&str, &[&str])] = &[
    ("shader", &["nsh_feature_shader"]),
    ("editor", &["nsh_part_editor", "nsh_part_diff"]),
    ("rich-editor", &["nsh_part_rich_editor"]),
    ("plot", &["nsh_part_plot"]),
    ("term", &["nsh_part_term"]),
    ("emoji-picker", &["nsh_part_emoji_picker"]),
    // Code blocks and formulas come with text the app shows, so any view
    // that renders Markdown or code keeps them.
    (
        "highlight",
        &[
            "nsh_part_text_view",
            "nsh_part_editor",
            "nsh_part_diff",
            "nsh_part_rich_editor",
        ],
    ),
    ("math", &["nsh_part_text_view", "nsh_part_rich_editor"]),
    ("zlib", &["nsh_std_zlib"]),
    ("crypto", &["nsh_std_crypto"]),
];

/// Features kept by the native modules an app imports by specifier.
const BY_MODULE: &[(&str, &str)] = &[("websocket", "websocket"), ("updater", "nsh/updater")];

/// Features no import tells about: an image URL or `fetch` call comes
/// from data, so nothing proves them unused.
const ALWAYS: &[(&str, &str)] = &[
    ("js", "the app has a JS bundle"),
    (
        "net",
        "`fetch` and remote images depend on data, not imports",
    ),
    ("svg", "an image's format depends on data, not imports"),
    // Linux's and Windows' decoder of WebP images (image-webp).
    ("webp", "an image's format depends on data, not imports"),
];

/// `nsh`'s exports that play sound: Linux's `sound` (GStreamer) decodes
/// and plays a `Sound`; `AudioPlayer` and `Video` play through GTK there.
const SOUND_EXPORTS: &[&str] = &["Sound"];

/// `nsh`'s exports that need Windows' `media` (Media Foundation and
/// XAudio2): sounds, players and videos all play through it.
const MEDIA_EXPORTS: &[&str] = &["Sound", "AudioPlayer", "Video"];

/// What the app's own Rust code may use that no bundle import tells
/// about ([`crate::rust_app::rust_code_use`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RustCodeUse {
    /// It may make a web view (#2377).
    pub web_view: bool,
    /// It may make a shader or GPU view, which needs the `shader` feature:
    /// one its UI sets' components mount, which the bundle never spells.
    pub shader: bool,
    /// It may load a sound.
    pub sound: bool,
    /// It may load a sound, or make an audio player or a video.
    pub media: bool,
    /// It may call `prompt_for_update`, whose window on the desktops is
    /// `nsh/base`'s `text_view` part's.
    pub prompt_for_update: bool,
}

/// The runner features for an app whose bundle uses `uses` (`None`: not
/// analyzed, keep everything), plus those `features` keeps (dynamic access,
/// or what its own Rust code needs) and those `rust`, the app's own Rust
/// code, may need, without those `features` leaves out.
pub(crate) fn choose(
    uses: Option<&nsh_bundler::NativeUse>,
    features: &AppFeatures,
    rust: RustCodeUse,
) -> Vec<Choice> {
    choose_by(&linked_gates(uses), uses, features, rust)
}

/// [`choose`] for a bundle that links `gates`.
fn choose_by(
    gates: &[String],
    uses: Option<&nsh_bundler::NativeUse>,
    features: &AppFeatures,
    rust: RustCodeUse,
) -> Vec<Choice> {
    let named = |f: &str| features.keeps(f);
    let mut out = Vec::new();
    for (feature, why) in ALWAYS {
        out.push(Choice {
            feature,
            keep: true,
            why: (*why).into(),
        });
    }
    for (feature, need) in BY_GATE {
        if features.leaves_out(feature) {
            out.push(Choice {
                feature,
                keep: false,
                why: "`nsh.json` leaves it out".into(),
            });
            continue;
        }
        let hit = need.iter().find(|g| gates.iter().any(|x| x == *g));
        // A shader or GPU view made by the app's Rust code needs the shader
        // compiler as one imported from its bundle does.
        let by_rust = (*feature == "shader" && rust.shader)
            .then_some("the app's Rust code may make a shader or GPU view");
        out.push(match (hit, named(feature), uses.is_none()) {
            (_, _, true) => Choice {
                feature,
                keep: true,
                why: "the bundle was not analyzed".into(),
            },
            (Some(g), _, _) => Choice {
                feature,
                keep: true,
                why: format!("the app links `{g}`"),
            },
            (None, true, _) => Choice {
                feature,
                keep: true,
                why: "the app keeps it".into(),
            },
            (None, false, _) => match by_rust {
                Some(why) => Choice {
                    feature,
                    keep: true,
                    why: why.into(),
                },
                None => Choice {
                    feature,
                    keep: false,
                    why: "nothing reachable uses it".into(),
                },
            },
        });
    }
    for (feature, module) in BY_MODULE {
        let imported = uses.is_none_or(|u| u.computed_import || u.imports.contains_key(*module));
        // The global `WebSocket` is the `websocket` module's native side.
        let global = *feature == "websocket" && uses.is_some_and(|u| u.global_websocket);
        out.push(if global {
            Choice {
                feature,
                keep: true,
                why: "the app may use the global `WebSocket`".into(),
            }
        } else if imported {
            Choice {
                feature,
                keep: true,
                why: format!("the app may import `{module}`"),
            }
        } else if named(feature) {
            Choice {
                feature,
                keep: true,
                why: "the app keeps it".into(),
            }
        } else {
            Choice {
                feature,
                keep: false,
                why: format!("nothing imports `{module}`"),
            }
        });
    }
    // The system libraries below: kept by what the bundle cannot tell
    // apart, else by what the bundle (`found`) or the app's Rust code
    // (`by_rust`) may use, or by `nsh.json`.
    let unknown = match uses {
        None => Some("the bundle was not analyzed"),
        Some(u) if u.computed_import => Some("the app loads modules by computed names"),
        Some(_) => None,
    };
    let why = |feature: &str, found: Option<String>, by_rust: Option<&str>| {
        unknown
            .map(str::to_owned)
            .or(found)
            .or(by_rust.map(str::to_owned))
            .or_else(|| named(feature).then(|| "the app keeps it".to_owned()))
    };
    let imports = |names: &[&str]| {
        let imported = uses.and_then(|u| u.imports.get("nsh"))?;
        let name = names.iter().find(|n| imported.has(n))?;
        Some(format!("the app imports `{name}`"))
    };
    let made = |made: bool, what: &str| made.then(|| format!("the app makes a `{what}`"));
    // A web view (Linux: WebKitGTK, a large system library) only when the
    // app may make one (#2377).
    let web_view = why(
        "webview",
        made(uses.is_some_and(|u| u.web_view), "WebView"),
        rust.web_view
            .then_some("the app's Rust code may make a web view"),
    );
    // Linux's GStreamer only when the app may load a `Sound`; GTK plays
    // `AudioPlayer` and `Video` without it.
    let sound = why(
        "sound",
        imports(SOUND_EXPORTS),
        rust.sound.then_some("the app's Rust code may load a sound"),
    );
    // Windows' Media Foundation and XAudio2 only when the app may play a
    // sound, an audio player or a video.
    let media = why(
        "media",
        imports(MEDIA_EXPORTS).or_else(|| made(uses.is_some_and(|u| u.video), "Video")),
        rust.media
            .then_some("the app's Rust code may play a sound or a video"),
    );
    for (feature, why, unused) in [
        ("webview", web_view, "nothing makes a `WebView`"),
        ("sound", sound, "nothing imports `Sound`"),
        (
            "media",
            media,
            "nothing imports `Sound` or `AudioPlayer`, or makes a `Video`",
        ),
    ] {
        out.push(Choice {
            feature,
            keep: why.is_some(),
            why: why.unwrap_or_else(|| unused.into()),
        });
    }
    out
}

/// The specifier apps import `nsh-extra`'s modules from, its package's
/// name.
pub(crate) const EXTRA_SPECIFIER: &str = "nsh-extra";

/// Each export of `nsh-extra` and the feature that makes it.
pub(crate) const EXTRA_EXPORTS: &[(&str, &str)] = &[
    ("Camera", "camera"),
    ("Location", "location"),
    ("Photos", "photos"),
    ("PhotosPicker", "photos"),
    ("Push", "push"),
    ("Share", "share"),
    ("Speech", "speech"),
    ("SpeechSession", "speech"),
];

/// The gate a bundle links a part a host reports by
/// (`nsh_engine::HOST_PARTS`): `nsh_std_<module>` for a standard module,
/// `nsh_part_<part>` for `nsh/base`'s parts and `nsh-extra`'s modules
/// (`rich-editor`: `nsh_part_rich_editor`; `extra-camera`:
/// `nsh_part_extra_camera`).
pub(crate) fn gate_of(part: &str) -> String {
    let name = part.replace('-', "_");
    if ["zlib", "crypto"].contains(&part) {
        format!("nsh_std_{name}")
    } else {
        format!("nsh_part_{name}")
    }
}

/// The parts a host reports (`nsh_engine::HOST_PARTS`) whose modules a
/// bundle using `uses` imports by name: `zlib` and `crypto` imported,
/// `nsh/base/plot`, `nsh/base`'s parts by the exports imported (`editor`
/// for an `Editor`, `diff` for a `DiffView`) and `nsh-extra`'s modules by
/// theirs (`extra-speech` for `Speech`). What [`choose`] keeps on guesses
/// is left out: a computed `import()`, the global `crypto`, and
/// `nsh/base` or `nsh-extra` taken whole.
pub(crate) fn imported_parts(uses: &nsh_bundler::NativeUse) -> Vec<&'static str> {
    let mut named = uses.clone();
    named.computed_import = false;
    named.global_crypto = false;
    named.global_websocket = false;
    if matches!(
        named.imports.get(nsh_base::SPECIFIER),
        Some(nsh_bundler::Imported::All)
    ) {
        named.imports.remove(nsh_base::SPECIFIER);
    }
    let gates = linked_gates(Some(&named));
    let mut parts: Vec<&'static str> = nsh_engine::HOST_PARTS
        .iter()
        .copied()
        .filter(|part| gates.contains(&gate_of(part)))
        .collect();
    if let Some(nsh_bundler::Imported::Names(names)) = uses.imports.get(EXTRA_SPECIFIER) {
        for (export, module) in EXTRA_EXPORTS {
            let part = nsh_engine::HOST_PARTS
                .iter()
                .find(|p| p.strip_prefix("extra-") == Some(*module));
            if let Some(part) = part.filter(|p| names.contains(*export) && !parts.contains(p)) {
                parts.push(part);
            }
        }
    }
    parts
}

/// The features that have Link Kit gates of their own and are reported in
/// `nsh_engine::HOST_PARTS`: a runner linked for an app ([`crate::runner_link`])
/// keeps each part or standard module when [`choose`] keeps its feature
/// (including explicit `nsh.json` `"features"`).
const PART_FEATURES: &[&str] = &[
    "editor",
    "rich-editor",
    "plot",
    "term",
    "emoji-picker",
    "zlib",
    "crypto",
];

/// Degrading optional features that also have Link Kit gates of their own
/// (`nsh_feature_*`) without being load-failing `HOST_PARTS`.
const FEATURE_GATES: &[&str] = &["shader", "websocket", "highlight", "math", "updater"];

/// Official `nsh-extra` modules that have Link Kit gates (`nsh_part_extra_*`).
const EXTRA_LINK_MODULES: &[&str] = &["camera", "location", "photos", "push", "share", "speech"];

/// Maps `nsh-extra` Cargo feature names to their Link Kit gate symbols
/// (`nsh_part_extra_<module>`). Returns `None` if an unknown feature is asked
/// for so `nsh package` falls back to Cargo.
pub(crate) fn extra_gates(features: &[String]) -> Option<Vec<String>> {
    let mut gates = Vec::with_capacity(features.len());
    for feature in features {
        if !EXTRA_LINK_MODULES.contains(&feature.as_str()) {
            return None;
        }
        let gate = format!("nsh_part_extra_{feature}");
        if !gates.contains(&gate) {
            gates.push(gate);
        }
    }
    Some(gates)
}

/// The part of `nsh/base` whose setup installs the window of `promptForUpdate`
/// (`nsh/updater`), which shows the notes in a `TextView`
/// (`nsh_base::parts::text_view`). Without it the core asks in the
/// system's alert.
const UPDATE_PROMPT_GATE: &str = "nsh_part_text_view";

/// The gates of the parts of `nsh/base` a runner linked for the app keeps:
/// those its bundle links ([`linked_gates`]), those of the part
/// features [`choose`] keeps, and on the desktops the update prompt's
/// ([`UPDATE_PROMPT_GATE`]) when the bundle may call `promptForUpdate` or
/// the app's Rust code `prompt_for_update`.
pub(crate) fn part_gates(
    uses: Option<&nsh_bundler::NativeUse>,
    features: &AppFeatures,
    rust: RustCodeUse,
    target: PackageTarget,
) -> Vec<String> {
    let mut gates = linked_gates(uses);
    // The prompt shows its window on the desktops only: elsewhere the
    // system's alert asks, with no part of `nsh/base`.
    let desktop = matches!(
        target,
        PackageTarget::Linux | PackageTarget::Macos | PackageTarget::Windows
    );
    let prompts = rust.prompt_for_update
        || uses.is_some_and(|u| {
            u.imports
                .get("nsh/updater")
                .is_some_and(|i| i.has("promptForUpdate"))
        });
    if desktop && prompts && !gates.iter().any(|g| g == UPDATE_PROMPT_GATE) {
        gates.push(UPDATE_PROMPT_GATE.to_owned());
    }
    // By the gates so far: the update prompt's window shows its notes with
    // `highlight` and `math` too.
    for choice in choose_by(&gates.clone(), uses, features, rust) {
        if !choice.keep
            || (!PART_FEATURES.contains(&choice.feature)
                && !FEATURE_GATES.contains(&choice.feature))
        {
            continue;
        }
        // Those with a gate of their own, not that of what needs them.
        if ["websocket", "highlight", "math", "updater"].contains(&choice.feature) {
            let gate = format!("nsh_feature_{}", choice.feature);
            if !gates.contains(&gate) {
                gates.push(gate);
            }
            continue;
        }
        let need = BY_GATE
            .iter()
            .find(|(feature, _)| *feature == choice.feature)
            .map_or(&[][..], |(_, need)| *need);
        for gate in need {
            if !gates.iter().any(|g| g == gate) {
                gates.push((*gate).to_owned());
            }
        }
    }
    gates
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(code: &str) -> nsh_bundler::NativeUse {
        let mut uses = nsh_bundler::NativeUse::default();
        uses.add(code, |s| {
            s == "nsh" || s.starts_with("nsh/") || s == "websocket"
        });
        uses
    }

    fn web_view() -> RustCodeUse {
        RustCodeUse {
            web_view: true,
            ..Default::default()
        }
    }

    /// The parts a host reports (`nsh_engine::HOST_PARTS`) other than
    /// `nsh-extra`'s are those whose gates the load-failing features here
    /// (`PART_FEATURES`, `zlib`, `crypto`) need, one part per gate: what a
    /// package's `parts` lists for the gates its bundle links.
    #[test]
    fn host_parts_are_named_after_their_gates() {
        let gates: Vec<&str> = BY_GATE
            .iter()
            .filter(|(feature, _)| {
                PART_FEATURES
                    .iter()
                    .chain(&["zlib", "crypto"])
                    .any(|f| f == feature)
            })
            .flat_map(|(_, gates)| gates.iter().copied())
            .collect();
        let parts = nsh_engine::HOST_PARTS
            .iter()
            .filter(|p| !p.starts_with("extra-"));
        for part in parts.clone() {
            let gate = gate_of(part);
            assert!(
                gates.contains(&gate.as_str()),
                "no feature links `{gate}` of part `{part}`"
            );
        }
        for gate in gates {
            assert!(
                parts.clone().any(|p| gate_of(p) == gate),
                "a host does not report the part of `{gate}`"
            );
        }
    }

    fn kept(choices: &[Choice]) -> Vec<&'static str> {
        choices
            .iter()
            .filter(|c| c.keep)
            .map(|c| c.feature)
            .collect()
    }

    #[test]
    fn a_button_app_leaves_the_large_parts_out() {
        let uses = bundle("import { Button } from 'nsh/base'; Button;");
        assert_eq!(
            kept(&choose(Some(&uses), &[].into(), RustCodeUse::default())),
            ["js", "net", "svg", "webp"]
        );
    }

    #[test]
    fn an_import_keeps_its_feature_and_dropping_it_leaves_it_out() {
        let with = bundle("import { Editor } from 'nsh/base'; Editor;");
        let k = kept(&choose(Some(&with), &[].into(), RustCodeUse::default()));
        assert!(k.contains(&"editor") && k.contains(&"highlight"), "{k:?}");
        let k = kept(&choose(
            Some(&bundle("import { Button } from 'nsh/base'; Button;")),
            &[].into(),
            RustCodeUse::default(),
        ));
        assert!(!k.contains(&"editor"), "{k:?}");
    }

    #[test]
    fn a_gpu_view_keeps_the_shader_feature() {
        let by_import =
            bundle("import { gpuView } from 'nsh'; gpuView('app/scene', { props: [] });");
        assert!(
            kept(&choose(
                Some(&by_import),
                &[].into(),
                RustCodeUse::default()
            ))
            .contains(&"shader")
        );
        // A view the app's Rust code makes: no import tells.
        let button = bundle("import { Button } from 'nsh/base'; Button;");
        let made = |shader| {
            let c = choose(
                Some(&button),
                &[].into(),
                RustCodeUse {
                    shader,
                    ..Default::default()
                },
            );
            c.iter().any(|c| c.feature == "shader" && c.keep)
        };
        assert!(made(true));
        assert!(!made(false));
    }

    /// An app that imports one of its own UI sets keeps `shader` only when
    /// its Rust code may make a shader or GPU view: a set of plain
    /// components does not ship the GPU stack (`wgpu`, Windows'
    /// `dxcompiler.dll`).
    #[test]
    fn an_app_set_keeps_the_shader_feature_only_by_its_rust_code() {
        let mut badge = nsh_bundler::NativeUse::default();
        badge.add("import { Badge } from 'app/ui'; Badge;", |s| s == "app/ui");
        let set = crate::web::AppSet {
            specifier: "app/ui".into(),
            ..Default::default()
        };
        let gates = crate::web::linked_gates_of(Some(&badge), &[set]);
        let shader = |rust| {
            choose_by(&gates, Some(&badge), &[].into(), rust)
                .into_iter()
                .find(|c| c.feature == "shader")
                .unwrap()
        };
        let plain = shader(RustCodeUse::default());
        assert!(!plain.keep, "{plain:?}");
        let drawn = shader(RustCodeUse {
            shader: true,
            ..Default::default()
        });
        assert!(drawn.keep, "{drawn:?}");
    }

    #[test]
    fn a_linked_runner_keeps_the_parts_imported_or_named() {
        let button = bundle("import { Button } from 'nsh/base'; Button;");
        let gates = part_gates(
            Some(&button),
            &[].into(),
            RustCodeUse::default(),
            PackageTarget::Macos,
        );
        assert!(!gates.iter().any(|g| g == "nsh_part_editor"), "{gates:?}");
        let gates = part_gates(
            Some(&button),
            &["plot"].into(),
            RustCodeUse::default(),
            PackageTarget::Macos,
        );
        assert!(gates.iter().any(|g| g == "nsh_part_plot"), "{gates:?}");
        let editor = bundle("import { Editor } from 'nsh/base'; Editor;");
        let gates = part_gates(
            Some(&editor),
            &[].into(),
            RustCodeUse::default(),
            PackageTarget::Macos,
        );
        assert!(gates.iter().any(|g| g == "nsh_part_editor"), "{gates:?}");
        // Highlighting is kept with a `TextView`, but is not a part.
        let text = bundle("import { TextView } from 'nsh/base'; TextView;");
        let gates = part_gates(
            Some(&text),
            &[].into(),
            RustCodeUse::default(),
            PackageTarget::Macos,
        );
        assert!(!gates.iter().any(|g| g == "nsh_part_editor"), "{gates:?}");
    }

    #[test]
    fn the_update_prompt_keeps_its_window() {
        let has_window_on = |target, code: &str| {
            let gates = part_gates(
                Some(&bundle(code)),
                &[].into(),
                RustCodeUse::default(),
                target,
            );
            gates.iter().any(|g| g == "nsh_part_text_view")
        };
        let has_window = |code: &str| has_window_on(PackageTarget::Macos, code);
        // An app of `nsh`'s views only, as `nsh init` makes it.
        let prompt = "import { View } from 'nsh'; import { promptForUpdate } from 'nsh/updater'; View; promptForUpdate();";
        assert!(has_window(prompt));
        assert!(has_window_on(PackageTarget::Windows, prompt));
        assert!(has_window_on(PackageTarget::Linux, prompt));
        assert!(has_window(
            "import * as updater from 'nsh/updater'; updater.promptForUpdate();"
        ));
        assert!(has_window("import('nsh/updater');"));
        // The rest of the updater shows nothing of NSH's.
        assert!(!has_window(
            "import { checkForUpdate } from 'nsh/updater'; checkForUpdate();"
        ));
        // iOS and Android ask in the system's alert.
        assert!(!has_window_on(PackageTarget::Ios, prompt));
        assert!(!has_window_on(PackageTarget::Android, prompt));
        // The app's own Rust code may prompt where its bundle does not.
        let rust_prompts = |target| {
            let rust = RustCodeUse {
                prompt_for_update: true,
                ..Default::default()
            };
            let gates = part_gates(
                Some(&bundle("import { View } from 'nsh'; View;")),
                &[].into(),
                rust,
                target,
            );
            gates.iter().any(|g| g == "nsh_part_text_view")
        };
        assert!(rust_prompts(PackageTarget::Macos));
        assert!(rust_prompts(PackageTarget::Windows));
        assert!(rust_prompts(PackageTarget::Linux));
        assert!(!rust_prompts(PackageTarget::Ios));
        assert!(!rust_prompts(PackageTarget::Android));
    }

    #[test]
    fn text_view_keeps_highlight_and_math() {
        let k = kept(&choose(
            Some(&bundle("import { TextView } from 'nsh/base'; TextView;")),
            &[].into(),
            RustCodeUse::default(),
        ));
        assert!(k.contains(&"highlight") && k.contains(&"math"), "{k:?}");
    }

    /// `nsh.json` leaves `highlight` and `math` out whatever the app shows,
    /// also when the bundle was not analyzed (#9476).
    #[test]
    fn highlight_and_math_are_left_out_when_nsh_json_says_so() {
        let features: AppFeatures =
            serde_json::from_str(r#"{ "plot": true, "math": false }"#).unwrap();
        assert!(features.settle("highlight", true) && features.settle("plot", false));
        assert!(!features.settle("math", true) && !features.settle("term", false));
        let view = bundle("import { TextView } from 'nsh/base'; TextView;");
        for uses in [Some(&view), None] {
            let k = kept(&choose(uses, &features, RustCodeUse::default()));
            assert!(k.contains(&"highlight") && k.contains(&"plot"), "{k:?}");
            assert!(!k.contains(&"math"), "{k:?}");
        }
        let gates = |features: &AppFeatures, code| {
            part_gates(
                Some(&bundle(code)),
                features,
                RustCodeUse::default(),
                PackageTarget::Macos,
            )
        };
        let has = |gates: &[String], gate: &str| gates.iter().any(|g| g == gate);
        let view = "import { TextView } from 'nsh/base'; TextView;";
        let g = gates(&features, view);
        assert!(has(&g, "nsh_part_text_view"), "{g:?}");
        assert!(has(&g, "nsh_feature_highlight"), "{g:?}");
        assert!(!has(&g, "nsh_feature_math"), "{g:?}");
        // The update prompt's window shows its notes as a `TextView` does.
        let prompt = "import { promptForUpdate } from 'nsh/updater'; promptForUpdate();";
        let g = gates(&[].into(), prompt);
        assert!(has(&g, "nsh_feature_highlight") && has(&g, "nsh_feature_math"));
        assert!(!has(&gates(&features, prompt), "nsh_feature_math"));
        // Neither is in an app that shows no text of the kind, and keeping
        // one brings no part of `nsh/base`.
        let button = "import { Button } from 'nsh/base'; Button;";
        let g = gates(&[].into(), button);
        assert!(!has(&g, "nsh_feature_highlight") && !has(&g, "nsh_feature_math"));
        let g = gates(&["highlight"].into(), button);
        assert!(has(&g, "nsh_feature_highlight"));
        assert!(!has(&g, "nsh_part_text_view") && !has(&g, "nsh_part_editor"));
    }

    #[test]
    fn what_cannot_be_told_keeps_everything() {
        assert!(
            choose(None, &[].into(), RustCodeUse::default())
                .iter()
                .all(|c| c.keep)
        );
        let k = choose(
            Some(&bundle("const m = 'nsh/' + x; import(m);")),
            &[].into(),
            RustCodeUse::default(),
        );
        assert!(k.iter().all(|c| c.keep), "{k:?}");
    }

    #[test]
    fn the_global_websocket_keeps_websocket() {
        let uses = bundle("const ws = new WebSocket('wss://example.com'); ws;");
        assert!(uses.global_websocket);
        assert!(
            kept(&choose(Some(&uses), &[].into(), RustCodeUse::default())).contains(&"websocket")
        );
        let uses = bundle("import { Button } from 'nsh/base'; Button;");
        assert!(
            !kept(&choose(Some(&uses), &[].into(), RustCodeUse::default())).contains(&"websocket")
        );
    }

    #[test]
    fn modules_and_named_features_are_kept() {
        let uses = bundle("import { connect } from 'websocket'; connect;");
        let k = kept(&choose(
            Some(&uses),
            &["plot"].into(),
            RustCodeUse::default(),
        ));
        assert!(
            k.contains(&"websocket") && k.contains(&"plot") && !k.contains(&"updater"),
            "{k:?}"
        );
    }

    #[test]
    fn web_view_only_when_something_makes_one() {
        let has = |c: &[Choice]| c.iter().any(|c| c.feature == "webview" && c.keep);
        let plain = bundle("import { Text } from 'nsh'; element('text');");
        assert!(!has(&choose(
            Some(&plain),
            &[].into(),
            RustCodeUse::default()
        )));
        assert!(has(&choose(Some(&plain), &[].into(), web_view())));
        assert!(has(&choose(
            Some(&plain),
            &["webview"].into(),
            RustCodeUse::default()
        )));
        assert!(has(&choose(
            Some(&bundle("element('webview', {});")),
            &[].into(),
            RustCodeUse::default()
        )));
        assert!(has(&choose(None, &[].into(), RustCodeUse::default())));
    }

    #[test]
    fn sound_and_media_only_when_the_app_plays_them() {
        let has = |c: &[Choice], f: &str| c.iter().any(|c| c.feature == f && c.keep);
        let none = RustCodeUse::default();
        // A button app, as sysmon's: neither GStreamer nor Media Foundation.
        let plain =
            bundle("import { Button } from 'nsh/base'; import { View } from 'nsh'; Button; View;");
        let c = choose(Some(&plain), &[].into(), none);
        assert!(!has(&c, "sound") && !has(&c, "media"), "{c:?}");
        // `Sound` needs both.
        let c = choose(
            Some(&bundle("import { Sound } from 'nsh'; Sound.load('a.wav');")),
            &[].into(),
            none,
        );
        assert!(has(&c, "sound") && has(&c, "media"), "{c:?}");
        // GTK plays `AudioPlayer` and `Video` on Linux: only Windows' `media`.
        for code in [
            "import { AudioPlayer } from 'nsh'; new AudioPlayer('a.mp3');",
            "import { Video } from 'nsh'; f(Video);",
            "_$element('video', { src: 'a.mp4' });",
        ] {
            let c = choose(Some(&bundle(code)), &[].into(), none);
            assert!(!has(&c, "sound") && has(&c, "media"), "{code}: {c:?}");
        }
        // A namespace used whole may load a sound.
        let c = choose(
            Some(&bundle("import * as n from 'nsh'; use(n);")),
            &[].into(),
            none,
        );
        assert!(has(&c, "sound") && has(&c, "media"), "{c:?}");
        // What cannot be told, the app's Rust code and `nsh.json` keep them.
        for c in [
            choose(None, &[].into(), none),
            choose(Some(&bundle("import(name);")), &[].into(), none),
            choose(
                Some(&plain),
                &[].into(),
                RustCodeUse {
                    sound: true,
                    media: true,
                    ..Default::default()
                },
            ),
            choose(Some(&plain), &["sound", "media"].into(), none),
        ] {
            assert!(has(&c, "sound") && has(&c, "media"), "{c:?}");
        }
        let c = choose(
            Some(&plain),
            &[].into(),
            RustCodeUse {
                media: true,
                ..Default::default()
            },
        );
        assert!(!has(&c, "sound") && has(&c, "media"), "{c:?}");
    }

    #[test]
    fn part_gates_keeps_explicit_std_module_features_from_config() {
        let plain = bundle("import { View } from 'nsh'; use(View);");
        let gates = part_gates(
            Some(&plain),
            &[].into(),
            RustCodeUse::default(),
            PackageTarget::Macos,
        );
        assert!(!gates.iter().any(|g| g == "nsh_std_zlib"), "{gates:?}");
        assert!(!gates.iter().any(|g| g == "nsh_std_crypto"), "{gates:?}");

        let kept = part_gates(
            Some(&plain),
            &["zlib", "crypto"].into(),
            RustCodeUse::default(),
            PackageTarget::Ios,
        );
        assert!(kept.iter().any(|g| g == "nsh_std_zlib"), "{kept:?}");
        assert!(kept.iter().any(|g| g == "nsh_std_crypto"), "{kept:?}");
    }

    #[test]
    fn part_gates_and_extra_gates_handle_websocket_and_nsh_extra() {
        let plain = bundle("import { View } from 'nsh'; use(View);");
        let gates = part_gates(
            Some(&plain),
            &[].into(),
            RustCodeUse::default(),
            PackageTarget::Macos,
        );
        assert!(
            !gates.iter().any(|g| g == "nsh_feature_websocket"),
            "{gates:?}"
        );

        let with_ws = bundle("import { connect } from 'websocket'; use(connect);");
        let gates = part_gates(
            Some(&with_ws),
            &[].into(),
            RustCodeUse::default(),
            PackageTarget::Macos,
        );
        assert!(
            gates.iter().any(|g| g == "nsh_feature_websocket"),
            "{gates:?}"
        );

        let explicit_ws = part_gates(
            Some(&plain),
            &["websocket"].into(),
            RustCodeUse::default(),
            PackageTarget::Macos,
        );
        assert!(
            explicit_ws.iter().any(|g| g == "nsh_feature_websocket"),
            "{explicit_ws:?}"
        );

        // The updater: imported (its prompt's part too), or kept by name.
        let updater = "nsh_feature_updater".to_owned();
        let with_updater =
            bundle("import { promptForUpdate } from 'nsh/updater'; use(promptForUpdate);");
        for (uses, keep, linked) in [
            (&plain, AppFeatures::default(), false),
            (&with_updater, AppFeatures::default(), true),
            (&plain, ["updater"].into(), true),
        ] {
            let gates = part_gates(
                Some(uses),
                &keep,
                RustCodeUse::default(),
                PackageTarget::Macos,
            );
            assert_eq!(gates.contains(&updater), linked, "{gates:?}");
        }

        assert_eq!(
            extra_gates(&["speech".into(), "location".into(), "speech".into()]),
            Some(vec![
                "nsh_part_extra_speech".into(),
                "nsh_part_extra_location".into(),
            ])
        );
        assert_eq!(extra_gates(&["unknown".into()]), None);
    }
}
