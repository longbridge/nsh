//! The web text engine (`src/text.rs`) off WebAssembly, with the browser's
//! measurements stubbed (every character of a font equally wide), so its
//! line breaking, layout and their costs can be checked on the host.

// In a module of the source directory, so `text.rs`'s own modules
// (`src/text/*.rs`) are found where the crate finds them.
#[path = "../../src"]
#[allow(dead_code, unused_imports)]
mod src {
    pub(crate) mod text;
}
use src::text;

/// What `canvas_width` and `canvas_extent` in `src/text.rs` ask for.
mod canvas {
    pub(crate) fn font(font: &nsh_core::canvas::CanvasFont) -> String {
        let family = font.family.as_deref().unwrap_or("sans-serif");
        format!("{}px {family}", font.size.0)
    }
}

/// What `src/text.rs` asks the browser (`src/ffi.rs`), answered by rule.
mod ffi {
    pub(crate) fn measure_text(font: &str, text: &str) -> f32 {
        // Fonts differ in width, so a style's change shows.
        text.chars().count() as f32 * (8.0 + (font.len() % 3) as f32)
    }
    pub(crate) fn measure_numeric_text(
        font: &str,
        _numeric: &str,
        _features: &str,
        text: &str,
    ) -> f32 {
        measure_text(font, text)
            + if _features == "normal" {
                0.0
            } else {
                text.chars().count() as f32 * 3.0
            }
    }
    pub(crate) fn font_metrics(font: &str) -> (f32, f32) {
        // A face the browser has no metrics for yet answers zeros.
        if font.contains("unloaded") {
            (0.0, 0.0)
        } else {
            (12.0, 4.0)
        }
    }
    pub(crate) fn font_x_height(_font: &str) -> f32 {
        8.0
    }
    thread_local! {
        /// The `FontFace`s added: family and weight range.
        pub(crate) static REGISTERED: std::cell::RefCell<Vec<(String, u16, u16)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    pub(crate) fn register_font(family: &str, _: &[u8], weight: u16, max_weight: u16, _: bool) {
        REGISTERED.with(|r| r.borrow_mut().push((family.to_owned(), weight, max_weight)));
    }
    pub(crate) fn text_cluster_boxes(
        font: &str,
        _: &str,
        _: &str,
        _: f32,
        text: &str,
        rtl: bool,
        ranges: &[[u32; 2]],
        out: &mut [[f32; 2]],
    ) {
        let width = 8.0 + (font.len() % 3) as f32;
        let full = text.chars().count() as f32 * width;
        for (r, o) in ranges.iter().zip(out) {
            let left = r[0] as f32 * width;
            let right = r[1] as f32 * width;
            *o = if rtl {
                [full - right, full - left]
            } else {
                [left, right]
            };
        }
    }
}

mod bidi;
mod canvas_font;
mod clamp;
mod edits;
mod line_box;
mod register_font;
mod style_runs;
mod trailing_spaces;
