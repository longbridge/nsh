# Skins (`nsh-skin`)

A skin is a named look an app swaps at runtime, as data: a directory (or a verified `.nshpkg`'s assets) holding
`skin.json` and the PNG/JPEG/WebP/GIF/SVG images, WGSL shaders and WAV/MP3/OGG/M4A sounds it names. It carries no
code. `crates/nsh-skin` loads one into a `Skin` and applies its parts to the elements of an app's styled components.

## Scope

- **Library, not core.** `nsh-core` gained rendering capabilities only (`nsh.pointer`, `imageRendering`, `Image`
  `slice`, `StyleRefinement::with`); `nsh-core` and `nsh-base` stay unstyled. A skin configures the app's styled layer:
  a component opts in by asking for its part (`skin.part("button")`) and applying it. There is no role registry, no
  selector cascade and no restyling of components the app did not wrap (that would be a core decision of its own).
- **Data-only.** Values, images, shaders and sounds; never JS, never URLs to fetch, never paths outside the skin.
- **Rust resolves everything once**, when the skin loads: hover, press, focus and the other states then ride the core's
  native state styles (no JS, no re-resolution per state change).

## `skin.json`

```json
{
  "format": 1,
  "id": "graphite",
  "name": "Graphite",
  "tokens": { "accent": "#f5c518" },
  "images": { "keys": { "src": "keys.png", "size": [24, 24], "rendering": "pixelated" } },
  "shaders": { "chrome": { "src": "chrome.wgsl" } },
  "sounds": { "tick": { "src": "tick.wav", "volume": 0.4 } },
  "parts": {
    "button": {
      "style": { "borderRadius": 6, "backgroundColor": "transparent" },
      "states": { "active": { "opacity": 0.85 }, "checked": { "color": "$accent" } },
      "underlay": [
        { "image": "keys", "slice": [8, 8] },
        { "shader": "chrome", "uniforms": { "tint": "$accent" } }
      ],
      "overlay": [ { "style": { "top": 3, "bottom": null, "height": 1, "backgroundColor": "#ffffff22" } } ],
      "cues": [ { "on": "press", "sound": "tick", "haptic": "light" } ]
    }
  }
}
```

- Every object refuses fields it does not know (serde `deny_unknown_fields`); `format` must be `1`.
- Names (`id`, tokens, images, shaders, sounds) are `[a-z0-9][a-zA-Z0-9._-]*`, at most 64 bytes; a part's name is such
  names joined by dots (`tabs.tab`).
- **Styles** are React Native style objects (the TSX `style` keys), each property parsed by `StyleKey::parse` and
  `StyleKey::parse_value`: an unknown property or an invalid value is an error at its JSON path
  (`parts.button.style.colour`), never reinterpreted. A value `"$name"` is token `name`'s CSS value.
- **States**: `hover`, `active`, `focus`, `focusVisible`, `disabled` (applied through `Interactive::hover` and
  friends with `StyleRefinement::with`) and `selected`, `checked`, `expanded`, `pressed` (`*_style(Style)`).
- **Layers** (`underlay` under the content, `overlay` over it, at most 8 each): absolutely placed views filling the
  part unless their style places them, `pointerEvents: "none"`, hidden from accessibility. One draws its style alone,
  an image (whole, or nine slices with `slice`, crisp with the image's `rendering`), or a shader with uniforms
  (numbers, colors, lists; checked against the program with `ShaderLayer::new`, a mismatch is an error). A shader that
  reads `nsh.pointer` follows the pointer natively.
- **Cues**: `on` is `press`, `hover`, `focus`, `checked`, `unchecked`, `selected`, `expanded` or `collapsed`; each
  plays a sound of the skin and/or a haptic (`selection`, `light`, `medium`, `heavy`, `success`, `warning`, `error`).
  The app plays them (`Part::cues_for`): the skin names what, not how.

## Loading and limits

`Skin::load(&impl SkinFiles)` reads `skin.json` and everything it names through a `SkinFiles`:

| Source | Images and sounds load from |
|---|---|
| `DirFiles::new(root, uri_base)` | `uri_base` + path (`asset:/skins/graphite/`, `file:///…/`) |
| `MemoryFiles` | `data:` URIs of the bytes |
| `PackageFiles::new(&VerifiedPackage, prefix)` (feature `package`) | `data:` URIs of the package's verified bytes |

A path must be relative, `/`-separated, without `.`/`..`/empty segments, `\`, `:` or NUL (`.nshpkg`'s own rule: no
schemes, drives or streams), and `DirFiles` reads a file only where its real path (symbolic links resolved) stays under
the skin's; its extension must be of its kind. Limits: `skin.json` 1 MiB (`MAX_SKIN_BYTES`), an image
4 MiB (`MAX_IMAGE_BYTES`), a shader `shader::MAX_SOURCE_BYTES`, a sound `audio::MAX_SOUND_BYTES`, all files 32 MiB
(`MAX_FILE_BYTES`), 512 parts (`MAX_PARTS`). Shaders compile with `Shader::compile` (naga validation; feature `shader`,
on by default): a bad one is an error naming its file, line and column. A skin downloaded at run time comes in a signed
`.nshpkg` verified by `TrustStore::verify` (docs/dev/signed-packages.md), so its bytes are the signer's.

## Applying a part

```rust
let part = skin.part("button").expect("the skin styles buttons");
part.apply(view().on_press(..))           // style + state styles, over the element's own
    .children(part.underlay())            // layers under the content
    .child(text(label))
    .children(part.overlay())             // layers over it
```

A swap is a new `Skin` value in the app's signal (`Skin` is an `Arc`, compared by identity): components reading it apply
their part again, their state untouched. `screen_transition()` keyed by `skin.id()` crosses the swap through a shader;
under Reduce Motion an app cuts instead.

## Not yet

- A TS face (`nsh/skin`) generated from these types; skins are Rust-side for now.
- Bitmap fonts, sprite frames selected by a numeric state, and spring motion per part (the report's `Sprite`/`motion`).
- Fallback styles chosen by capability (no GPU, Reduce Transparency): an app checks `shadersAvailable()` itself.
