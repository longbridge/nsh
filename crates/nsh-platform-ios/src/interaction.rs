//! What class styles animate and how the pointer looks: transitions of
//! style changes, built-in keyframe animations (`animate-spin`, ...),
//! blend modes and pointer styles.
//!
//! A text's color is not a layer property but the color its lines are
//! drawn in: its transition ([`TextColors`]) draws the laid-out lines
//! again in the in-between color on every frame of a display link that
//! runs only while one moves, as an animated `color` does.

use std::cell::Cell;

use nsh_core::{
    AttributedText, BlendMode, Cursor, KeyframeAnimation, Keyframes, Transition, TransitionProps,
    ViewStyle, element::Spring, transition,
};
use nsh_platform_apple::animated_path;
use objc2::{
    MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained, runtime::AnyObject, sel,
};
use objc2_core_foundation::{CFRetained, CGFloat};
use objc2_core_graphics::CGPath;
use objc2_foundation::{NSArray, NSNumber, NSString, ns_string};
use objc2_quartz_core::{
    CABasicAnimation, CACurrentMediaTime, CAKeyframeAnimation, CALayer, CAMediaTiming,
    CAMediaTimingFunction, CASpringAnimation, CATransaction, kCAFillModeBackwards,
};
use objc2_ui_kit::{
    UIAxis, UIPointerEffect, UIPointerShape, UIPointerStyle, UITargetedPreview, UIView,
};

use crate::{animation::Link, target::EventTarget, text_view::TextView};

/// An `NSArray` of numbers, as the untyped arrays keyframe values are.
fn numbers(values: &[f64]) -> Retained<NSArray> {
    let numbers: Vec<Retained<AnyObject>> = values
        .iter()
        .map(|&v| Retained::into_super(Retained::into_super(NSNumber::new_f64(v))).into())
        .collect();
    NSArray::from_retained_slice(&numbers)
}

/// Key of the running keyframe animation.
const KEYFRAMES: &str = "nshKeyframes";

/// Core Animation takes the control points as they are: a `y` outside 0..1
/// overshoots, as CSS's does.
fn timing(c: [f32; 4]) -> Retained<CAMediaTimingFunction> {
    CAMediaTimingFunction::functionWithControlPoints(c[0], c[1], c[2], c[3])
}

thread_local! {
    /// The spring of the transition [`transition`] runs, while it restyles:
    /// what [`animate_geometry`] moves its paths with.
    static SPRING: Cell<Option<Spring>> = const { Cell::new(None) };
    /// The property groups of the transition [`transition`] runs, while it
    /// restyles ([`transitions`]).
    static PROPS: Cell<TransitionProps> = const { Cell::new(TransitionProps(0)) };
    /// The seconds before the transition [`transition`] runs starts, while it
    /// restyles ([`animate_in`]).
    static DELAY: Cell<f64> = const { Cell::new(0.0) };
}

/// Whether the transition restyling the view now animates `group`
/// (`TransitionProps`' bits): for geometry only some groups move (a clip
/// path transitions only when named).
pub(crate) fn transitions(group: u8) -> bool {
    PROPS.get().has(group)
}

/// A transaction's implicit animations (the view's sublayers) take a curve,
/// not a spring: a fast start easing out over the spring's settling time,
/// without its overshoot.
const SPRING_CURVE: [f32; 4] = [0.2, 0.9, 0.3, 1.0];

/// Layer properties a transition animates, each with its group.
fn keys(props: TransitionProps) -> impl Iterator<Item = (u8, &'static NSString)> {
    let keys = [
        (TransitionProps::COLORS, ns_string!("backgroundColor")),
        (TransitionProps::COLORS, ns_string!("borderColor")),
        (TransitionProps::OPACITY, ns_string!("opacity")),
        (TransitionProps::TRANSFORM, ns_string!("transform")),
        (TransitionProps::SHADOW, ns_string!("shadowOpacity")),
        (TransitionProps::SHADOW, ns_string!("shadowRadius")),
        (TransitionProps::SHADOW, ns_string!("shadowOffset")),
        (TransitionProps::SHAPE, ns_string!("cornerRadius")),
        (TransitionProps::SHAPE, ns_string!("borderWidth")),
    ];
    keys.into_iter().filter(move |&(group, _)| props.has(group))
}

/// `layer`'s value for `key` (key-value coding).
pub(crate) fn value(layer: &CALayer, key: &NSString) -> Option<Retained<AnyObject>> {
    // SAFETY: key-value coding of animatable CALayer properties.
    unsafe { msg_send![layer, valueForKey: key] }
}

/// `from` and `to`, two values of a property, for an animation between them.
/// Two outlines of boxes get the same segments, which Core Animation needs to
/// move one to the other.
pub(crate) fn between(
    from: Retained<AnyObject>,
    to: Retained<AnyObject>,
) -> (Retained<AnyObject>, Retained<AnyObject>) {
    let path = |value| crate::spring::foundation(value).downcast_ref::<CGPath>();
    let paths = path(&from).zip(path(&to));
    let Some((a, b)) = paths.and_then(|(a, b)| animated_path::matched(a, b)) else {
        return (from, to);
    };
    let object = |path: CFRetained<CGPath>| {
        // SAFETY: a path is an Objective-C object, and its reference moves.
        unsafe { Retained::from_raw(CFRetained::into_raw(path).as_ptr().cast()) }.expect("a path")
    };
    (object(a), object(b))
}

/// A press and its release can arrive before the first frame. Even if
/// the layer already shows the new value, an earlier transition may still
/// be headed elsewhere.
fn needs_change(layer: &CALayer, key: &NSString, from: &AnyObject, to: &AnyObject) -> bool {
    if !is_equal(from, to) {
        return true;
    }
    if is_headed_elsewhere(layer, key, to) {
        layer.removeAnimationForKey(key);
    }
    false
}

/// Whether an animation of `layer`'s `key` ends at another value than `to`.
/// Additive animations have relative destinations.
pub(crate) fn is_headed_elsewhere(layer: &CALayer, key: &NSString, to: &AnyObject) -> bool {
    // SAFETY: only reads the animation installed for this property.
    let end = unsafe { layer.animationForKey(key) }
        .and_then(|a| a.downcast::<CABasicAnimation>().ok())
        .filter(|a| !a.isAdditive())
        .and_then(|a| a.toValue());
    end.is_some_and(|end| !is_equal(&end, to))
}

fn is_equal(a: &AnyObject, b: &AnyObject) -> bool {
    // SAFETY: NSObject's equality test on values of the same property.
    unsafe { msg_send![a, isEqual: b] }
}

/// One property's change as an animation from `from` to `to`.
fn change(
    key: &NSString,
    from: &AnyObject,
    to: &AnyObject,
    duration: f64,
    timing: Option<&CAMediaTimingFunction>,
) -> Retained<CABasicAnimation> {
    let a = CABasicAnimation::animationWithKeyPath(Some(key));
    // SAFETY: values read from the property this animation drives.
    unsafe {
        a.setFromValue(Some(from));
        a.setToValue(Some(to));
    }
    a.setDuration(duration);
    a.setTimingFunction(timing);
    a
}

/// One property's change on `spring`'s physics, starting at `velocity`
/// ([`crate::spring::carried`]), lasting until it settles from rest as the
/// core's transitions do.
fn spring_change(
    key: &NSString,
    from: &AnyObject,
    to: &AnyObject,
    spring: Spring,
    velocity: f64,
) -> Retained<CABasicAnimation> {
    let a = CASpringAnimation::animationWithKeyPath(Some(key));
    // SAFETY: values read from the property this animation drives.
    unsafe {
        a.setFromValue(Some(from));
        a.setToValue(Some(to));
    }
    a.setMass(spring.mass as CGFloat);
    a.setStiffness(spring.stiffness as CGFloat);
    a.setDamping(spring.damping as CGFloat);
    a.setInitialVelocity(velocity);
    a.setDuration(spring.settle_ms() as f64 / 1000.0);
    Retained::into_super(a)
}

/// Runs `apply`, which sets geometry `layer` draws itself with, so that it
/// animates along the current transaction: paths (a box shadow's
/// `shadowPath`, a mask's `path`) and the corners of UIKit's own layers have
/// no implicit action, so they would otherwise jump while the radius next to
/// them transitions.
pub(crate) fn animate_geometry(layer: &CALayer, key: &NSString, apply: impl FnOnce()) {
    animate_after(0.0, layer, key, apply);
}

/// [`animate_geometry`] once `delay` seconds have passed.
fn animate_after(delay: f64, layer: &CALayer, key: &NSString, apply: impl FnOnce()) {
    if CATransaction::disableActions() {
        apply();
        return;
    }
    // From what is on screen now, mid-animation included.
    let from = crate::decor::shown(layer, key);
    apply();
    let (Some(from), Some(to)) = (from, value(layer, key)) else {
        return;
    };
    if !needs_change(layer, key, &from, &to) {
        return;
    }
    let (from, to) = between(from, to);
    let animation = match SPRING.get() {
        Some(spring) => {
            // After a delay the value has stood still.
            let velocity = if delay > 0.0 {
                0.0
            } else {
                crate::spring::carried(layer, key, &from, &to)
            };
            spring_change(key, &from, &to, spring, velocity)
        }
        None => change(
            key,
            &from,
            &to,
            CATransaction::animationDuration(),
            CATransaction::animationTimingFunction().as_deref(),
        ),
    };
    delayed(&animation, delay);
    layer.addAnimation_forKey(&animation, Some(key));
}

/// Lets `animation` begin in `delay` seconds, if any, and show its first
/// value until then.
fn delayed(animation: &CABasicAnimation, delay: f64) {
    if delay > 0.0 {
        animation.setBeginTime(CACurrentMediaTime() + delay);
        // SAFETY: an immutable Core Animation constant.
        animation.setFillMode(unsafe { kCAFillModeBackwards });
    }
}

/// [`animate_geometry`] where the transition restyling the view now animates
/// `group` ([`transitions`]), after its delay; else `apply` holds at once.
/// Costs next to nothing where the layer `is_set` to the value already, as
/// most are in most transitions.
pub(crate) fn animate_in(
    group: u8,
    layer: &CALayer,
    key: &NSString,
    is_set: bool,
    apply: impl FnOnce(),
) {
    // One under way may be headed elsewhere.
    // SAFETY: a plain getter.
    if is_set && unsafe { layer.animationForKey(key) }.is_none() {
        return;
    }
    let apply = || crate::decor::quiet(apply);
    if transitions(group) {
        animate_after(DELAY.get(), layer, key, apply);
    } else {
        apply();
    }
}

/// Leaves `group` out of what the transition restyling the view now animates
/// on the view's own layer: other layers draw it, and move by themselves.
pub(crate) fn leave_out(group: u8) {
    PROPS.set(TransitionProps(PROPS.get().0 & !group));
}

/// Runs `apply` (which restyles the view) so that the changes animate
/// along `t`: the view's own layer through explicit animations from its
/// current (presented) values, its sublayers through implicit ones.
/// `apply` gets what the view's own layer shows until now.
pub(crate) fn transition(view: &UIView, t: &Transition, apply: impl FnOnce(&CALayer)) {
    let layer = view.layer();
    // From what is on screen now, mid-animation included.
    // SAFETY: a plain getter; the presentation copy is only read.
    let from_layer = unsafe { layer.presentationLayer() }.unwrap_or_else(|| layer.clone());
    let keys = keys(t.properties).map(|(group, key)| (group, key, value(&from_layer, key)));
    let before: Vec<_> = keys.collect();
    let duration = t.run_ms() as f64 / 1000.0;
    let spring = t.spring;
    let curve = if spring.is_some() {
        SPRING_CURVE
    } else {
        t.easing
    };
    let curve = timing(curve);
    CATransaction::begin();
    CATransaction::setAnimationDuration(duration);
    CATransaction::setAnimationTimingFunction(Some(&curve));
    SPRING.set(spring);
    PROPS.set(t.properties);
    let delay = t.delay as f64 / 1000.0;
    DELAY.set(delay);
    apply(&from_layer);
    let left = PROPS.replace(TransitionProps(0));
    SPRING.set(None);
    DELAY.set(0.0);
    CATransaction::commit();
    for (group, key, from) in before {
        if !left.has(group) {
            layer.removeAnimationForKey(key);
            continue;
        }
        let (Some(from), Some(to)) = (from, value(&layer, key)) else {
            continue;
        };
        if !needs_change(&layer, key, &from, &to) {
            continue;
        }
        let a = match spring {
            Some(spring) => {
                // After a delay the value has stood still.
                let velocity = if delay > 0.0 {
                    0.0
                } else {
                    crate::spring::carried(&layer, key, &from, &to)
                };
                spring_change(key, &from, &to, spring, velocity)
            }
            None => change(key, &from, &to, duration, Some(&curve)),
        };
        delayed(&a, delay);
        layer.addAnimation_forKey(&a, Some(key));
    }
}

#[derive(PartialEq, Eq)]
pub(crate) enum CoverageAnimation {
    Finite,
    Persistent,
}

/// Animations that can expose the backdrop even though the model layer fills it.
pub(crate) fn coverage_animation(layer: &CALayer) -> Option<CoverageAnimation> {
    let mut finite = None;
    for key in [ns_string!("opacity"), ns_string!("transform")] {
        // SAFETY: both are keys used for layer animations.
        if let Some(animation) = unsafe { layer.animationForKey(key) } {
            let (speed, repeat_count, repeat_duration) = (
                animation.speed(),
                animation.repeatCount(),
                animation.repeatDuration(),
            );
            // UIKit uses FLT_MAX for UIViewAnimationOptionRepeat.
            if !animation.isRemovedOnCompletion()
                || speed <= 0.0
                || !speed.is_finite()
                || !repeat_count.is_finite()
                || repeat_count == f32::MAX
                || !repeat_duration.is_finite()
                || repeat_duration == f64::MAX
                || !animation.duration().is_finite()
            {
                return Some(CoverageAnimation::Persistent);
            }
            finite = Some(CoverageAnimation::Finite);
        }
    }
    finite
}

/// The texts whose color transitions (`transition-colors`), stepped on a
/// display link that runs only while one does.
pub(crate) struct TextColors {
    link: Link,
    texts: Vec<Retained<TextView>>,
}

impl TextColors {
    pub(crate) fn new(target: &EventTarget) -> Self {
        // SAFETY: `textColorFrame:` is implemented by `EventTarget`.
        let link = unsafe { Link::new(target, sel!(textColorFrame:)) };
        Self {
            link,
            texts: Vec::new(),
        }
    }

    /// `view`'s text changed from `old` to `text`, its style being
    /// `style`: its color transitions as `transition::recolor` says, drawn
    /// over the new lines rather than laid out on every frame. As style
    /// transitions, only on a view on screen.
    pub(crate) fn text_changed(
        &mut self,
        view: &TextView,
        old: &AttributedText,
        text: &AttributedText,
        style: &ViewStyle,
        previews: Option<&crate::system_context_menu::ActivePreviews>,
    ) {
        let recolor = if style.transition.is_some()
            && view.window().is_some()
            && !previews.is_some_and(|previews| previews.contains_view(view))
        {
            let reduce_motion = objc2_ui_kit::UIAccessibilityIsReduceMotionEnabled();
            transition::recolor(old, text, style, reduce_motion)
        } else {
            transition::Recolor::default()
        };
        if view.recolor(recolor) && !self.texts.iter().any(|t| std::ptr::eq(&**t, view)) {
            self.texts.push(view.retain());
            self.link.set_running(true);
        }
    }

    /// A tick of the display link: the next color of every text that
    /// transitions; the link pauses once none does.
    pub(crate) fn frame(&mut self) {
        let now = self.link.target_timestamp() * 1000.0;
        let previews = crate::system_context_menu::active_previews();
        self.texts.retain(|t| {
            let running = t.step_color(now);
            if !running && let Some(previews) = previews.as_ref() {
                previews.mark_view_dirty(t);
            }
            running
        });
        if let Some(previews) = previews.as_ref() {
            previews.flush();
        }
        if self.texts.is_empty() {
            self.link.set_running(false);
        }
    }

    /// Its link rests while the scene is in the background
    /// ([`Link::suspend`]).
    pub(crate) fn suspend(&self, suspended: bool) {
        self.link.suspend(suspended);
    }
}

/// Starts (or stops) a built-in keyframe animation on `layer`.
pub(crate) fn keyframes(layer: &CALayer, animation: Option<&KeyframeAnimation>, height: f64) {
    let key = NSString::from_str(KEYFRAMES);
    layer.removeAnimationForKey(&key);
    let Some(a) = animation else { return };
    let repeat = a.iterations.map_or(f32::INFINITY, |n| n as f32);
    let num = |v: f64| NSNumber::new_f64(v);
    let animation: Retained<objc2_quartz_core::CAAnimation> = match a.keyframes {
        Keyframes::Spin => {
            let b =
                CABasicAnimation::animationWithKeyPath(Some(ns_string!("transform.rotation.z")));
            // SAFETY: numbers for a numeric key path.
            unsafe {
                b.setFromValue(Some(&num(0.0)));
                b.setToValue(Some(&num(std::f64::consts::TAU)));
            }
            b.setAdditive(true);
            b.setTimingFunction(Some(&timing(a.easing)));
            Retained::into_super(Retained::into_super(b))
        }
        Keyframes::Ping => {
            // Scale to 2× and fade out over three quarters, then hold.
            let scale =
                CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("transform.scale")));
            let fade = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
            let times = NSArray::from_retained_slice(&[num(0.0), num(0.75), num(1.0)]);
            // SAFETY: arrays of numbers for numeric key paths.
            unsafe {
                scale.setValues(Some(&numbers(&[1.0, 2.0, 2.0])));
                fade.setValues(Some(&numbers(&[1.0, 0.0, 0.0])));
            }
            scale.setKeyTimes(Some(&times));
            fade.setKeyTimes(Some(&times));
            let group = objc2_quartz_core::CAAnimationGroup::new();
            let animations: [Retained<objc2_quartz_core::CAAnimation>; 2] = [
                Retained::into_super(Retained::into_super(scale)),
                Retained::into_super(Retained::into_super(fade)),
            ];
            group.setAnimations(Some(&NSArray::from_retained_slice(&animations)));
            group.setTimingFunction(Some(&timing(a.easing)));
            Retained::into_super(group)
        }
        Keyframes::Pulse => {
            let fade = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
            // SAFETY: an array of numbers for a numeric key path.
            unsafe { fade.setValues(Some(&numbers(&[1.0, 0.5, 1.0]))) };
            fade.setKeyTimes(Some(&NSArray::from_retained_slice(&[
                num(0.0),
                num(0.5),
                num(1.0),
            ])));
            fade.setTimingFunctions(Some(&NSArray::from_retained_slice(&[
                timing(a.easing),
                timing(a.easing),
            ])));
            Retained::into_super(Retained::into_super(fade))
        }
        Keyframes::Bounce => {
            // Up by a quarter of the height and back, easing in to the top
            // and out to the ground (Tailwind's keyframes).
            let up = -0.25 * height;
            let jump = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!(
                "transform.translation.y"
            )));
            // SAFETY: an array of numbers for a numeric key path.
            unsafe { jump.setValues(Some(&numbers(&[up, 0.0, up]))) };
            jump.setKeyTimes(Some(&NSArray::from_retained_slice(&[
                num(0.0),
                num(0.5),
                num(1.0),
            ])));
            jump.setTimingFunctions(Some(&NSArray::from_retained_slice(&[
                timing([0.0, 0.0, 0.2, 1.0]),
                timing([0.8, 0.0, 1.0, 1.0]),
            ])));
            jump.setAdditive(true);
            Retained::into_super(Retained::into_super(jump))
        }
    };
    animation.setDuration(a.duration as f64 / 1000.0);
    animation.setRepeatCount(repeat);
    if a.delay > 0.0 {
        // SAFETY: a plain clock read.
        animation.setBeginTime(objc2_quartz_core::CACurrentMediaTime() + a.delay as f64 / 1000.0);
    }
    if let Some(hz) = a.frame_rate.filter(|hz| hz.is_finite() && *hz > 0.0) {
        animation.setPreferredFrameRateRange(crate::animation::rate_range(Some(hz)));
    }
    // Keeps running when the view leaves the window and comes back.
    animation.setRemovedOnCompletion(false);
    layer.addAnimation_forKey(&animation, Some(&key));
}

/// `mixBlendMode` as a Core Animation compositing filter name.
pub(crate) fn blend(layer: &CALayer, mode: BlendMode) {
    let name = match mode {
        BlendMode::Normal => None,
        BlendMode::Multiply => Some("multiplyBlendMode"),
        BlendMode::Screen => Some("screenBlendMode"),
        BlendMode::Overlay => Some("overlayBlendMode"),
        BlendMode::Darken => Some("darkenBlendMode"),
        BlendMode::Lighten => Some("lightenBlendMode"),
        BlendMode::ColorDodge => Some("colorDodgeBlendMode"),
        BlendMode::ColorBurn => Some("colorBurnBlendMode"),
        BlendMode::HardLight => Some("hardLightBlendMode"),
        BlendMode::SoftLight => Some("softLightBlendMode"),
        BlendMode::Difference => Some("differenceBlendMode"),
        BlendMode::Exclusion => Some("exclusionBlendMode"),
        BlendMode::Hue => Some("hueBlendMode"),
        BlendMode::Saturation => Some("saturationBlendMode"),
        BlendMode::Color => Some("colorBlendMode"),
        BlendMode::Luminosity => Some("luminosityBlendMode"),
        BlendMode::PlusDarker => Some("plusD"),
        BlendMode::PlusLighter => Some("plusL"),
    };
    let filter = name.map(NSString::from_str);
    // SAFETY: Core Animation takes filter names (strings) here.
    unsafe { layer.setCompositingFilter(filter.as_deref().map(|s| s.as_ref())) };
}

/// The pointer's look over `view` for `cursor` (iPad, Mac Catalyst);
/// `None` is the system pointer.
pub(crate) fn pointer_style(
    view: &UIView,
    cursor: Cursor,
    mtm: MainThreadMarker,
) -> Option<Retained<UIPointerStyle>> {
    Some(match cursor {
        Cursor::Auto
        | Cursor::Default
        | Cursor::ContextMenu
        | Cursor::Alias
        | Cursor::Copy
        | Cursor::Cell => return None,
        Cursor::None => UIPointerStyle::hiddenPointerStyle(mtm),
        Cursor::Text | Cursor::VerticalText => {
            let size = view.bounds().size;
            let (length, axis) = if cursor == Cursor::Text {
                (size.height, UIAxis::Vertical)
            } else {
                (size.width, UIAxis::Horizontal)
            };
            let beam = UIPointerShape::beamWithPreferredLength_axis(
                (length as CGFloat).min(24.0),
                axis,
                mtm,
            );
            UIPointerStyle::styleWithShape_constrainedAxes(&beam, UIAxis::empty())
        }
        // Pressable things lift or highlight under the pointer.
        _ => {
            let preview = UITargetedPreview::initWithView(UITargetedPreview::alloc(mtm), view);
            let effect = UIPointerEffect::effectWithPreview(&preview);
            // SAFETY: a valid effect, no custom shape.
            unsafe { UIPointerStyle::styleWithEffect_shape(&effect, None) }
        }
    })
}

#[cfg(test)]
mod tests {
    use objc2_quartz_core::CATransform3D;

    use super::*;
    use crate::test_tree::TestTree;

    /// A quick tap can end before the pressed state has ever appeared.
    #[test]
    fn release_before_the_first_frame_cancels_the_press() {
        // SAFETY: the view lives on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let tree = TestTree::new();
        let mut t = Transition::default();
        t.properties = TransitionProps(TransitionProps::TRANSFORM);
        t.duration = 48.0;
        let key = ns_string!("transform");
        for spring in [None, Some(Spring::default())] {
            let view = UIView::new(mtm);
            let layer = view.layer();
            tree.hold(&layer);
            let rest = layer.transform();
            let pressed = CATransform3D::new_scale(0.8, 0.8, 1.0);
            // SAFETY: only reads the animation installed by the transition.
            let moving = || unsafe { layer.animationForKey(key) }.is_some();
            CATransaction::begin();
            t.spring = spring;
            transition(&view, &t, |_| layer.setTransform(pressed));
            assert!(moving());
            t.spring = Some(Spring::default());
            transition(&view, &t, |_| layer.setTransform(rest));
            let stale = moving();
            CATransaction::commit();
            assert!(!stale, "the view would shrink after release");
        }
    }

    #[test]
    fn reverting_geometry_leaves_other_transitions_alone() {
        let tree = TestTree::new();
        let layer = CALayer::new();
        tree.hold(&layer);
        let radius = ns_string!("cornerRadius");
        let opacity = ns_string!("opacity");
        let set_radius = |r| {
            animate_geometry(&layer, radius, || {
                crate::decor::quiet(|| layer.setCornerRadius(r));
            });
        };
        // SAFETY: only reads animations for the two properties under test.
        let moving = |key| unsafe { layer.animationForKey(key) }.is_some();
        CATransaction::begin();
        set_radius(6.0);
        animate_geometry(&layer, opacity, || {
            crate::decor::quiet(|| layer.setOpacity(0.5));
        });
        assert!(moving(radius) && moving(opacity));
        set_radius(0.0);
        let stale = moving(radius);
        let untouched = moving(opacity);
        CATransaction::commit();
        assert!(!stale, "the radius would grow after reverting");
        assert!(untouched, "the opacity should still animate");
    }

    #[test]
    fn matching_and_additive_animations_survive_a_restyle() {
        let tree = TestTree::new();
        let layer = CALayer::new();
        tree.hold(&layer);
        let key = ns_string!("opacity");
        for (end, additive) in [(1.0, false), (0.25, true)] {
            let animation = change(
                key,
                &NSNumber::new_f64(0.5),
                &NSNumber::new_f64(end),
                10.0,
                None,
            );
            animation.setAdditive(additive);
            CATransaction::begin();
            layer.addAnimation_forKey(&animation, Some(key));
            animate_geometry(&layer, key, || {});
            // SAFETY: only reads the animation just installed.
            let kept = unsafe { layer.animationForKey(key) }.is_some();
            CATransaction::commit();
            assert!(kept, "end={end}, additive={additive}");
        }
    }
}
