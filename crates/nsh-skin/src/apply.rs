//! Applying a part to the elements of an app's styled component.

use nsh_core::{
    PropertyValue, StyleDecl, StyleKey, StyleValue,
    element::{
        Accessible, Element, ImageSrc, Interactive, ParentElement, Style, StyleRefinement, Styled,
        View, image, shader, view,
    },
};

use crate::load::{Layer, LayerContent, Part, PartState};

/// Which of a part's layers ([`Part::layers`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LayerSlot {
    /// Under the part's content (`underlay`): add them before its children.
    Underlay,
    /// Over its content (`overlay`): add them after its children.
    Overlay,
}

/// The core's style of declarations parsed when the skin loaded.
fn style_of(decls: &[(StyleKey, PropertyValue)]) -> Style {
    Style::from_decls(decls.iter().map(|(k, v)| StyleDecl::Set(*k, v.clone())))
}

/// `s` with the declarations after what it sets.
fn refine(s: StyleRefinement, decls: &[(StyleKey, PropertyValue)]) -> StyleRefinement {
    decls.iter().fold(s, |s, (k, v)| s.with(*k, v.clone()))
}

/// A declaration of a valid value, made here (the layers' fill defaults).
fn decl(key: StyleKey, value: StyleValue<'_>) -> (StyleKey, PropertyValue) {
    let value = key.parse_value(value).expect("a valid default");
    (key, value)
}

/// A layer's own: absolutely placed over the whole part, taking no touches.
fn fill_defaults() -> [(StyleKey, PropertyValue); 6] {
    [
        decl(StyleKey::Position, StyleValue::Str("absolute")),
        decl(StyleKey::Top, StyleValue::Number(0.0)),
        decl(StyleKey::Right, StyleValue::Number(0.0)),
        decl(StyleKey::Bottom, StyleValue::Number(0.0)),
        decl(StyleKey::Left, StyleValue::Number(0.0)),
        decl(StyleKey::PointerEvents, StyleValue::Str("none")),
    ]
}

impl Part {
    /// `el` drawn as this part: its style, over `el`'s own, and its
    /// states' styles, which the core applies natively as the states
    /// change. The app's component calls it on its root (and adds
    /// [`Part::layers`] around its children).
    pub fn apply<E: Interactive>(&self, el: E) -> E {
        let mut el = if self.style.is_empty() {
            el
        } else {
            el.inline_style(style_of(&self.style))
        };
        for (state, decls) in &self.states {
            el = match state {
                PartState::Hover => el.hover(|s| refine(s, decls)),
                PartState::Active => el.active(|s| refine(s, decls)),
                PartState::Focus => el.focus(|s| refine(s, decls)),
                PartState::FocusVisible => el.focus_visible(|s| refine(s, decls)),
                PartState::Disabled => el.disabled_style(|s| refine(s, decls)),
                PartState::Selected => el.selected_style(style_of(decls)),
                PartState::Checked => el.checked_style(style_of(decls)),
                PartState::Expanded => el.expanded_style(style_of(decls)),
                PartState::Pressed => el.pressed_style(style_of(decls)),
            };
        }
        el
    }

    /// Its layers in `slot`, as views to add to the part's root, bottom
    /// first: each fills the part (unless its style places it), takes no
    /// touches and is hidden from accessibility. A part with a layer under
    /// its content usually leaves its own background to the layer.
    pub fn layers(&self, slot: LayerSlot) -> Vec<View> {
        let layers = match slot {
            LayerSlot::Underlay => &self.underlay,
            LayerSlot::Overlay => &self.overlay,
        };
        layers.iter().map(layer_view).collect()
    }

    /// [`Part::layers`] under its content.
    pub fn underlay(&self) -> Vec<View> {
        self.layers(LayerSlot::Underlay)
    }

    /// [`Part::layers`] over its content.
    pub fn overlay(&self) -> Vec<View> {
        self.layers(LayerSlot::Overlay)
    }
}

fn layer_view(layer: &Layer) -> View {
    let mut decls = fill_defaults().to_vec();
    decls.extend(layer.style.iter().cloned());
    let root = view()
        .inline_style(style_of(&decls))
        .accessible(false)
        .accessibility_elements_hidden(true);
    // The content fills the layer.
    let fill = || style_of(&fill_defaults());
    match &layer.content {
        LayerContent::Plain => root,
        LayerContent::Image { image: img, slice } => {
            let mut src = ImageSrc::from(img.uri.clone());
            if let Some(size) = img.size {
                src = src.size(size);
            }
            let mut el = image(src)
                .inline_style(fill())
                .image_rendering(img.rendering);
            if let Some(insets) = slice {
                el = el.slice(*insets);
            }
            root.child(el)
        }
        LayerContent::Shader {
            shader: program,
            uniforms,
        } => {
            let el = uniforms.iter().fold(
                shader().source(program.clone()).inline_style(fill()),
                |el, (name, value)| el.uniform(name, value.clone()),
            );
            root.child(el)
        }
    }
}
