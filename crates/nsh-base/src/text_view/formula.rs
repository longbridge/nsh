//! What a `TextView` asks of the formula typesetter ([`super::math`]).
//!
//! The native runtimes call it directly, or through a gate a link kit can
//! leave out (`crate::gates`). The web runtime keeps it and the
//! KaTeX fonts out of what every page downloads: its code is a side module
//! with a gate of its own, and the first formula asks the page for both
//! (`nsh_core::runtime_data`, name `math`). Until they arrive the formula
//! shows as its TeX, and the rows that have one are made again after.

use nsh_core::prelude::*;

/// What [`ready`] tells a view when formulas load later: none where they
/// are linked in, so a view pays nothing for it.
pub(super) fn loaded() -> Option<Signal<bool>> {
    cfg!(all(feature = "math", target_arch = "wasm32")).then(|| signal(false))
}

/// Whether formulas can be typeset now. Where they load later, a call that
/// finds them missing starts loading and sets `loaded` when that is over
/// (reading it here makes the caller's row again then).
#[cfg(all(feature = "math", target_arch = "wasm32"))]
pub(super) fn ready(loaded: Option<Signal<bool>>) -> bool {
    use std::sync::Arc;

    if ENGINE.get().is_some() && FONTS.get().is_some() {
        return true;
    }
    let Some(loaded) = loaded else {
        return false;
    };
    loaded.get();
    spawn(async move {
        // The page runs the gate before it hands over the fonts.
        if let Some(fonts) = nsh_core::runtime_data::load("math").await {
            let _ = FONTS.set(Arc::clone(&fonts));
        }
        loaded.set(true);
    });
    false
}

#[cfg(not(all(feature = "math", target_arch = "wasm32")))]
pub(super) fn ready(_loaded: Option<Signal<bool>>) -> bool {
    true
}

/// The typesetter ([`super::math`]) where a gate puts it in reach.
#[cfg(all(feature = "math", any(target_arch = "wasm32", feature = "link-gates")))]
struct Engine {
    formula: fn(&str, bool) -> Option<AnyElement>,
    can_typeset: fn(&str, bool) -> bool,
    cached_can_typeset: fn(&str, bool) -> Option<bool>,
}

#[cfg(all(feature = "math", any(target_arch = "wasm32", feature = "link-gates")))]
static ENGINE: std::sync::OnceLock<Engine> = std::sync::OnceLock::new();

#[cfg(all(feature = "math", target_arch = "wasm32"))]
static FONTS: std::sync::OnceLock<std::sync::Arc<[u8]>> = std::sync::OnceLock::new();

/// The gate's work ([`super::install_math`]).
#[cfg(all(feature = "math", any(target_arch = "wasm32", feature = "link-gates")))]
pub fn install() {
    // `black_box`: the optimizer would call the only functions ever stored
    // here directly, and the linker could not drop them.
    let _ = ENGINE.set(std::hint::black_box(Engine {
        formula: super::math::formula,
        can_typeset: super::math::can_typeset,
        cached_can_typeset: super::math::cached_can_typeset,
    }));
}

/// The typesetter once it can typeset: on the web, with the page's fonts.
#[cfg(all(feature = "math", any(target_arch = "wasm32", feature = "link-gates")))]
fn engine() -> Option<&'static Engine> {
    #[cfg(target_arch = "wasm32")]
    FONTS.get()?;
    ENGINE.get()
}

/// The KaTeX fonts' pack the page handed over.
#[cfg(all(feature = "math", target_arch = "wasm32"))]
pub(super) fn fonts() -> &'static [u8] {
    FONTS.get().map_or(&[], |fonts| &fonts[..])
}

/// Cached result of [`can_typeset`] without invoking RaTeX on a miss.
pub(super) fn cached_can_typeset(tex: &str, display: bool) -> Option<bool> {
    #[cfg(all(feature = "math", any(target_arch = "wasm32", feature = "link-gates")))]
    return (engine()?.cached_can_typeset)(tex, display);
    #[cfg(all(
        feature = "math",
        not(any(target_arch = "wasm32", feature = "link-gates"))
    ))]
    return super::math::cached_can_typeset(tex, display);
    #[cfg(not(feature = "math"))]
    {
        let _ = (tex, display);
        None
    }
}

/// Whether `tex` can be typeset by the built-in formula engine right now.
/// Returns `None` when the `math` feature is off or not yet loaded on web.
pub(super) fn can_typeset(tex: &str, display: bool) -> Option<bool> {
    #[cfg(all(feature = "math", any(target_arch = "wasm32", feature = "link-gates")))]
    return engine().map(|engine| (engine.can_typeset)(tex, display));
    #[cfg(all(
        feature = "math",
        not(any(target_arch = "wasm32", feature = "link-gates"))
    ))]
    return Some(super::math::can_typeset(tex, display));
    #[cfg(not(feature = "math"))]
    {
        let _ = (tex, display);
        None
    }
}

/// `tex` typeset at the surrounding text's font size; `None` for TeX that
/// cannot be read or while the typesetter is not there.
pub(super) fn formula(tex: &str, display: bool) -> Option<AnyElement> {
    #[cfg(all(feature = "math", any(target_arch = "wasm32", feature = "link-gates")))]
    {
        let Some(engine) = ENGINE.get() else {
            warn_no_math();
            return None;
        };
        return (engine.formula)(tex, display);
    }
    #[cfg(all(
        feature = "math",
        not(any(target_arch = "wasm32", feature = "link-gates"))
    ))]
    return super::math::formula(tex, display);
    #[cfg(not(feature = "math"))]
    {
        let _ = (tex, display);
        warn_no_math();
        None
    }
}

/// Logs once that formulas are not typeset because the feature `math` is off.
#[cfg(any(not(feature = "math"), target_arch = "wasm32", feature = "link-gates"))]
fn warn_no_math() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        log::warn!(
            "formulas show as TeX: `features` in nsh.json leaves `math` out, or nsh-base was built without it"
        )
    });
}
