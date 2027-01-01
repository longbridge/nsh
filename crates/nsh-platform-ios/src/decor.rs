//! Backgrounds, borders, rounded corners, clipping and shadows, all drawn by
//! Core Animation (no `drawRect`, no offscreen bitmaps where avoidable).
//!
//! The cheap path is the view's own layer: `cornerRadius` + `maskedCorners`
//! covers every shape whose rounded corners share one radius. Only corners
//! with different radii need shape layers (and, until a transition of them
//! ends, corners it can't move with `cornerRadius` alone: `maskedCorners`
//! change at once), and only a view that both clips
//! its children and draws outside its bounds (an outer box shadow, an
//! outline) needs an extra content view (clipping a layer also clips what it
//! draws outside).
//!
//! A `drop-shadow()` filter is the layer's own shadow: it follows the
//! content. Known limits: scroll views and lists take one radius (the
//! largest); a `<text>` with different radii is masked.

use block2::RcBlock;
use nsh_core::{
    BorderStyle, Borders, Color, CornerRadii, ImageRendering, ObjectPosition, Points, ResizeMode,
    SharedResize, TransitionProps, ViewStyle,
    geometry::{Point, Size, px, size},
};
pub(crate) use nsh_platform_apple::outline::{add_rounded, inset, rounded};
use nsh_platform_apple::{
    border_parts::{self, parts_path},
    gradient_layer, outline,
};
use objc2::{
    MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained, runtime::AnyObject,
};
use objc2_core_foundation::{CFRetained, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGImage, CGMutablePath, CGPath};
use objc2_foundation::{NSArray, NSNumber, NSString, NSValue, ns_string};
use objc2_quartz_core::{
    CAAnimation, CABasicAnimation, CACornerMask, CACurrentMediaTime, CAGradientLayer, CALayer,
    CAMediaTiming, CAShapeLayer, CASpringAnimation, CATransaction, CATransform3D,
    kCACornerCurveCircular, kCACornerCurveContinuous, kCAFilterLinear, kCAFilterNearest,
    kCAGravityResize,
};
use objc2_ui_kit::{
    NSValueUIGeometryExtensions as _, UIBezierPath, UIColor, UIImage, UIView, UIViewAutoresizing,
};

/// Fills sit behind the children. Borders too (CSS), except where the
/// children are clipped: there the layer's own border, which Core Animation
/// always draws in front, looks the same and needs no shape.
const BEHIND: CGFloat = -1024.0;
const BORDER_BEHIND: CGFloat = BEHIND + 1.0;
const IN_FRONT: CGFloat = 1024.0;

/// The corners of a box, for the layers that draw it.
#[derive(Clone, Copy)]
pub(crate) struct Corners {
    /// Their radii, fitted to the box.
    pub(crate) radii: CornerRadii,
    /// Shapes draw them even if they share a radius ([`Decor::reshape`]).
    pub(crate) reshape: bool,
    /// What the layers' own corners showed until now: where a shape made for
    /// the transition under way starts.
    pub(crate) from: Option<CornerRadii>,
    /// Whether a transition moves the shapes: not beside a blur or glass,
    /// whose own shape changes at once.
    pub(crate) moves: bool,
}

impl Corners {
    /// The radius the layers round their own corners by, if they draw them.
    pub(crate) fn shared(&self) -> Option<CGFloat> {
        let shared = self.radii.shared().filter(|_| !self.reshape);
        shared.map(|r| r.0 as CGFloat)
    }

    /// Sets what `layer` draws or clips to: `outline`, of these corners. A
    /// transition of the corners takes it there.
    pub(crate) fn shape(
        &self,
        layer: &CAShapeLayer,
        outline: impl Fn(CornerRadii) -> CFRetained<CGMutablePath>,
    ) {
        if let Some(from) = self.from
            && layer.path().is_none()
        {
            layer.setPath(Some(&outline(from)));
        }
        let to = outline(self.radii);
        if !self.moves {
            quiet(|| layer.setPath(Some(&to)));
            return;
        }
        crate::interaction::animate_in(
            TransitionProps::SHAPE,
            layer,
            ns_string!("path"),
            CGPath::equal_to_path(layer.path().as_deref(), Some(&to)),
            || layer.setPath(Some(&to)),
        );
    }
}

/// What a native view is, as far as decoration goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Has children; can host a content view.
    View,
    /// Draws its content in the layer itself (below any sublayer).
    Text,
    /// Shows an image in an [`Decor::image`] sublayer.
    Image,
    /// Always clips; sublayers would scroll with the content.
    Scroll,
}

/// Extra layers of one view, created on demand.
#[derive(Default)]
pub(crate) struct Decor {
    /// Background for corners of different radii.
    fill: Option<Retained<CAShapeLayer>>,
    /// Border for corners of different radii.
    stroke: Option<Retained<CAShapeLayer>>,
    /// Clip shape for corners of different radii.
    mask: Option<Retained<CAShapeLayer>>,
    /// Holds the children while the view both clips them and casts a shadow.
    content: Option<Retained<UIView>>,
    /// Holds the children while a shader effect or transition draws them
    /// ([`crate::shader`]), inside [`Decor::content`] when there is one.
    effect: Option<Retained<UIView>>,
    /// Holds the children, and the paint behind them, inside interactive
    /// glass's content view ([`crate::visual::hosts_glass`]); the other
    /// holders go inside it.
    glass: Option<Retained<UIView>>,
    /// Image content (image views only): clips the picture to the view's
    /// shape.
    image: Option<Retained<CALayer>>,
    /// Clip shape of [`Decor::image`] for corners of different radii, kept
    /// across sizes: a resize UIKit animates only moves layers that were
    /// there before it ([`Decor::apply_along`]).
    image_mask: Option<Retained<CAShapeLayer>>,
    /// The image itself, inside [`Decor::image`], framed where the resize
    /// mode and the position put it.
    picture: Option<Retained<CALayer>>,
    /// How the image fits.
    mode: ResizeMode,
    /// Where the fitted image sits.
    position: ObjectPosition,
    /// `imageRendering`: how the picture is magnified.
    rendering: ImageRendering,
    /// The image, kept to switch between plain and tinted display.
    contents: Option<(Retained<CGImage>, CGFloat)>,
    /// Its natural size in points (the source's, not the decoded raster's
    /// pixels over the screen scale), for `none` and `scale-down`.
    natural: (f32, f32),
    /// `tintColor`: the image layer shows this color through a mask of the
    /// image.
    tint: Option<(Color, Retained<CALayer>)>,
    /// Borders whose sides differ: one ring per color, or a stroke per dashed
    /// or dotted side (`stroked`).
    ring: Vec<Retained<CAShapeLayer>>,
    stroked: bool,
    /// On scroll views, viewport-fixed layers pinned by `NshScrollView`:
    /// `back` holds `fill`, gradients and inset shadows (below content, as on
    /// a view); `front` holds `stroke`, `ring`, outline and brightness veil.
    back_overlay: Option<Retained<CALayer>>,
    front_overlay: Option<Retained<CALayer>>,
    /// The shapes depend on the view's size: update them on resize.
    sized: bool,
    /// Shapes draw the corners, not the layer itself.
    shaped: bool,
    /// Shapes draw corners the layer's own would do for, until a transition
    /// has brought them there ([`Decor::reshape`]): called once it has.
    reshaping: Option<RcBlock<dyn Fn()>>,
    /// The size the shapes were made for.
    size: CGSize,
    /// The style's radius for the corners the layer draws itself. They get
    /// it only where they have room for it.
    radius: f32,
    /// Layered shadows, gradients, outline, backdrop blur.
    visual: crate::visual::Visual,
    /// A shared element's move runs (`MountItem::FrameContent`): the
    /// children clip to the moving bounds whatever the view's `overflow`,
    /// and to be scaled they sit in [`Decor::content`]
    /// ([`Decor::scale_content`]).
    follow: Option<SharedResize>,
    /// The last of the moves [`Decor::follow`] went with, so the end of an
    /// earlier one ([`Decor::follow_ended`]) leaves a later one running.
    follows: u64,
}

impl Decor {
    /// Decoration of an image view: the image lives in its own clipped
    /// sublayer, so the view's layer can cast an unclipped shadow, and in
    /// a picture layer inside that, framed where it is fitted.
    pub(crate) fn for_image() -> Self {
        let image = CALayer::new();
        image.setMasksToBounds(true);
        let picture = CALayer::new();
        // SAFETY: an immutable Core Animation constant.
        picture.setContentsGravity(unsafe { kCAGravityResize });
        image.addSublayer(&picture);
        Self {
            image: Some(image),
            picture: Some(picture),
            sized: true,
            ..Self::default()
        }
    }

    /// The view children are added to.
    pub(crate) fn container<'a>(&'a self, view: &'a UIView) -> &'a UIView {
        self.effect
            .as_deref()
            .or(self.content.as_deref())
            .or(self.glass.as_deref())
            .unwrap_or(view)
    }

    /// Moves the children of `view` into a view of their own, which a
    /// shader that draws them masks while its frames show instead (`on`),
    /// or back out of it; that view.
    pub(crate) fn set_effect(&mut self, view: &UIView, on: bool) -> Option<Retained<UIView>> {
        let parent = self
            .content
            .as_deref()
            .or(self.glass.as_deref())
            .unwrap_or(view);
        match (on, &self.effect) {
            (true, None) => {
                let effect = UIView::new(view.mtm());
                effect.setFrame(parent.bounds());
                effect.setAutoresizingMask(
                    UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight,
                );
                let children = parent.subviews();
                parent.addSubview(&effect);
                // The backdrop blur is the view's own, below its background,
                // not a child the shader draws: masked with the children, it
                // would show nowhere.
                let backdrop = self.visual.backdrop_view();
                for child in children.iter() {
                    if !backdrop.is_some_and(|b| std::ptr::eq(b, &*child)) {
                        effect.addSubview(&child);
                    }
                }
                self.effect = Some(effect);
            }
            (false, Some(effect)) => {
                for child in effect.subviews().iter() {
                    parent.insertSubview_belowSubview(&child, effect);
                }
                effect.removeFromSuperview();
                self.effect = None;
            }
            _ => {}
        }
        self.effect.clone()
    }

    /// True if [`Decor::apply`] must run again now that the view is resized
    /// to `size`: what it draws depends on the size, or the corners have no
    /// room in it.
    #[inline]
    pub(crate) fn sized(&self, size: Size<Points>) -> bool {
        self.sized || self.radius > size.width.0.min(size.height.0) / 2.0
    }

    /// Shows `image` with its natural size in points (fading in over `fade`
    /// seconds); an animated image plays its frames, forever.
    pub(crate) fn set_image(&mut self, image: Option<(&UIImage, (f32, f32))>, fade: f64) {
        self.natural = image.map_or((0.0, 0.0), |(_, natural)| natural);
        // SAFETY: plain getters on a valid image.
        self.contents = image.and_then(|(i, _)| unsafe { i.CGImage().map(|cg| (cg, i.scale())) });
        let Some(layer) = self.picture.clone() else {
            return;
        };
        let key = objc2_foundation::ns_string!("frames");
        layer.removeAnimationForKey(key);
        if fade > 0.0 {
            // A crossfade from what was shown (nothing or a placeholder).
            let transition = objc2_quartz_core::CATransition::animation();
            transition.setDuration(fade);
            // SAFETY: an immutable Core Animation constant.
            transition.setType(unsafe { objc2_quartz_core::kCATransitionFade });
            layer.addAnimation_forKey(&transition, Some(objc2_foundation::ns_string!("fade")));
            self.show_contents();
        } else {
            quiet(|| self.show_contents());
        }
        quiet(|| self.fit_contents());
        // SAFETY: plain getters on a valid image.
        let frames = image.and_then(|(i, _)| unsafe { i.images().map(|f| (f, i.duration())) });
        if let Some((frames, duration)) = frames.filter(|(f, _)| f.count() > 1)
            && self.tint.is_none()
        {
            let values: Vec<Retained<AnyObject>> = frames
                .iter()
                // SAFETY: plain getters; CGImages are valid `contents` values.
                .filter_map(|f| unsafe { f.CGImage() })
                .map(|cg| unsafe { Retained::cast_unchecked::<AnyObject>(cg) })
                .collect();
            let animation = objc2_quartz_core::CAKeyframeAnimation::animationWithKeyPath(Some(
                objc2_foundation::ns_string!("contents"),
            ));
            // SAFETY: an array of CGImages, valid `contents` values.
            unsafe { animation.setValues(Some(&NSArray::from_retained_slice(&values))) };
            // SAFETY: an immutable Core Animation constant.
            animation.setCalculationMode(unsafe { objc2_quartz_core::kCAAnimationDiscrete });
            animation.setDuration(duration);
            animation.setRepeatCount(f32::INFINITY);
            animation.setRemovedOnCompletion(false);
            layer.addAnimation_forKey(&animation, Some(key));
        }
    }

    /// Puts the image into the picture layer, or into the tint mask.
    fn show_contents(&self) {
        let Some(layer) = &self.picture else { return };
        let target = match &self.tint {
            Some((_, tint)) => {
                // SAFETY: clearing the contents.
                unsafe { layer.setContents(None) };
                match tint.mask() {
                    Some(mask) => mask,
                    None => return,
                }
            }
            None => layer.clone(),
        };
        if let Some((_, scale)) = &self.contents {
            target.setContentsScale(*scale);
        }
        // SAFETY: a CGImage is a valid `contents` object.
        unsafe {
            target.setContents(
                self.contents
                    .as_ref()
                    .map(|(c, _)| &*(&**c as *const CGImage as *const AnyObject)),
            )
        };
    }

    /// The layer of the image itself, for tests.
    #[cfg(test)]
    pub(crate) fn picture_layer(&self) -> &CALayer {
        self.picture.as_deref().unwrap()
    }

    /// How the image fits the view.
    pub(crate) fn resize_mode(&self) -> ResizeMode {
        self.mode
    }

    /// The frame the picture layer sits at, for tests.
    #[cfg(test)]
    pub(crate) fn picture_frame(&self) -> CGRect {
        self.picture.as_ref().map_or(CGRect::ZERO, |p| p.frame())
    }

    /// How an image view fits its image (`objectFit`), where it places
    /// it (`objectPosition`) and how it scales its pixels (`imageRendering`).
    pub(crate) fn set_fit(
        &mut self,
        mode: ResizeMode,
        position: ObjectPosition,
        rendering: ImageRendering,
    ) {
        if self.mode != mode || self.position != position || self.rendering != rendering {
            self.mode = mode;
            self.position = position;
            self.rendering = rendering;
            quiet(|| self.fit_contents());
        }
    }

    /// Frames the picture layer (and the tint in it) where the resize mode
    /// and the position put the image in the image layer, which crops what
    /// reaches outside.
    fn fit_contents(&self) {
        let (Some(layer), Some(picture)) = (&self.image, &self.picture) else {
            return;
        };
        let bounds = layer.bounds().size;
        let natural = size(px(self.natural.0), px(self.natural.1));
        let bounds = size(px(bounds.width as f32), px(bounds.height as f32));
        let fitted = self.mode.fit(natural, bounds, self.position);
        let frame = CGRect::new(
            CGPoint::new(fitted.origin.x.0 as CGFloat, fitted.origin.y.0 as CGFloat),
            CGSize::new(
                fitted.size.width.0 as CGFloat,
                fitted.size.height.0 as CGFloat,
            ),
        );
        // SAFETY: immutable Core Animation constants.
        let filter = unsafe {
            if self.rendering.is_pixelated() {
                kCAFilterNearest
            } else {
                kCAFilterLinear
            }
        };
        picture.setMagnificationFilter(filter);
        if let Some(mask) = self.tint.as_ref().and_then(|(_, t)| t.mask()) {
            mask.setMagnificationFilter(filter);
        }
        picture.setFrame(frame);
        if let Some((_, tint)) = &self.tint {
            let inner = CGRect::new(CGPoint::new(0.0, 0.0), frame.size);
            tint.setFrame(inner);
            if let Some(mask) = tint.mask() {
                mask.setFrame(inner);
            }
        }
    }

    /// Shows the image in a single color (`tintColor`), or as is.
    fn set_tint(&mut self, tint: Option<Color>) {
        let Some(layer) = self.picture.clone() else {
            return;
        };
        match (tint, self.tint.clone()) {
            (Some(color), Some((current, t))) => {
                if color != current {
                    t.setBackgroundColor(cg_color(color).as_deref());
                    self.tint = Some((color, t));
                }
            }
            (Some(color), None) => {
                let t = CALayer::new();
                t.setBackgroundColor(cg_color(color).as_deref());
                let mask = CALayer::new();
                // SAFETY: an immutable Core Animation constant.
                mask.setContentsGravity(unsafe { kCAGravityResize });
                // SAFETY: a fresh mask layer owned by the tint layer.
                unsafe { t.setMask(Some(&mask)) };
                layer.addSublayer(&t);
                self.tint = Some((color, t));
                self.show_contents();
            }
            (None, Some((_, t))) => {
                t.removeFromSuperlayer();
                self.tint = None;
                self.show_contents();
            }
            (None, None) => {}
        }
    }

    /// Sets the background color: the fill layer's if there is one.
    ///
    /// Always on layers: UIKit paints `UIView.backgroundColor` into the
    /// contents of views with `drawRect:` (text), where corners cannot round it.
    pub(crate) fn set_background(&self, view: &UIView, color: Color) {
        match &self.fill {
            Some(fill) => quiet(|| fill.setFillColor(cg_color(color).as_deref())),
            None => view.layer().setBackgroundColor(cg_color(color).as_deref()),
        }
    }

    /// Sets the color of every border side (an animated `borderColor`) on
    /// the layers [`Decor::apply`] made for the borders.
    pub(crate) fn set_border_color(&self, view: &UIView, color: Color) {
        let cg = cg_color(color);
        quiet(|| {
            if let Some(s) = &self.stroke {
                s.setStrokeColor(cg.as_deref());
            }
            for r in &self.ring {
                if self.stroked {
                    r.setStrokeColor(cg.as_deref());
                } else {
                    r.setFillColor(cg.as_deref());
                }
            }
            let layer = self
                .content
                .as_ref()
                .map_or_else(|| view.layer(), |c| c.layer());
            if layer.borderWidth() > 0.0 {
                layer.setBorderColor(cg.as_deref());
            }
        });
    }

    /// A shared element's move (`run`, a number of its own) starts
    /// (`Some`) or ends: the next shaping ([`Decor::apply`]) clips the
    /// children, and holds them in the content view to scale them, or goes
    /// back to the view's own `overflow`.
    pub(crate) fn follow(&mut self, resize: Option<SharedResize>, run: u64) {
        self.follow = resize;
        self.follows = run;
    }

    /// The move `run` ended: true (and it no longer follows) unless a later
    /// frame already took over ([`Decor::follow`]).
    pub(crate) fn follow_ended(&mut self, run: u64) -> bool {
        let ended = self.follow.is_some() && self.follows == run;
        if ended {
            self.follow = None;
        }
        ended
    }

    /// Whether a shared element's move is running ([`Decor::follow`]).
    pub(crate) fn following(&self) -> bool {
        self.follow.is_some()
    }

    /// Scales the children of a shared element's move from `from` to `to`
    /// (their scale and where their top left corner goes) on the timing of
    /// the view's own frame animation, which keeps the scale in step with
    /// the bounds. Both ends are linear in the bounds' size, as is what
    /// that animation interpolates. Nothing unless they are held in the
    /// content view ([`Decor::follow`]).
    pub(crate) fn scale_content(
        &self,
        view: &UIView,
        from: Option<(f32, Point<Points>)>,
        to: Option<(f32, Point<Points>)>,
    ) {
        let Some(content) = &self.content else { return };
        let layer = content.layer();
        if from == to {
            quiet(|| layer.setSublayerTransform(content_transform(to)));
            return;
        }
        let key = ns_string!("sublayerTransform");
        let timing = frame_animation(&view.layer());
        let from = quiet(|| {
            layer.setSublayerTransform(content_transform(from));
            crate::interaction::value(&layer, key)
        });
        quiet(|| layer.setSublayerTransform(content_transform(to)));
        let (Some(timing), Some(from), Some(to)) =
            (timing, from, crate::interaction::value(&layer, key))
        else {
            return;
        };
        // SAFETY: CAAnimation conforms to NSCopying; the copy is ours.
        let a: Retained<CABasicAnimation> = unsafe { msg_send![&*timing, copy] };
        a.setKeyPath(Some(key));
        // SAFETY: values of the property this animation drives; no
        // delegate (UIKit's own is told when the view's animation ends).
        unsafe {
            a.setFromValue(Some(&from));
            a.setToValue(Some(&to));
            a.setDelegate(None);
        }
        a.setAdditive(false);
        a.setRemovedOnCompletion(true);
        layer.addAnimation_forKey(&a, Some(key));
    }

    /// Shapes `view` after `style` at its current size. `background` is the
    /// current (possibly animated) background.
    pub(crate) fn apply(
        &mut self,
        view: &UIView,
        kind: Kind,
        style: &ViewStyle,
        background: Color,
        mtm: MainThreadMarker,
    ) {
        // Corners on their way would show a box that took another size at
        // once at its old one until they are there.
        let resized = self.size != view.bounds().size;
        if self.reshaping.is_some() {
            let mut moving = false;
            for shape in self.shapes() {
                let path = ns_string!("path");
                if resized {
                    shape.removeAnimationForKey(path);
                }
                // SAFETY: a plain getter.
                moving |= unsafe { shape.animationForKey(path) }.is_some();
            }
            if !moving {
                self.reshaping = None;
            }
        }
        quiet(|| self.apply_quietly(view, kind, style, background, None, mtm));
    }

    /// Like [`Decor::apply`], letting the current transaction animate the
    /// changes of the extra layers (transitions), from what the view's own
    /// layer has `shown` until now. Shapes may have to draw the corners
    /// meanwhile: `arrived` is called at the end, to apply the style again
    /// without them.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_animated(
        &mut self,
        view: &UIView,
        shown: &CALayer,
        kind: Kind,
        style: &ViewStyle,
        background: Color,
        arrived: impl Fn() + 'static,
        mtm: MainThreadMarker,
    ) {
        let reshape = self.reshape(shown, kind, style);
        self.reshaping = reshape.then(|| RcBlock::new(arrived));
        self.call_arrived();
        self.apply_quietly(view, kind, style, background, Some(shown), mtm);
    }

    /// Whether shapes draw the corners of `style` while a transition takes
    /// them there, though the layer's own would do: it has one radius to move,
    /// so it can't show corners whose radii differ on their way to ones that
    /// share theirs, and which of its corners are round changes at once.
    fn reshape(&self, shown: &CALayer, kind: Kind, style: &ViewStyle) -> bool {
        // A text is masked to its shape, with what it draws past its box, and
        // a backdrop takes no mask.
        if !crate::interaction::transitions(TransitionProps::SHAPE)
            || !matches!(kind, Kind::View | Kind::Image)
            || crate::visual::has_backdrop(style)
        {
            return false;
        }
        let to = style.radii();
        let others = || shown.cornerRadius() > 0.0 && shown.maskedCorners() != corner_mask(&to);
        to.shared().is_some() && (self.shaped || others())
    }

    /// Has the current transaction call [`Decor::reshaping`] once the
    /// animations it gets from here on have ended.
    fn call_arrived(&self) {
        if let Some(arrived) = &self.reshaping {
            // SAFETY: a block for the main thread, where transactions of views
            // are made.
            unsafe { CATransaction::setCompletionBlock(Some(arrived)) };
        }
    }

    /// The shapes that draw the corners.
    fn shapes(&self) -> impl Iterator<Item = Retained<CAShapeLayer>> {
        let own = [&self.fill, &self.stroke, &self.mask, &self.image_mask];
        let own = own.into_iter().flatten().chain(&self.ring).cloned();
        own.chain(self.visual.gradient_masks())
    }

    /// Like [`Decor::apply`] once `view` was resized in a UIKit animation
    /// (a layout animation). UIKit moves the view's own layer only: the
    /// extra layers drawn at its size (shadows, gradients, shapes, masks,
    /// the content view) would take the new size at once while the view
    /// grows into it, so a shadow's or a border's edge would show where the
    /// view ends up, not where it is. They move from what they show now to
    /// their new geometry on the view's own animation's timing (its curve
    /// or spring, duration and delay), so they stay on its edges.
    pub(crate) fn apply_along(
        &mut self,
        view: &UIView,
        kind: Kind,
        style: &ViewStyle,
        background: Color,
        mtm: MainThreadMarker,
    ) {
        let layer = view.layer();
        let Some(timing) = frame_animation(&layer) else {
            self.apply(view, kind, style, background, mtm);
            return;
        };
        let is_edge = |l: &CALayer| l.downcast_ref().is_some_and(gradient_layer::is_edge);
        let before = self.sized_values(view, &layer);
        let edges: Vec<bool> = before.iter().map(|(l, ..)| is_edge(l)).collect();
        // Corners on their way go on along with the resize.
        self.size = view.bounds().size;
        self.apply(view, kind, style, background, mtm);
        CATransaction::begin();
        self.call_arrived();
        for ((l, key, from), was_edge) in before.into_iter().zip(edges) {
            // The ends of a gradient drawn as an edge at only one of the two
            // sizes are around that edge there, and those of its whole line at
            // the other. They change at once, as its colors do, also where an
            // earlier resize still moves them.
            let is_end = key == ns_string!("startPoint") || key == ns_string!("endPoint");
            if is_end && was_edge != is_edge(&l) {
                l.removeAnimationForKey(key);
                continue;
            }
            let Some(to) = crate::interaction::value(&l, key) else {
                continue;
            };
            // SAFETY: `isEqual:` of NSObject.
            let same: bool = unsafe { msg_send![&*from, isEqual: &*to] };
            if same {
                continue;
            }
            let (from, to) = crate::interaction::between(from, to);
            // SAFETY: CAAnimation conforms to NSCopying; the copy is ours.
            let a: Retained<CABasicAnimation> = unsafe { msg_send![&*timing, copy] };
            a.setKeyPath(Some(key));
            // SAFETY: values of the property this animation drives; no
            // delegate (UIKit's own is told when the view's animation ends).
            unsafe {
                a.setFromValue(Some(&from));
                a.setToValue(Some(&to));
                a.setDelegate(None);
            }
            // UIKit's frame animations add an offset to the model value;
            // these run from one value to the other.
            a.setAdditive(false);
            // The view keeps its speed as UIKit's spring interrupts another,
            // which still adds to it; these replace theirs, so they take the
            // speed over. Not one with a begin time: they stood still through
            // its delay, or it joins the keyboard's motion under way
            // (`KeyboardMotion::aligned`), where a speed would count from
            // back when that began.
            if let Some(spring) = a.downcast_ref::<CASpringAnimation>()
                && spring.beginTime() == 0.0
            {
                spring.setInitialVelocity(crate::spring::carried(&l, key, &from, &to));
            }
            a.setRemovedOnCompletion(true);
            l.addAnimation_forKey(&a, Some(key));
            if key == ns_string!("bounds")
                && let Some(g) = l.downcast_ref::<CAGradientLayer>()
            {
                move_picture(g, &a);
            }
        }
        CATransaction::commit();
    }

    /// The values the layers drawn at the view's size show now, by layer
    /// and key: those a running animation shows, else the model's.
    fn sized_values(
        &self,
        view: &UIView,
        layer: &CALayer,
    ) -> Vec<(Retained<CALayer>, &'static NSString, Retained<AnyObject>)> {
        let own: Vec<&UIView> = [
            self.content.as_deref(),
            self.effect.as_deref(),
            self.glass.as_deref(),
            self.visual.backdrop_view(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut layers = Vec::new();
        let mut pending = vec![layer.retain()];
        // Inside the glass's content view, which is UIKit's: the walk
        // does not pass through it.
        if let Some(glass) = &self.glass {
            layers.push(glass.layer());
            pending.push(glass.layer());
        }
        while let Some(l) = pending.pop() {
            let mask = l.mask();
            // The picture in a gradient layer moves along with it
            // ([`move_picture`]).
            let gradient = l.downcast_ref::<CAGradientLayer>().is_some();
            // SAFETY: a plain getter; the array is a copy.
            let subs = unsafe { l.sublayers() }.filter(|_| !gradient);
            for s in mask.into_iter().chain(subs.iter().flat_map(|s| s.iter())) {
                // A child view's layer has its own frame (and its own
                // decoration); views of the decoration move with it.
                // SAFETY: a plain getter.
                let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&*s, delegate] };
                if delegate
                    .and_then(|d| d.downcast::<UIView>().ok())
                    .is_some_and(|v| !own.iter().any(|o| std::ptr::eq(*o, &*v)))
                {
                    continue;
                }
                layers.push(s.clone());
                pending.push(s);
            }
        }
        let mut values = Vec::new();
        // The view's own layer: UIKit moves its frame; its radius is
        // clamped to the size.
        if let Some(v) = shown(layer, ns_string!("cornerRadius")) {
            values.push((layer.retain(), ns_string!("cornerRadius"), v));
        }
        for l in layers {
            // An owned scroll mask's position tracks `bounds.origin` (and its
            // animation) in `NshScrollView::sync_mask`, never resize layout.
            let skip_position = crate::native_view::owns_scroll_mask(view, &l);
            for key in sized_keys() {
                if skip_position && key == ns_string!("position") {
                    continue;
                }
                if let Some(v) = shown(&l, key) {
                    values.push((l.clone(), key, v));
                }
            }
        }
        values
    }

    fn apply_quietly(
        &mut self,
        view: &UIView,
        kind: Kind,
        style: &ViewStyle,
        background: Color,
        // What its layer showed until now, in a transition.
        shown: Option<&CALayer>,
        mtm: MainThreadMarker,
    ) {
        let layer = view.layer();
        // A shared element's move clips its children to its moving bounds.
        let clipped;
        let style = match self.follow {
            Some(_) if !style.overflow_hidden => {
                let mut s = style.clone();
                s.overflow_hidden = true;
                clipped = s;
                &clipped
            }
            _ => style,
        };
        // Interactive glass holds the children and the paint behind them;
        // it clips them to its shape, so the view itself does not clip (a
        // press swells the glass past the view's bounds).
        let glass = kind == Kind::View && crate::visual::hosts_glass(style);
        self.set_glass(view, glass, mtm);
        let paint = self
            .glass
            .as_ref()
            .map_or_else(|| layer.clone(), |g| g.layer());
        let bounds = view.bounds();
        let (w, h) = (bounds.size.width as f32, bounds.size.height as f32);
        let local = CGRect::new(CGPoint::ZERO, bounds.size);
        // Scaling all radii by one factor keeps shared radii shared, so the
        // layer's own (self-clamping) radius needs no size: views without
        // paths are not reshaped on resize.
        let raw = style.radii();
        let radii = raw.fit(size(px(w), px(h)));
        let borders = &style.borders;
        // Sides that differ are drawn as colored rings; equal sides by the
        // layer's border or a stroke.
        let uniform = borders
            .uniform()
            .map(|(w, c)| (w.0, c))
            .filter(|_| borders.is_visible());
        let ring = uniform.is_none() && borders.is_visible();
        let border = uniform.is_some();
        let dashed = borders.style != BorderStyle::Solid;

        // Corners sharing one radius are drawn by the layer itself. Scroll
        // views always do so (their sublayers scroll): the largest radius
        // stands in for the others. Shapes draw the others, and those a
        // transition moves as a layer can't ([`Decor::reshape`]).
        let reshape = self.reshaping.is_some();
        let shared = raw.shared().filter(|_| !reshape).map(|r| r.0);
        let shared = shared.or_else(|| {
            (kind == Kind::Scroll).then(|| raw.to_array().into_iter().fold(0.0, |m, r| r.0.max(m)))
        });
        // What the shapes that take over from the layer's own corners start with.
        let before = shown.filter(|_| shared.is_none() && !self.shaped);
        let corners = Corners {
            radii,
            reshape,
            from: before.map(|l| layer_radii(l).fit(size(px(w), px(h)))),
            moves: !crate::visual::has_backdrop(style),
        };
        self.shaped = shared.is_none();
        self.size = bounds.size;
        let rounded_corners = corner_mask(&raw);
        let outside = crate::visual::draws_outside(style);
        let effects = style.effects.as_deref();
        // A clip path's mask takes the view's own layer, so the children
        // clip in the content view.
        // So does the scale of a shared element's move: the view's own
        // sublayers (its paint) stay unscaled.
        let scaling = self.follow == Some(SharedResize::Scale);
        let content = kind == Kind::View
            && !glass
            && style.overflow_hidden
            && (outside || style.clip_path().is_some() || scaling);

        // Text draws into the layer's own contents, below every sublayer: it
        // cannot have a fill layer, so its odd corners clip it instead.
        let border_behind = kind == Kind::View && !style.overflow_hidden;
        let stroke = border && (shared.is_none() || border_behind || dashed);
        // Core Animation's continuous corners differ slightly from the
        // shared outline (`nsh_core::shape`): a stroke drawn along the latter
        // gets its background from the same outline, so none shows outside.
        // A backdrop blur is a subview, above the layer's own background:
        // the background moves to a fill layer above the blur.
        // A mask rounds the layer's own background along with all it clips, if
        // no mask image or clip path takes its place.
        let masked =
            style.clip_path().is_some() || effects.is_some_and(|e| !e.mask_images.is_empty());
        let mask = shared.is_none()
            && (style.overflow_hidden || kind == Kind::Text)
            && !content
            && !masked;
        let own = mask || (shared.is_some() && !(raw.continuous && stroke));
        let fill = (!own || crate::visual::has_backdrop(style)) && kind != Kind::Text;

        self.sized = kind == Kind::Image
            || shared.is_none()
            || content
            || stroke
            || ring
            || style.effects.is_some()
            || style.glass_effect != nsh_core::GlassEffect::None
            || style.outline.is_visible();

        // Corners of the layer itself. Core Animation draws an eye or nothing
        // for a radius over half the short side (`rounded-full` is 9999):
        // clamp it, and do so again when the size changes. A view without a
        // size yet keeps it: UIKit places a header's items on its own.
        let half = w.min(h) / 2.0;
        self.radius = shared.unwrap_or(0.0);
        let r = match shared {
            Some(r) if w > 0.0 || h > 0.0 => r.min(half),
            Some(r) => r,
            None => 0.0,
        } as CGFloat;
        if shared.is_some_and(|r| r > 0.0 && (w == 0.0 || r >= half)) {
            self.sized = true;
        }
        set_corners(&layer, r, rounded_corners, raw.continuous);

        // A scroll view's sublayers scroll with its content: viewport-fixed
        // decorations go into back / front overlays that `NshScrollView` keeps
        // at its viewport. Inset shadows stay below content, as on a view.
        let has_inset =
            effects.is_some_and(|e| e.box_shadows.iter().any(|s| s.inset && s.is_visible()));
        let has_grad =
            effects.is_some_and(|e| !e.background_clip_text && !e.background_images.is_empty());
        let back_needed = kind == Kind::Scroll && (fill || has_inset || has_grad);
        let front_needed = kind == Kind::Scroll
            && (stroke
                || ring
                || crate::visual::filter_brightness(style) < 1.0
                || style.outline.is_visible());
        let sync_overlay = |slot: &mut Option<Retained<CALayer>>, needed: bool, z: CGFloat| match (
            needed,
            slot.is_some(),
        ) {
            (true, false) => {
                let o = CALayer::new();
                o.setAnchorPoint(CGPoint::ZERO);
                o.setZPosition(z);
                layer.addSublayer(&o);
                *slot = Some(o);
            }
            (false, true) => {
                if let Some(o) = slot.take() {
                    o.removeFromSuperlayer();
                }
            }
            _ => {}
        };
        sync_overlay(&mut self.back_overlay, back_needed, BEHIND);
        sync_overlay(&mut self.front_overlay, front_needed, IN_FRONT);

        // Background.
        let fill_paint = self.back_overlay.clone().unwrap_or_else(|| paint.clone());
        match (fill, &self.fill) {
            (true, None) => {
                let f = CAShapeLayer::new();
                f.setZPosition(BEHIND);
                f.setFillColor(before.and_then(|l| l.backgroundColor()).as_deref());
                fill_paint.insertSublayer_atIndex(&f, 0);
                self.fill = Some(f);
                layer.setBackgroundColor(None);
                layer.removeAnimationForKey(ns_string!("backgroundColor"));
            }
            (false, Some(f)) => {
                f.removeFromSuperlayer();
                self.fill = None;
            }
            _ => {}
        }
        if let Some(f) = &self.fill {
            crate::visual::ensure_parent(&fill_paint, f);
            f.setFrame(local);
            corners.shape(f, |r| rounded(local, r));
            let color = cg_color(background);
            crate::interaction::animate_in(
                TransitionProps::COLORS,
                f,
                ns_string!("fillColor"),
                f.fillColor().as_deref() == color.as_deref(),
                || f.setFillColor(color.as_deref()),
            );
        } else {
            self.set_background(view, background);
        }

        // Border: a stroke behind the children or for odd corners, else the
        // layer's own (on the content view when there is one, so the
        // children do not cover it).
        let border_paint = self.front_overlay.clone().unwrap_or_else(|| paint.clone());

        match (stroke, &self.stroke) {
            (true, None) => {
                let s = CAShapeLayer::new();
                s.setFillColor(None);
                if let Some(before) = before {
                    let content = self.content.as_ref().map(|c| presented(&c.layer()));
                    let own = content.as_deref().unwrap_or(before);
                    s.setLineWidth(own.borderWidth());
                    s.setStrokeColor(own.borderColor().as_deref());
                }
                border_paint.addSublayer(&s);
                self.stroke = Some(s);
            }
            (false, Some(s)) => {
                s.removeFromSuperlayer();
                self.stroke = None;
            }
            _ => {}
        }
        let (bw, bc) = uniform.unwrap_or((0.0, Color::TRANSPARENT));
        if let Some(s) = &self.stroke {
            crate::visual::ensure_parent(&border_paint, s);
            s.setZPosition(if border_behind {
                BORDER_BEHIND
            } else {
                IN_FRONT
            });
            let half = (bw / 2.0) as CGFloat;
            s.setFrame(local);
            corners.shape(s, |r| rounded(inset(local, half), r.inset(px(bw / 2.0))));
            crate::interaction::animate_in(
                TransitionProps::SHAPE,
                s,
                ns_string!("lineWidth"),
                s.lineWidth() == bw as CGFloat,
                || s.setLineWidth(bw as CGFloat),
            );
            let color = cg_color(bc);
            crate::interaction::animate_in(
                TransitionProps::COLORS,
                s,
                ns_string!("strokeColor"),
                s.strokeColor().as_deref() == color.as_deref(),
                || s.setStrokeColor(color.as_deref()),
            );
            border_parts::set_dashes(s, borders.style, bw as CGFloat);
        }
        self.set_ring(
            border_paint.as_ref(),
            ring.then_some(borders),
            local,
            &corners,
            border_behind,
        );
        let ca_border = border && !stroke;
        let (width, color) = if ca_border {
            (bw as CGFloat, cg_color(bc))
        } else {
            (0.0, None)
        };

        // Children in a content view: it clips, the view draws outside.
        self.set_content(view, content, mtm);
        let border_layer = match &self.content {
            Some(c) => {
                layer.setBorderWidth(0.0);
                c.setFrame(local);
                let cl = c.layer();
                match shared {
                    Some(_) => {
                        let key = ns_string!("cornerRadius");
                        crate::interaction::animate_geometry(&cl, key, || {
                            set_corners(&cl, r, rounded_corners, raw.continuous);
                        });
                        cl.setMasksToBounds(true);
                        // SAFETY: clearing the mask.
                        unsafe { cl.setMask(None) };
                    }
                    None => {
                        square(&cl);
                        cl.setMasksToBounds(false);
                        let m = shape_mask(&mut self.mask, local, &corners);
                        // SAFETY: a mask layer owned by this decoration.
                        unsafe { cl.setMask(Some(&m)) };
                    }
                }
                cl
            }
            None => layer.clone(),
        };
        border_layer.setBorderWidth(width);
        border_layer.setBorderColor(color.as_deref());

        // Clipping of the view's own layer.
        if self.content.is_none() {
            let clips =
                kind == Kind::Scroll || (style.overflow_hidden && shared.is_some() && !glass);
            layer.setMasksToBounds(clips);
            if mask {
                let m = shape_mask(&mut self.mask, local, &corners);
                // SAFETY: a mask layer owned by this decoration.
                unsafe { layer.setMask(Some(&m)) };
            } else if let Some(prev) = self.mask.take()
                && layer.mask().is_some_and(|m| std::ptr::eq(&*m, &**prev))
            {
                // SAFETY: clearing the corner mask owned by this decoration.
                unsafe { layer.setMask(None) };
            }
        } else {
            layer.setMasksToBounds(false);
            // SAFETY: clearing the mask (the content view clips).
            unsafe { layer.setMask(None) };
        }

        // Image content follows the view's shape.
        self.set_tint(style.tint_color.filter(|_| kind == Kind::Image));
        if let Some(image) = &self.image {
            image.setFrame(local);
            // In the same transaction as the image layer's frame.
            self.fit_contents();
            if shared.is_some() {
                set_corners(image, r, rounded_corners, raw.continuous);
                // SAFETY: clearing the mask.
                unsafe { image.setMask(None) };
                self.image_mask = None;
            } else {
                square(image);
                let m = shape_mask(&mut self.image_mask, local, &corners);
                // SAFETY: a mask layer owned by this decoration.
                unsafe { image.setMask(Some(&m)) };
            }
            if image.superlayer().is_none() {
                layer.addSublayer(image);
            }
        }

        if let Some((x, y, blur, color)) = crate::visual::drop_shadow(style) {
            // `drop-shadow()`: follows the content's shape (no path).
            layer.setShadowColor(cg_color(Color(color.0 | 0xff)).as_deref());
            layer.setShadowOpacity((color.0 & 0xff) as f32 / 255.0);
            layer.setShadowOffset(CGSize::new(x as CGFloat, y as CGFloat));
            layer.setShadowRadius(blur as CGFloat / 2.0);
            layer.setShadowPath(None);
        } else {
            layer.setShadowOpacity(0.0);
            layer.setShadowPath(None);
        }
        self.visual.apply(
            view,
            self.glass.as_deref(),
            style,
            local,
            corners,
            self.back_overlay.as_deref(),
            self.front_overlay.as_deref(),
            kind,
            mtm,
        );
        if kind == Kind::Scroll {
            let backdrop = self.visual.backdrop_view().map(|v| v.layer());
            crate::native_view::set_viewport_layers(
                view,
                self.front_overlay.as_deref(),
                self.back_overlay.as_deref(),
                backdrop.as_deref(),
            );
        }
        if self.shaped {
            crate::interaction::leave_out(TransitionProps::SHAPE);
        }
    }

    /// Draws borders with differing sides: solid ones as the ring between
    /// the outer and the inner edge, one layer per color, masked to its
    /// sides' parts of the box, dashed and dotted ones as a stroke per side
    /// (`nsh_platform_apple::border_parts`).
    fn set_ring(
        &mut self,
        layer: &CALayer,
        borders: Option<&Borders>,
        local: CGRect,
        corners: &Corners,
        behind: bool,
    ) {
        let Some(b) = borders else {
            for r in self.ring.drain(..) {
                r.removeFromSuperlayer();
            }
            return;
        };
        let (w, h) = (local.size.width, local.size.height);
        let widths = b.widths.to_array().map(|w| w.0 as CGFloat);
        let solid = b.style == BorderStyle::Solid;
        if self.stroked == solid {
            // Fills and strokes share no layers.
            for r in self.ring.drain(..) {
                r.removeFromSuperlayer();
            }
            self.stroked = !solid;
        }
        let mut used = 0;
        for (i, &color) in b.colors.iter().enumerate() {
            // The solid sides of one color share the layer of the first: no
            // seam where they meet.
            let drawn = if solid {
                !b.colors[..i].contains(&color)
            } else {
                widths[i] > 0.0
            };
            if !drawn {
                continue;
            }
            if self.ring.len() == used {
                let r = CAShapeLayer::new();
                if !solid {
                    r.setFillColor(None);
                }
                layer.addSublayer(&r);
                self.ring.push(r);
            }
            let r = &self.ring[used];
            used += 1;
            r.setZPosition(if behind { BORDER_BEHIND } else { IN_FRONT });
            r.setFrame(local);
            let paint = cg_color(color);
            if solid {
                corners.shape(r, |radii| outline::ring(local, radii, widths));
                r.setFillColor(paint.as_deref());
                if b.colors.iter().all(|&c| c == color) {
                    // SAFETY: clearing the mask.
                    unsafe { r.setMask(None) };
                } else {
                    let sides = (i..4).filter(|&j| b.colors[j] == color);
                    border_parts::set_mask(r, local, &parts_path(w, h, widths, sides));
                }
            } else {
                border_parts::stroke_side(r, local, corners.radii, b, i);
                r.setStrokeColor(paint.as_deref());
            }
        }
        for r in self.ring.drain(used..) {
            r.removeFromSuperlayer();
        }
    }

    /// Moves the children into (or back out of) the content view.
    fn set_content(&mut self, view: &UIView, wanted: bool, mtm: MainThreadMarker) {
        let view = self.glass.as_deref().unwrap_or(view);
        match (wanted, &self.content) {
            (true, None) => {
                let content = UIView::new(mtm);
                // Its sublayer transform ([`Decor::scale_content`]) is then
                // about its top left corner, which stays put as it resizes.
                content.layer().setAnchorPoint(CGPoint::ZERO);
                let children = view.subviews();
                view.addSubview(&content);
                // The backdrop blur is the view's own, below its background:
                // in the content view it would cover the background.
                let backdrop = self.visual.backdrop_view();
                for child in children.iter() {
                    if !backdrop.is_some_and(|b| std::ptr::eq(b, &*child)) {
                        content.addSubview(&child);
                    }
                }
                self.content = Some(content);
            }
            (false, Some(content)) => {
                for child in content.subviews().iter() {
                    view.insertSubview_belowSubview(&child, content);
                }
                content.removeFromSuperview();
                self.content = None;
            }
            _ => {}
        }
    }

    /// Moves the children, and the paint behind them, into (or back out of)
    /// the view interactive glass holds them in. The visual places that view
    /// in the glass's content view (`Visual::apply`); until then it is a
    /// subview of `view`, so the children never leave the window (that
    /// would end a focused input's editing).
    fn set_glass(&mut self, view: &UIView, wanted: bool, mtm: MainThreadMarker) {
        match (wanted, &self.glass) {
            (true, None) => {
                let glass = UIView::new(mtm);
                glass.setFrame(view.bounds());
                let children = view.subviews();
                view.addSubview(&glass);
                let backdrop = self.visual.backdrop_view();
                for child in children.iter() {
                    if !backdrop.is_some_and(|b| std::ptr::eq(b, &*child)) {
                        glass.addSubview(&child);
                    }
                }
                move_paint(&view.layer(), &glass.layer());
                self.glass = Some(glass);
            }
            (false, Some(glass)) => {
                for child in glass.subviews().iter() {
                    view.addSubview(&child);
                }
                move_paint(&glass.layer(), &view.layer());
                glass.removeFromSuperview();
                self.glass = None;
            }
            _ => return,
        }
        // Its hit test takes the holder for the view itself.
        if let Some(native) = view.downcast_ref::<crate::native_view::NshView>() {
            native.set_glass(self.glass.clone());
        }
    }
}

/// Moves the paint between the background and the borders in front (fills,
/// borders, gradients, inset shadows) from `from` to `to`, leaving the
/// layers of views, the shadows and the backdrop below, and the outline and
/// veil above.
fn move_paint(from: &CALayer, to: &CALayer) {
    // SAFETY: a plain getter. Core Animation may answer its own array,
    // which moving a layer changes: copied before any moves.
    let Some(layers) = (unsafe { from.sublayers() }).map(|ls| ls.to_vec()) else {
        return;
    };
    let mut below = 0;
    for l in layers {
        // SAFETY: a plain getter.
        let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&*l, delegate] };
        let of_view = delegate.is_some_and(|d| d.downcast::<UIView>().is_ok());
        if !of_view && (BEHIND..=IN_FRONT).contains(&l.zPosition()) {
            to.insertSublayer_atIndex(&l, below);
            below += 1;
        }
    }
}

/// Sets a standalone layer's frame without an implicit animation.
pub(crate) fn quiet_frame(layer: &CALayer, frame: CGRect) {
    quiet(|| layer.setFrame(frame));
}

/// Moves the picture in `g`, if it has one ([`gradient_layer`]), along with
/// `resize`, which takes the bounds of `g` from one value to another. It may be
/// newer than those, so it starts where it would be in the first one.
pub(crate) fn move_picture(g: &CAGradientLayer, resize: &CABasicAnimation) {
    let picture = |bounds: Option<Retained<AnyObject>>| {
        // SAFETY: a rectangle, as `bounds` is.
        let bounds = unsafe { bounds?.downcast_ref::<NSValue>()?.CGRectValue() };
        gradient_layer::picture(g, bounds.size)
    };
    let (from, to) = (picture(resize.fromValue()), picture(resize.toValue()));
    let (Some((layer, from, start)), Some((_, to, end))) = (from, to) else {
        return;
    };
    let animate = |key: &NSString, [from, to]: [Retained<NSValue>; 2]| {
        // SAFETY: CAAnimation conforms to NSCopying; the copy is ours.
        let a: Retained<CABasicAnimation> = unsafe { msg_send![resize, copy] };
        a.setKeyPath(Some(key));
        // SAFETY: values of the property this animation drives.
        unsafe {
            a.setFromValue(Some(&from));
            a.setToValue(Some(&to));
        }
        layer.addAnimation_forKey(&a, Some(key));
    };
    // SAFETY: values of plain structs.
    let (bounds, position) = unsafe {
        (
            [from, to].map(|r| NSValue::valueWithCGRect(r)),
            [start, end].map(|p| NSValue::valueWithCGPoint(p)),
        )
    };
    animate(ns_string!("bounds"), bounds);
    animate(ns_string!("position"), position);
}

/// What a resize changes in the layers drawn at a view's size: their
/// frames, the shapes they draw, a radius clamped to the size and a
/// gradient's ends (an angle's ends depend on the aspect ratio).
fn sized_keys() -> [&'static NSString; 7] {
    [
        ns_string!("bounds"),
        ns_string!("position"),
        ns_string!("path"),
        ns_string!("shadowPath"),
        ns_string!("cornerRadius"),
        ns_string!("startPoint"),
        ns_string!("endPoint"),
    ]
}

/// What `layer` shows for `key`: a running animation's value, else the
/// model's (`None`: a key the layer does not have). A layer that has had no
/// frame yet has no presentation copy: it will show where an animation that has
/// not begun does.
pub(crate) fn shown(layer: &CALayer, key: &NSString) -> Option<Retained<AnyObject>> {
    // SAFETY: a plain getter.
    let Some(running) = (unsafe { layer.animationForKey(key) }) else {
        return crate::interaction::value(layer, key);
    };
    // SAFETY: the presentation copy is only read.
    if let Some(presented) = unsafe { layer.presentationLayer() } {
        return crate::interaction::value(&presented, key);
    }
    let running = running.downcast::<CABasicAnimation>().ok();
    let waits = |a: &CABasicAnimation| a.beginTime() == 0.0 || a.beginTime() > CACurrentMediaTime();
    let begins = running.filter(|a| !a.isAdditive() && waits(a));
    let begins = begins.and_then(|a| a.fromValue());
    begins.or_else(|| crate::interaction::value(layer, key))
}

/// The animation UIKit just gave `layer`'s frame: its timing is what the
/// layers drawn at the view's size move with. An interrupted one runs on
/// beside it, and UIKit lists the newer one first, so they are told apart by
/// when they were added ([`dated_back`]) or else begin: one just added has no
/// begin time until it is committed.
fn frame_animation(layer: &CALayer) -> Option<Retained<CABasicAnimation>> {
    let since = |a: &CABasicAnimation| {
        // SAFETY: an animation answers `nil` for a key it does not know.
        let added: Option<Retained<AnyObject>> = unsafe { msg_send![a, valueForKey: added_key()] };
        let added = added.and_then(|v| v.downcast::<NSNumber>().ok());
        match (added, a.beginTime()) {
            (Some(added), _) => added.as_f64(),
            (None, 0.0) => f64::INFINITY,
            (None, begin) => begin,
        }
    };
    let keys = layer.animationKeys()?.to_vec();
    let frames = keys.iter().filter_map(|key| {
        if !(key.hasPrefix(ns_string!("bounds")) || key.hasPrefix(ns_string!("position"))) {
            return None;
        }
        // SAFETY: a plain getter.
        let a = unsafe { layer.animationForKey(key) }?;
        a.downcast::<CABasicAnimation>().ok()
    });
    frames.reduce(|newest, a| {
        if since(&a) > since(&newest) {
            a
        } else {
            newest
        }
    })
}

/// Lets `animation`, added to a layer at `now`, begin at `begin` before that
/// (both in the layer's time), and still count as the newest of its frame's.
pub(crate) fn dated_back(animation: &CAAnimation, begin: f64, now: f64) {
    animation.setBeginTime(begin);
    let now = NSNumber::new_f64(now);
    // SAFETY: Core Animation keeps a value of any key with an animation.
    unsafe {
        let _: () = msg_send![animation, setValue: &*now, forKey: added_key()];
    }
}

/// The key [`dated_back`] notes the time under.
fn added_key() -> &'static NSString {
    ns_string!("nshAdded")
}

/// `p ↦ k·p + at`, a scale of the children of a shared element's move
/// ([`Decor::scale_content`]); the identity for `None`.
fn content_transform(scale: Option<(f32, Point<Points>)>) -> CATransform3D {
    let (k, x, y) = scale.map_or((1.0, 0.0, 0.0), |(k, at)| (k, at.x.0, at.y.0));
    let (k, x, y) = (k as CGFloat, x as CGFloat, y as CGFloat);
    CATransform3D {
        m11: k,
        m12: 0.0,
        m13: 0.0,
        m14: 0.0,
        m21: 0.0,
        m22: k,
        m23: 0.0,
        m24: 0.0,
        m31: 0.0,
        m32: 0.0,
        m33: 1.0,
        m34: 0.0,
        m41: x,
        m42: y,
        m43: 0.0,
        m44: 1.0,
    }
}

/// Runs `f` without Core Animation's implicit animations (standalone
/// layers animate every property change for 0.25s by default).
pub(crate) fn quiet<R>(f: impl FnOnce() -> R) -> R {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    let result = f();
    CATransaction::commit();
    result
}

/// Frames `layer` over a box of `bounds` shown at `scale` and clips it to
/// the rounded box of `style`, as a background is: the layer a shader
/// ([`crate::shader`]) or a GPU view ([`crate::gpu`]) shows its frames in
/// under the children. `mask` holds the shape of corners of different
/// radii.
pub(crate) fn clip_to_box(
    layer: &CALayer,
    mask: &mut Option<Retained<CAShapeLayer>>,
    bounds: CGSize,
    style: &ViewStyle,
    scale: CGFloat,
) {
    let local = CGRect::new(CGPoint::ZERO, bounds);
    let (w, h) = (bounds.width as f32, bounds.height as f32);
    let raw = style.radii();
    quiet(|| {
        layer.setFrame(local);
        layer.setContentsScale(scale);
        match raw.shared() {
            // One radius: the layer's own corners clip it.
            Some(r) => {
                let half = w.min(h).max(0.0) / 2.0;
                let r = if w > 0.0 && h > 0.0 {
                    r.0.min(half)
                } else {
                    r.0
                };
                set_corners(layer, r as CGFloat, corner_mask(&raw), raw.continuous);
                layer.setMasksToBounds(true);
                // SAFETY: clearing the mask.
                unsafe { layer.setMask(None) };
                *mask = None;
            }
            // Different radii: a shape of them.
            None => {
                set_corners(layer, 0.0, corner_mask(&raw), raw.continuous);
                layer.setMasksToBounds(false);
                let corners = Corners {
                    radii: raw.fit(size(px(w), px(h))),
                    reshape: false,
                    from: None,
                    moves: false,
                };
                let shape = shape_mask(mask, local, &corners);
                // SAFETY: a mask layer owned by the caller's `mask`.
                unsafe { layer.setMask(Some(&shape)) };
            }
        }
    });
}

fn shape_mask(
    slot: &mut Option<Retained<CAShapeLayer>>,
    rect: CGRect,
    corners: &Corners,
) -> Retained<CAShapeLayer> {
    let mask = slot.get_or_insert_with(CAShapeLayer::new).clone();
    mask.setFrame(rect);
    corners.shape(&mask, |r| rounded(rect, r));
    mask
}

/// What `layer` shows now, mid-animation included: its model before it is on
/// screen.
fn presented(layer: &CALayer) -> Retained<CALayer> {
    // SAFETY: the presentation copy is only read.
    unsafe { layer.presentationLayer() }.unwrap_or_else(|| layer.retain())
}

/// The corners a shared radius applies to (UIKit layers are y-down: min Y is
/// the top).
pub(crate) fn corner_mask(radii: &CornerRadii) -> CACornerMask {
    let all = [
        (radii.top_left, CACornerMask::LayerMinXMinYCorner),
        (radii.top_right, CACornerMask::LayerMaxXMinYCorner),
        (radii.bottom_right, CACornerMask::LayerMaxXMaxYCorner),
        (radii.bottom_left, CACornerMask::LayerMinXMaxYCorner),
    ];
    let rounded = all
        .iter()
        .filter(|(r, _)| r.0 > 0.0)
        .fold(CACornerMask::empty(), |m, &(_, c)| m | c);
    if rounded.is_empty() {
        CACornerMask::all()
    } else {
        rounded
    }
}

/// Corner radii of `layer` as Core Animation draws them (uniform radius,
/// masked corners, and continuous vs circular curve).
fn layer_radii(layer: &CALayer) -> CornerRadii {
    let r = px(layer.cornerRadius() as f32);
    let masked = layer.maskedCorners();
    let at = |corner: CACornerMask| if masked.contains(corner) { r } else { px(0.0) };
    CornerRadii {
        top_left: at(CACornerMask::LayerMinXMinYCorner),
        top_right: at(CACornerMask::LayerMaxXMinYCorner),
        bottom_right: at(CACornerMask::LayerMaxXMaxYCorner),
        bottom_left: at(CACornerMask::LayerMinXMaxYCorner),
        // SAFETY: an immutable Core Animation constant.
        continuous: *layer.cornerCurve() == *unsafe { kCACornerCurveContinuous },
    }
}

/// Temporary border swap for a `UIContextMenuInteraction` preview lift.
///
/// On iOS 26.1 (`_UIMagicMorphView`) and iOS 27.0 (`AnimationKit.MagicMorphLayer`),
/// UIKit copies the target view layer's own `borderWidth`/`borderColor` onto an
/// unrounded, unmasked layer during lift, rendering square hairline corners
/// around rounded previews. Moving that border onto a child `CAShapeLayer` for
/// the lift keeps `borderWidth` at `0` on the target layer without adding layer
/// or resize overhead to views outside context menus.
pub(crate) struct PreviewBorder {
    view: objc2::rc::Weak<UIView>,
    stroke: Retained<CAShapeLayer>,
    width: CGFloat,
    color: Option<Retained<objc2_core_graphics::CGColor>>,
}

impl PreviewBorder {
    /// Moves `view.layer()`'s rounded border onto a temporary `CAShapeLayer`
    /// stroke above normal subviews. Returns `None` for scroll views, square
    /// views, or views whose border is already drawn as a stroke.
    pub(crate) fn take(view: &UIView) -> Option<Self> {
        if view.downcast_ref::<objc2_ui_kit::UIScrollView>().is_some() {
            return None;
        }
        let layer = view.layer();
        let width = layer.borderWidth();
        let radius = layer.cornerRadius();
        if width <= 0.0 || radius <= 0.0 {
            return None;
        }
        let color = layer.borderColor();
        let bounds = view.bounds();
        let half = width / 2.0;
        let stroke = CAShapeLayer::new();
        stroke.setZPosition(IN_FRONT);
        stroke.setFillColor(None);
        stroke.setFrame(bounds);
        stroke.setLineWidth(width);
        stroke.setStrokeColor(color.as_deref());
        stroke.setPath(Some(&rounded(
            inset(bounds, half),
            layer_radii(&layer).inset(px(half as f32)),
        )));
        quiet(|| {
            layer.addSublayer(&stroke);
            layer.setBorderWidth(0.0);
            layer.setBorderColor(None);
        });
        Some(Self {
            view: objc2::rc::Weak::from_retained(&view.retain()),
            stroke,
            width,
            color,
        })
    }

    pub(crate) fn matches(&self, view: &UIView) -> bool {
        self.view
            .load()
            .is_some_and(|v| std::ptr::eq::<UIView>(&*v, view))
    }

    /// Removes the temporary stroke and restores the layer border unless a
    /// newer style update already wrote one while the menu was open.
    pub(crate) fn restore(self) {
        quiet(|| {
            self.stroke.removeFromSuperlayer();
            if let Some(view) = self.view.load() {
                let layer = view.layer();
                if layer.borderWidth() == 0.0 && layer.borderColor().is_none() {
                    layer.setBorderWidth(self.width);
                    layer.setBorderColor(self.color.as_deref());
                }
            }
        });
    }
}

/// The outline this module gave `view`, in its bounds: where its corners
/// differ, the path of its clip or fill layer; else the layer's own corners
/// (`set_corners`), only those its mask rounds.
pub(crate) fn outline(view: &UIView) -> Retained<UIBezierPath> {
    let layer = view.layer();
    // SAFETY: a snapshot of the sublayers, read on the main thread.
    let sublayers = unsafe { layer.sublayers() };
    let shaped = layer
        .mask()
        .into_iter()
        .chain(
            sublayers
                .iter()
                .flat_map(|s| s.to_vec())
                .filter(|l| l.zPosition() == BEHIND),
        )
        .find_map(|l| l.downcast::<CAShapeLayer>().ok()?.path());
    if let Some(path) = shaped {
        return UIBezierPath::bezierPathWithCGPath(&path);
    }
    UIBezierPath::bezierPathWithCGPath(&rounded(view.bounds(), layer_radii(&layer)))
}

/// Sets the corners of a layer that draws them itself: `r` on `corners`,
/// circular or continuous.
pub(crate) fn set_corners(layer: &CALayer, r: CGFloat, corners: CACornerMask, continuous: bool) {
    layer.setCornerRadius(r);
    layer.setMaskedCorners(corners);
    // SAFETY: immutable Core Animation constants.
    layer.setCornerCurve(unsafe {
        if continuous {
            kCACornerCurveContinuous
        } else {
            kCACornerCurveCircular
        }
    });
}

/// Leaves the corners of `layer` to a shape that draws or masks it, at once:
/// its own on their way would cut into that.
pub(crate) fn square(layer: &CALayer) {
    quiet(|| layer.setCornerRadius(0.0));
    layer.removeAnimationForKey(ns_string!("cornerRadius"));
}

fn ui_color(color: Color) -> Option<Retained<UIColor>> {
    if color.is_transparent() {
        return None;
    }
    let (r, g, b, a) = color.to_f64();
    Some(UIColor::colorWithRed_green_blue_alpha(r, g, b, a))
}

pub(crate) fn cg_color(color: Color) -> Option<Retained<CGColor>> {
    // SAFETY: the CGColor is retained for as long as the caller keeps it.
    ui_color(color).map(|c| unsafe { c.CGColor() })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nsh_core::{BoxShadow, Effects, Style, StyleValue};
    use nsh_platform_apple::canvas_image::bitmap_context;
    use objc2_core_graphics::CGBitmapContextGetData;

    use super::*;
    use crate::test_tree::{Alone, TestTree};

    #[test]
    fn scroll_masks_stay_in_the_viewport() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let viewport = CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 100.0));
        let host = UIView::initWithFrame(UIView::alloc(mtm), viewport);
        host.addSubview(&crate::native_view::scroll_view(mtm));
        let scroll = crate::mount::first_scroll_view(&host).unwrap();
        scroll.setFrame(viewport);
        scroll.setContentSize(CGSize::new(500.0, 500.0));
        let content = UIView::new(mtm);
        content.setFrame(CGRect::new(CGPoint::ZERO, scroll.contentSize()));
        content.setBackgroundColor(Some(&UIColor::blackColor()));
        scroll.addSubview(&content);

        // Render through the parent so Core Animation applies the scroll
        // layer's bounds origin, just as it does on screen.
        let sample = || {
            let cx = bitmap_context(100, 100).unwrap();
            host.layer().renderInContext(&cx);
            // SAFETY: the live bitmap has 100 tightly packed rows of BGRA.
            let pixels = unsafe {
                std::slice::from_raw_parts(
                    CGBitmapContextGetData(Some(&cx)).cast::<u8>(),
                    100 * 100 * 4,
                )
            };
            let alpha = |x: usize, y: usize| pixels[4 * ((99 - y) * 100 + x) + 3];
            [alpha(50, 50), alpha(50, 5), alpha(50, 94), alpha(5, 50)]
        };
        let scroll_to = |x, y| {
            let offset = CGPoint::new(x, y);
            scroll.setContentOffset(offset);
            assert_eq!(scroll.bounds().origin, offset);
            // A bitmap shows the model layer, not an implicit animation
            // that would leave the mask trailing the scroll on screen.
            let mask = scroll.layer().mask().unwrap();
            // SAFETY: a plain getter.
            assert!(unsafe { mask.animationForKey(ns_string!("position")) }.is_none());
            sample()
        };
        let mut style = Style::default();
        let mut decor = Decor::default();
        let mut set = |key, value| {
            style.set(key, StyleValue::Str(value)).unwrap();
            decor.apply(&scroll, Kind::Scroll, &style.view, Color::TRANSPARENT, mtm);
        };
        set(
            "maskImage",
            "linear-gradient(transparent, black 20%, black 80%, transparent)",
        );
        let fade @ [center, top, bottom, left] = sample();
        assert_eq!((center, left), (255, 255));
        assert!((1..100).contains(&top) && (1..100).contains(&bottom));
        assert_eq!(scroll_to(0.0, 200.0), fade);
        assert_eq!(scroll_to(-2.0, -2.0), fade);
        assert_eq!(scroll_to(200.0, 0.0), fade);

        set("clipPath", "inset(0 0 0 10px)");
        let clipped = [255, top, bottom, 0];
        assert_eq!(sample(), clipped);
        assert_eq!(scroll_to(100.0, 200.0), clipped);
        set("clipPath", "none");
        assert_eq!(sample(), fade);
        set("clipPath", "inset(0 0 0 10px)");
        set("maskImage", "none");
        assert_eq!(sample(), [255, 255, 255, 0]);
        assert_eq!(scroll_to(200.0, 0.0), [255, 255, 255, 0]);
        set("clipPath", "none");
        assert_eq!(sample(), [255; 4]);
    }

    fn mask_styles() -> [ViewStyle; 2] {
        let mut style = Style::default();
        [
            ("maskImage", "linear-gradient(black, transparent)"),
            ("clipPath", "inset(5px)"),
        ]
        .map(|(key, value)| {
            style.set(key, StyleValue::Str(value)).unwrap();
            style.view.clone()
        })
    }

    #[test]
    fn scroll_masks_resize_without_animating_the_scroll_offset() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let tree = TestTree::new();
        for style in mask_styles() {
            let scroll = crate::native_view::scroll_view(mtm);
            tree.hold(&scroll.layer());
            scroll.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 100.0)));
            scroll.setContentSize(CGSize::new(100.0, 500.0));
            let mut decor = Decor::default();
            decor.apply(&scroll, Kind::Scroll, &style, Color::TRANSPARENT, mtm);

            scroll.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 160.0)));
            let key = ns_string!("bounds.size");
            let resize = CABasicAnimation::animationWithKeyPath(Some(key));
            resize.setDuration(100.0);
            scroll.layer().addAnimation_forKey(&resize, Some(key));
            decor.apply_along(&scroll, Kind::Scroll, &style, Color::TRANSPARENT, mtm);
            scroll.setContentOffset(CGPoint::new(0.0, 200.0));

            // A non-additive position animation would pin the mask to
            // its pre-scroll position until the resize finished.
            let mask = scroll.layer().mask().unwrap();
            // SAFETY: a plain getter.
            let animates = |key| unsafe { mask.animationForKey(key) }.is_some();
            assert!(!animates(ns_string!("position")));
            assert!(animates(ns_string!("bounds")));
            if style.clip_path().is_some() {
                assert!(animates(ns_string!("path")));
                assert_eq!(mask.mask().unwrap().position(), CGPoint::ZERO);
            }
            assert_eq!(mask.position(), CGPoint::new(0.0, 200.0));
        }
    }

    #[test]
    fn a_keyboard_pan_does_not_change_a_views_mask_origin() {
        // SAFETY: the view lives on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = UIView::new(mtm);
        view.setBounds(CGRect::new(
            CGPoint::new(0.0, 40.0),
            CGSize::new(100.0, 100.0),
        ));
        let mut decor = Decor::default();
        for style in mask_styles() {
            decor.apply(&view, Kind::View, &style, Color::TRANSPARENT, mtm);
            assert_eq!(view.layer().mask().unwrap().frame().origin, CGPoint::ZERO);
        }
    }

    #[test]
    fn scrolling_leaves_an_externally_attached_mask_alone() {
        // SAFETY: the view and mask live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let scroll = crate::native_view::scroll_view(mtm);
        scroll.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 100.0)));
        scroll.setContentSize(CGSize::new(100.0, 400.0));
        let foreign = CALayer::new();
        foreign.setName(Some(ns_string!("nsh.scrollMask")));
        foreign.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 100.0)));
        let before = foreign.position();
        assert_eq!(foreign.anchorPoint(), CGPoint::new(0.5, 0.5));
        // SAFETY: the scroll layer owns this foreign mask.
        unsafe { scroll.layer().setMask(Some(&foreign)) };
        // Restyling without an NSH mask must keep the host-attached mask intact.
        let mut decor = Decor::default();
        decor.apply(
            &scroll,
            Kind::Scroll,
            &Style::default().view,
            Color::TRANSPARENT,
            mtm,
        );
        assert!(
            scroll
                .layer()
                .mask()
                .is_some_and(|m| Retained::as_ptr(&m) == Retained::as_ptr(&foreign))
        );
        scroll.setContentOffset(CGPoint::new(0.0, 200.0));
        assert_eq!(foreign.position(), before);
        assert_eq!(foreign.frame().origin, CGPoint::ZERO);
    }

    #[test]
    fn clearing_scroll_mask_style_drops_ownership_even_behind_a_foreign_mask() {
        // SAFETY: the views and layers live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let scroll = crate::native_view::scroll_view(mtm);
        scroll.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 100.0)));
        scroll.setContentSize(CGSize::new(100.0, 400.0));
        let mut decor = Decor::default();
        let masked = mask_styles().into_iter().next().unwrap();
        decor.apply(&scroll, Kind::Scroll, &masked, Color::TRANSPARENT, mtm);
        let former = scroll.layer().mask().unwrap();
        // Host swaps in its own mask while NSH still has maskImage, then NSH clears maskImage.
        let foreign = CALayer::new();
        // SAFETY: the scroll layer owns this foreign mask.
        unsafe { scroll.layer().setMask(Some(&foreign)) };
        decor.apply(
            &scroll,
            Kind::Scroll,
            &Style::default().view,
            Color::TRANSPARENT,
            mtm,
        );
        // Host restores the former mask later: NSH must no longer treat it as owned.
        // SAFETY: the scroll layer owns this restored mask.
        unsafe { scroll.layer().setMask(Some(&former)) };
        let before = former.position();
        scroll.setContentOffset(CGPoint::new(0.0, 120.0));
        assert_eq!(former.position(), before);
    }

    #[test]
    fn animated_bounds_origin_is_mirrored_onto_the_scroll_mask() {
        // SAFETY: the view and layers live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let scroll = crate::native_view::scroll_view(mtm);
        let tree = TestTree::new();
        tree.hold(&scroll.layer());
        scroll.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 200.0)));
        scroll.setContentSize(CGSize::new(100.0, 600.0));
        let mut decor = Decor::default();
        let [masked, both] = mask_styles();
        decor.apply(&scroll, Kind::Scroll, &masked, Color::TRANSPARENT, mtm);
        let mask = scroll.layer().mask().unwrap();

        // Simulate UIKit's additive `bounds.origin` animation (as installed by
        // keyboard avoidance inside `UIView::animateWithDuration`).
        let key = ns_string!("bounds.origin");
        let anim = CABasicAnimation::animationWithKeyPath(Some(key));
        anim.setDuration(100.0);
        anim.setAdditive(true);
        scroll.layer().addAnimation_forKey(&anim, Some(key));
        scroll.setContentOffset(CGPoint::new(0.0, 80.0));
        let mirrored = |layer: &CALayer| {
            // SAFETY: plain Core Animation getter.
            unsafe { layer.animationForKey(ns_string!("position")) }
                .and_then(|a| a.downcast::<CABasicAnimation>().ok())
        };
        let pos = mirrored(&mask).expect("mask mirrors the running bounds.origin animation");
        assert!(pos.isAdditive());
        assert_eq!(pos.duration(), 100.0);
        assert_eq!(mask.position(), CGPoint::new(0.0, 80.0));

        // Retiming `bounds.origin` (as `KeyboardMotion::aligned` does) updates the mirror.
        let retimed = CABasicAnimation::animationWithKeyPath(Some(key));
        retimed.setDuration(100.0);
        retimed.setAdditive(true);
        let begin = CACurrentMediaTime() + 50.0;
        retimed.setBeginTime(begin);
        scroll.layer().addAnimation_forKey(&retimed, Some(key));
        crate::native_view::sync_scroll_mask(&scroll);
        assert_eq!(mirrored(&mask).unwrap().beginTime(), begin);

        // Swapping the outer mask mid-animation (adding `clipPath`) carries the mirror
        // over to the new outer clip and clears the old mirror from the now-nested gradient.
        decor.apply(&scroll, Kind::Scroll, &both, Color::TRANSPARENT, mtm);
        let swapped = scroll.layer().mask().unwrap();
        assert_ne!(Retained::as_ptr(&swapped), Retained::as_ptr(&mask));
        let swapped_pos = mirrored(&swapped).expect("swapped outer mask inherits mirror");
        assert!(swapped_pos.isAdditive());
        assert_eq!(swapped_pos.beginTime(), begin);
        assert_eq!(swapped.position(), CGPoint::new(0.0, 80.0));
        assert!(mirrored(&swapped.mask().unwrap()).is_none());

        // A concurrent animated resize (`apply_along`) must keep the mirrored additive
        // position animation intact instead of replacing it with a non-additive one.
        scroll.setBounds(CGRect::new(
            CGPoint::new(0.0, 80.0),
            CGSize::new(100.0, 240.0),
        ));
        let resize_key = ns_string!("bounds.size");
        let resize = CABasicAnimation::animationWithKeyPath(Some(resize_key));
        resize.setDuration(100.0);
        scroll
            .layer()
            .addAnimation_forKey(&resize, Some(resize_key));
        decor.apply_along(&scroll, Kind::Scroll, &both, Color::TRANSPARENT, mtm);
        let after_resize = mirrored(&swapped).expect("mirror survives resize");
        assert!(after_resize.isAdditive());
        assert_eq!(after_resize.beginTime(), begin);

        // Cancelling all animations on the scroll layer (as removal cancellation does)
        // clears the mirrored animation when synchronized.
        scroll.layer().removeAllAnimations();
        crate::native_view::sync_scroll_mask(&scroll);
        assert!(mirrored(&swapped).is_none());
        assert_eq!(swapped.position(), CGPoint::new(0.0, 80.0));

        // Once the origin animation is gone, an immediate scroll keeps no mirrored animation.
        scroll.setContentOffset(CGPoint::new(0.0, 140.0));
        assert!(mirrored(&swapped).is_none());
        assert_eq!(swapped.position(), CGPoint::new(0.0, 140.0));
    }

    fn size_of(value: &AnyObject, key: &NSString) -> CGSize {
        if key.to_string() == "bounds" {
            // SAFETY: `bounds` is an NSValue of a CGRect.
            let rect: CGRect = unsafe { msg_send![value, CGRectValue] };
            rect.size
        } else {
            // SAFETY: the other keys checked here are CGPaths.
            let path: &CGPath = unsafe { &*(value as *const AnyObject).cast::<CGPath>() };
            CGPath::bounding_box(Some(path)).size
        }
    }

    /// The newest animation of a frame, whatever the order and the begin
    /// times: one that joins the keyboard's motion begins before the one it
    /// interrupts.
    #[test]
    fn the_newest_frame_animation_is_the_one_added_last() {
        let layer = CALayer::new();
        let tree = TestTree::new();
        tree.hold(&layer);
        let add = |key: &NSString, damping: f64, date: &dyn Fn(&CASpringAnimation)| {
            let a = CASpringAnimation::animationWithKeyPath(Some(ns_string!("bounds.size")));
            a.setDamping(damping);
            a.setDuration(100.0);
            date(&a);
            layer.addAnimation_forKey(&a, Some(key));
        };
        let newest = || {
            let a = frame_animation(&layer).expect("an animation");
            a.downcast::<CASpringAnimation>()
                .expect("a spring")
                .damping()
        };
        let now = CACurrentMediaTime();
        CATransaction::begin();
        add(ns_string!("bounds.size-2"), 2.0, &|a| {
            a.setBeginTime(now - 0.1)
        });
        add(ns_string!("bounds.size"), 1.0, &|a| {
            a.setBeginTime(now - 0.4)
        });
        assert_eq!(newest(), 2.0);
        add(ns_string!("bounds.size-3"), 3.0, &|a| {
            dated_back(a, now - 0.6, now)
        });
        add(ns_string!("position"), 1.0, &|a| a.setBeginTime(now - 0.4));
        assert_eq!(newest(), 3.0);
        add(ns_string!("bounds.size-4"), 4.0, &|_| {});
        assert_eq!(newest(), 4.0);
        CATransaction::commit();
    }

    /// A box can get smaller than its corners, and larger again. Its layer
    /// kept the radius, and Core Animation drew an eye instead of a pill.
    #[test]
    fn the_corners_of_a_box_shrink_with_it() {
        // SAFETY: the view and its layer live on this test thread alone, in
        // no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = UIView::new(mtm);
        let mut style = Style::default();
        style.set("borderRadius", StyleValue::Number(14.0)).unwrap();
        let mut decor = Decor::default();
        decor.apply(&view, Kind::View, &style.view, Color::TRANSPARENT, mtm);
        for (height, radius) in [
            (100.0, 14.0),
            (16.0, 8.0),
            (0.0, 0.0),
            (28.0, 14.0),
            (20.0, 10.0),
            (60.0, 14.0),
        ] {
            view.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(200.0, height)));
            // As `MountItem::Layout` does.
            if decor.sized(size(px(200.0), px(height as f32))) {
                decor.apply(&view, Kind::View, &style.view, Color::TRANSPARENT, mtm);
            }
            assert_eq!(
                view.layer().cornerRadius(),
                radius,
                "at a height of {height}"
            );
        }
        assert!(
            !decor.sized(size(px(200.0), px(80.0))),
            "a box with room for its corners is not shaped again"
        );
    }

    /// Once a layout animation resized a view (UIKit's spring on its own
    /// layer's frame), what is drawn at its size moves with it: the box
    /// shadow and its mask start from the old size on that spring. They
    /// took the new size at once, so a `0 1px 0` shadow drew a line where
    /// the view would end while it was still growing into it (a shared
    /// element opening, a row of tiles turning into a column).
    #[test]
    fn a_box_shadow_moves_with_a_resize_uikit_animates() {
        // SAFETY: the view and its layers live on this test thread alone,
        // in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = UIView::new(mtm);
        let tree = TestTree::new();
        tree.hold(&view.layer());
        let (old, new) = (CGSize::new(80.0, 64.0), CGSize::new(368.0, 160.0));
        view.setBounds(CGRect::new(CGPoint::ZERO, old));
        let style = ViewStyle {
            effects: Some(Arc::new(Effects {
                box_shadows: vec![BoxShadow {
                    offset_y: px(1.0),
                    color: Color::rgba(0, 0, 0, 20),
                    ..BoxShadow::default()
                }],
                ..Effects::default()
            })),
            ..ViewStyle::default()
        };
        let mut decor = Decor::default();
        decor.apply(&view, Kind::View, &style, Color::TRANSPARENT, mtm);

        // What a layout animation leaves: the new size, and UIKit's spring
        // (an additive one, as UIKit's are) on the layer's frame.
        view.setBounds(CGRect::new(CGPoint::ZERO, new));
        let spring = CASpringAnimation::animationWithKeyPath(Some(ns_string!("bounds.size")));
        spring.setStiffness(380.0);
        spring.setDamping(39.0);
        spring.setDuration(100.0);
        spring.setAdditive(true);
        view.layer()
            .addAnimation_forKey(&spring, Some(ns_string!("bounds.size")));
        decor.apply_along(&view, Kind::View, &style, Color::TRANSPARENT, mtm);

        // SAFETY: a plain getter.
        let shadow = unsafe { view.layer().sublayers() }
            .into_iter()
            .flat_map(|s| s.to_vec())
            .find(|l| l.shadowOpacity() > 0.0)
            .expect("a shadow layer");
        assert_eq!(shadow.bounds().size, new);
        let mask = shadow.mask().expect("the shadow's mask");
        for (layer, key) in [
            (&*shadow, ns_string!("shadowPath")),
            (&*shadow, ns_string!("bounds")),
            (&*mask, ns_string!("path")),
        ] {
            // SAFETY: a plain getter.
            let a = unsafe { layer.animationForKey(key) }
                .and_then(|a| a.downcast::<CASpringAnimation>().ok())
                .unwrap_or_else(|| panic!("{key} moves with the view on its spring"));
            assert_eq!(
                (a.stiffness(), a.damping(), a.duration()),
                (spring.stiffness(), spring.damping(), spring.duration()),
                "{key}: the view's spring"
            );
            assert!(!a.isAdditive(), "{key}: from one value to the other");
            let (from, to) = (a.fromValue(), a.toValue());
            let (from, to) = (from.expect("from"), to.expect("to"));
            // The mask's path is the area around the box, out to the
            // shadow's reach (its offset and 4 points on each side).
            let reach = |s: CGSize| CGSize::new(s.width + 10.0, s.height + 10.0);
            let (old, new) = if key.to_string() == "path" {
                (reach(old), reach(new))
            } else {
                (old, new)
            };
            assert_eq!(size_of(&from, key), old, "{key} starts at the old size");
            assert_eq!(size_of(&to, key), new, "{key} ends at the new size");
            assert_eq!(a.initialVelocity(), 0.0, "{key} starts from rest");
            // As if it had been under way for a while, on a spring so soft
            // that a busy machine still finds it moving.
            // SAFETY: CAAnimation conforms to NSCopying; the copy is ours.
            let a: Retained<CASpringAnimation> = unsafe { msg_send![&*a, copy] };
            a.setStiffness(0.05);
            a.setDamping(0.44);
            a.setDuration(100.0);
            a.setBeginTime(CACurrentMediaTime() - 4.0);
            layer.addAnimation_forKey(&a, Some(key));
        }

        // Sent back midway, the view goes on at its speed (UIKit's springs
        // add up), and what is drawn at its size with it.
        view.setBounds(CGRect::new(CGPoint::ZERO, old));
        view.layer()
            .addAnimation_forKey(&spring, Some(ns_string!("bounds.size-2")));
        // The interrupted one runs on, listed after the new one as UIKit's.
        // SAFETY: CAAnimation conforms to NSCopying; the copy is ours.
        let under_way: Retained<CASpringAnimation> = unsafe { msg_send![&*spring, copy] };
        under_way.setBeginTime(CACurrentMediaTime() - 0.4);
        under_way.setDuration(100.0);
        view.layer()
            .removeAnimationForKey(ns_string!("bounds.size"));
        view.layer()
            .addAnimation_forKey(&under_way, Some(ns_string!("bounds.size")));
        decor.apply_along(&view, Kind::View, &style, Color::TRANSPARENT, mtm);
        for (layer, key) in [
            (&*shadow, ns_string!("shadowPath")),
            (&*shadow, ns_string!("bounds")),
            (&*mask, ns_string!("path")),
        ] {
            // SAFETY: a plain getter.
            let a = unsafe { layer.animationForKey(key) }
                .and_then(|a| a.downcast::<CASpringAnimation>().ok())
                .unwrap_or_else(|| panic!("{key} moves back on the view's spring"));
            let v = a.initialVelocity();
            assert!(
                (-10.0..-0.005).contains(&v),
                "{key} goes on where it went: {v}"
            );
        }
    }

    /// The layer of `gradient` in a view of the first of `sizes` that a UIKit
    /// animation resizes to the next, which one to the size after that
    /// interrupts.
    fn gradient_resized_along(
        gradient: &str,
        sizes: &[(CGFloat, CGFloat)],
        restyled: Option<&str>,
        tree: &TestTree,
        mtm: MainThreadMarker,
    ) -> Retained<CALayer> {
        let view = UIView::new(mtm);
        tree.hold(&view.layer());
        let resize = |(w, h)| view.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(w, h)));
        let mut style = Style::default();
        style
            .set("backgroundImage", StyleValue::Str(gradient))
            .unwrap();
        let mut decor = Decor::default();
        resize(sizes[0]);
        decor.apply(&view, Kind::View, &style.view, Color::TRANSPARENT, mtm);

        let key = ns_string!("bounds.size");
        let animation = CABasicAnimation::animationWithKeyPath(Some(key));
        animation.setDuration(100.0);
        for &size in &sizes[1..] {
            resize(size);
            view.layer().addAnimation_forKey(&animation, Some(key));
            decor.apply_along(&view, Kind::View, &style.view, Color::TRANSPARENT, mtm);
        }
        if let Some(gradient) = restyled {
            style
                .set("backgroundImage", StyleValue::Str(gradient))
                .unwrap();
            decor.apply(&view, Kind::View, &style.view, Color::TRANSPARENT, mtm);
        }
        // SAFETY: a plain getter.
        let layers = unsafe { view.layer().sublayers() };
        layers.and_then(|l| l.firstObject()).expect("its layer")
    }

    #[test]
    fn a_gradient_s_picture_moves_with_a_resize_uikit_animates() {
        // SAFETY: the views and their layers live on this test thread alone,
        // in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let tree = TestTree::new();
        // Upward, where no sine rounds the sizes.
        let stripes = "repeating-linear-gradient(0deg, red 0 20%, blue 20% 40%)";
        for (gradient, restyled) in [
            (stripes, None),
            // Over 100 points this has colors enough, and no picture yet.
            ("linear-gradient(0deg, red 0px, blue 1px, white 100%)", None),
            // The picture comes in the middle of the resize.
            ("linear-gradient(90deg, red, blue)", Some(stripes)),
        ] {
            let sizes = [(600.0, 100.0), (40.0, 400.0)];
            let gradient = gradient_resized_along(gradient, &sizes, restyled, &tree, mtm);
            // SAFETY: a plain getter.
            let picture = unsafe { gradient.sublayers() }.and_then(|l| l.firstObject());
            let picture = picture.expect("its picture");
            let ends = |key: &NSString| {
                // SAFETY: a plain getter.
                let animation = unsafe { picture.animationForKey(key) }?;
                let animation = animation.downcast::<CABasicAnimation>().ok()?;
                let value = |v: Retained<AnyObject>| v.downcast::<NSValue>().ok();
                Some([
                    animation.fromValue().and_then(value)?,
                    animation.toValue().and_then(value)?,
                ])
            };
            let sizes = ends(ns_string!("bounds")).expect("a new size");
            // SAFETY: rectangles.
            let sizes = sizes.map(|v| unsafe { v.CGRectValue() }.size);
            assert_eq!(sizes, [CGSize::new(100.0, 600.0), CGSize::new(400.0, 40.0)]);
            let places = ends(ns_string!("position")).expect("a new place");
            // SAFETY: points.
            let places = places.map(|v| unsafe { v.CGPointValue() });
            assert_eq!(
                places,
                [CGPoint::new(300.0, 50.0), CGPoint::new(20.0, 200.0)]
            );
        }
    }

    #[test]
    fn a_gradient_s_ends_move_with_a_resize_unless_its_edge_changes() {
        // SAFETY: the views and their layers live on this test thread alone,
        // in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let tree = TestTree::new();
        // One point is an edge over the last of these alone.
        let sizes = [(8.0, 8.0), (100.0, 50.0), (400.0, 40.0)];
        let back = [sizes[2], sizes[1]];
        let (soft, edge) = ("red, blue", "red 50%, blue 50%");
        let point = "red 0px, blue 1px";
        for (stops, sizes, restyled, moves) in [
            (soft, &sizes[..], None, true),
            (edge, &sizes, None, true),
            (point, &sizes[..2], None, true),
            (point, &sizes[1..], None, false),
            // In the middle of a resize that moves them.
            (point, &sizes, None, false),
            (point, &back, None, false),
            (soft, &sizes, Some("red, green"), true),
            (soft, &sizes, Some(edge), false),
            (edge, &sizes, Some(soft), false),
            (edge, &sizes, Some("red 20%, blue 20%"), false),
        ] {
            let gradient = |stops: &str| format!("linear-gradient(45deg, {stops})");
            let (first, second) = (gradient(stops), restyled.map(gradient));
            let layer = gradient_resized_along(&first, sizes, second.as_deref(), &tree, mtm);
            for key in [ns_string!("startPoint"), ns_string!("endPoint")] {
                // SAFETY: a plain getter.
                let animation = unsafe { layer.animationForKey(key) };
                assert_eq!(
                    animation.is_some(),
                    moves,
                    "{stops}, {restyled:?} {sizes:?}: {key}"
                );
            }
        }
    }

    /// An image whose corners differ is cut to its shape by a mask, which
    /// moves with a resize UIKit animates as the image does. It took the new
    /// size at once and cut off a part of an image that was still shrinking.
    #[test]
    fn the_corners_of_an_image_move_with_a_resize_uikit_animates() {
        // SAFETY: the view and its layers live on this test thread alone,
        // in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = UIView::new(mtm);
        let tree = TestTree::new();
        tree.hold(&view.layer());
        let (old, new) = (CGSize::new(200.0, 160.0), CGSize::new(200.0, 80.0));
        view.setBounds(CGRect::new(CGPoint::ZERO, old));
        let mut style = Style::default();
        style.set("borderRadius", StyleValue::Number(24.0)).unwrap();
        style
            .set("borderBottomRightRadius", StyleValue::Number(4.0))
            .unwrap();
        let mut decor = Decor::for_image();
        decor.apply(&view, Kind::Image, &style.view, Color::TRANSPARENT, mtm);

        view.setBounds(CGRect::new(CGPoint::ZERO, new));
        let key = ns_string!("bounds.size");
        let resize = CABasicAnimation::animationWithKeyPath(Some(key));
        resize.setDuration(100.0);
        view.layer().addAnimation_forKey(&resize, Some(key));
        decor.apply_along(&view, Kind::Image, &style.view, Color::TRANSPARENT, mtm);

        let image = decor.image.as_ref().expect("the image");
        let mask = image.mask().expect("the image's mask");
        for (layer, key) in [
            (&**image, ns_string!("bounds")),
            (&*mask, ns_string!("path")),
        ] {
            // SAFETY: a plain getter.
            let a = unsafe { layer.animationForKey(key) }
                .and_then(|a| a.downcast::<CABasicAnimation>().ok())
                .unwrap_or_else(|| panic!("{key} moves with the view"));
            let (from, to) = (a.fromValue(), a.toValue());
            let (from, to) = (from.expect("from"), to.expect("to"));
            assert_eq!(size_of(&from, key), old, "{key} starts at the old size");
            assert_eq!(size_of(&to, key), new, "{key} ends at the new size");
        }
    }

    /// The outlines of a collapsed box leave out the curves of its corners
    /// and the inner edge of its border, which have no length there. Core
    /// Animation cannot move an outline to one with other segments: a row
    /// with a line below was filled with the line's color as it collapsed.
    #[test]
    fn a_box_that_collapses_keeps_its_shape() {
        // SAFETY: the view and its layers live on this test thread alone,
        // in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        // To its line below, or to nothing.
        for line in [4.0, 0.0] {
            let view = UIView::new(mtm);
            let tree = TestTree::new();
            tree.hold(&view.layer());
            let mut style = Style::default();
            style.set("borderRadius", StyleValue::Number(12.0)).unwrap();
            style
                .set("borderBottomWidth", StyleValue::Number(line))
                .unwrap();
            style.view.effects = Some(Arc::new(Effects {
                box_shadows: vec![BoxShadow {
                    blur: px(12.0),
                    color: Color::rgba(0, 0, 0, 80),
                    ..BoxShadow::default()
                }],
                ..Effects::default()
            }));
            let size = |height| CGRect::new(CGPoint::ZERO, CGSize::new(200.0, height));
            view.setBounds(size(160.0));
            let mut decor = Decor::default();
            decor.apply(&view, Kind::View, &style.view, Color::TRANSPARENT, mtm);

            // Shut, then open again from about halfway: the box goes on
            // shutting for as long as a busy machine takes to get there.
            let mut shutting = None;
            for (key, height) in [
                (ns_string!("bounds.size"), f64::from(line)),
                (ns_string!("bounds.size-2"), 160.0),
            ] {
                let old = |now: f64| match shutting {
                    None => 160.0,
                    Some(begin) => 160.0 + (f64::from(line) - 160.0) * (now - begin) / 100.0,
                };
                let earliest = CACurrentMediaTime();
                view.setBounds(size(height));
                let resize =
                    CABasicAnimation::animationWithKeyPath(Some(ns_string!("bounds.size")));
                resize.setDuration(100.0);
                let begin = CACurrentMediaTime() - 50.0;
                resize.setBeginTime(begin);
                view.layer().addAnimation_forKey(&resize, Some(key));
                decor.apply_along(&view, Kind::View, &style.view, Color::TRANSPARENT, mtm);
                // It only shrinks until then.
                let old = old(CACurrentMediaTime()) - 1.0..=old(earliest) + 1.0;
                shutting = Some(begin);

                // SAFETY: a plain getter.
                let layers = unsafe { view.layer().sublayers() }
                    .expect("layers")
                    .to_vec();
                let shadow = layers.iter().find(|l| l.shadowOpacity() > 0.0).unwrap();
                let mask = shadow.mask().expect("the shadow's mask");
                let mut outlines = vec![
                    (&*mask, ns_string!("path")),
                    (&**shadow, ns_string!("shadowPath")),
                ];
                outlines.extend(decor.ring.iter().map(|r| (&***r, ns_string!("path"))));
                assert_eq!(outlines.len(), if line > 0.0 { 3 } else { 2 });
                for (i, (layer, key)) in outlines.into_iter().enumerate() {
                    // SAFETY: a plain getter.
                    let a = unsafe { layer.animationForKey(key) }
                        .and_then(|a| a.downcast::<CABasicAnimation>().ok())
                        .unwrap_or_else(|| panic!("{key} moves with the view"));
                    let (from, to) = (a.fromValue().expect("from"), a.toValue().expect("to"));
                    // The mask's path is the area around the box.
                    if i > 0 {
                        let start = size_of(&from, key).height;
                        assert!(old.contains(&start), "{key} starts at {start}, not {old:?}");
                        assert_eq!(size_of(&to, key).height, height, "{key}");
                    }
                    // Outlines with every segment are the same once more.
                    let again = crate::interaction::between(from.clone(), to.clone());
                    let path = crate::spring::foundation;
                    assert!(
                        path(&again.0) == path(&from) && path(&again.1) == path(&to),
                        "{key} goes between outlines with other segments"
                    );
                }
                CATransaction::flush();
            }
        }
    }

    /// A style with `radii` (top left, top right, bottom right, bottom left).
    fn rounded_style(radii: [f32; 4], background: Color) -> ViewStyle {
        let [a, b, c, d] = radii.map(|r| Some(px(r)));
        ViewStyle {
            background_color: background,
            corner_radius: nsh_core::geometry::Corners {
                top_left: a,
                top_right: b,
                bottom_right: c,
                bottom_left: d,
            },
            ..ViewStyle::default()
        }
    }

    /// Restyles `view` in a transition that begins after `delay` milliseconds
    /// and is so long that it is under way for the whole test.
    fn restyle(
        decor: &mut Decor,
        view: &UIView,
        kind: Kind,
        style: &ViewStyle,
        delay: f32,
        mtm: MainThreadMarker,
    ) {
        let mut t = nsh_core::Transition::default();
        t.duration = 100_000.0;
        t.delay = delay;
        crate::interaction::transition(view, &t, |shown| {
            decor.apply_animated(view, shown, kind, style, style.background_color, || {}, mtm);
        });
    }

    /// Where the running animation of `layer`'s `key` begins and ends.
    fn ends_of(layer: &CALayer, key: &NSString) -> Option<[Retained<AnyObject>; 2]> {
        // SAFETY: a plain getter.
        let a = unsafe { layer.animationForKey(key) }?;
        let a = a.downcast::<CABasicAnimation>().ok()?;
        Some([a.fromValue()?, a.toValue()?])
    }

    /// Whether the shape `layer` goes from one outline to the other.
    fn goes(layer: &CAShapeLayer, from: &CGPath, to: &CGPath) -> bool {
        let object = |p: &CGPath| {
            // SAFETY: a path is an Objective-C object.
            unsafe { Retained::retain(std::ptr::from_ref(p).cast_mut().cast::<AnyObject>()) }
                .expect("a path")
        };
        let (from, to) = crate::interaction::between(object(from), object(to));
        let path = crate::spring::foundation;
        ends_of(layer, ns_string!("path"))
            .is_some_and(|[a, b]| path(&a) == path(&from) && path(&b) == path(&to))
    }

    /// One radius on all corners or on some is the layer's own, and its
    /// `maskedCorners` change at once. So shapes show a transition that
    /// changes which corners are round, or that goes from or to corners of
    /// different radii, and the layer draws its own again once they are there.
    #[test]
    fn corners_that_change_move_in_a_transition() {
        // SAFETY: the views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let local = CGRect::new(CGPoint::ZERO, CGSize::new(200.0, 100.0));
        let (top, all, bottom, none) = (
            [20.0, 20.0, 0.0, 0.0],
            [20.0; 4],
            [0.0, 0.0, 20.0, 20.0],
            [0.0; 4],
        );
        let (odd, other) = ([30.0, 30.0, 10.0, 10.0], [10.0, 10.0, 30.0, 30.0]);
        for (from, to, by_shapes) in [
            (top, all, true),
            (top, bottom, true),
            (top, none, true),
            (odd, other, true),
            (odd, all, true),
            (all, odd, true),
            (none, odd, true),
            (none, top, false),
            (all, none, false),
        ] {
            for (kind, clips) in [
                (Kind::View, false),
                (Kind::View, true),
                (Kind::Image, false),
            ] {
                let case = format!("{from:?} to {to:?}, clips {clips}");
                let view = UIView::new(mtm);
                let tree = TestTree::new();
                tree.hold(&view.layer());
                view.setBounds(local);
                let style = |radii| ViewStyle {
                    overflow_hidden: clips,
                    ..rounded_style(radii, Color::BLACK)
                };
                let (old, new) = (style(from), style(to));
                let mut decor = match kind {
                    Kind::Image => Decor::for_image(),
                    _ => Decor::default(),
                };
                decor.apply(&view, kind, &old, Color::BLACK, mtm);
                CATransaction::flush();
                let _alone = Alone::new();
                restyle(&mut decor, &view, kind, &new, 0.0, mtm);

                let radius = ends_of(&view.layer(), ns_string!("cornerRadius"));
                assert_eq!(radius.is_some(), !by_shapes, "{case}: the layer's own");
                let shapes: Vec<_> = decor.shapes().collect();
                // A box that clips needs the one that masks it, an image one
                // for itself and one for its background.
                let count = match (by_shapes, kind) {
                    (false, _) => 0,
                    (true, Kind::Image) => 2,
                    (true, _) => 1,
                };
                assert_eq!(shapes.len(), count, "{case}");
                let outline = |radii| rounded(local, style(radii).radii());
                for shape in &shapes {
                    assert!(goes(shape, &outline(from), &outline(to)), "{case}");
                }

                // There, the layer draws one radius itself.
                for shape in shapes {
                    shape.removeAllAnimations();
                }
                decor.apply(&view, kind, &new, Color::BLACK, mtm);
                if to != odd && to != other {
                    assert_eq!(decor.shapes().count(), 0, "{case}: no shapes at rest");
                    assert_eq!(layer_radii(&view.layer()), new.radii(), "{case}");
                }
            }
        }
    }

    /// Another change on the way starts from the outline that shows then, and
    /// the shapes stay until it has arrived.
    #[test]
    fn corners_on_their_way_turn_around() {
        // SAFETY: the view lives on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (top, all) = ([20.0, 20.0, 0.0, 0.0], [20.0; 4]);
        let local = CGRect::new(CGPoint::ZERO, CGSize::new(200.0, 100.0));
        let view = UIView::new(mtm);
        let tree = TestTree::new();
        tree.hold(&view.layer());
        view.setBounds(local);
        let [top, all] = [top, all].map(|radii| rounded_style(radii, Color::BLACK));
        let mut decor = Decor::default();
        decor.apply(&view, Kind::View, &top, Color::BLACK, mtm);
        CATransaction::flush();
        let _alone = Alone::new();
        restyle(&mut decor, &view, Kind::View, &all, 0.0, mtm);
        let fill = decor.fill.clone().expect("a shape");
        restyle(&mut decor, &view, Kind::View, &top, 0.0, mtm);
        // The end of the first transition.
        decor.apply(&view, Kind::View, &top, Color::BLACK, mtm);
        assert_eq!(decor.fill.as_ref(), Some(&fill), "the same shape");
        // It had not left the outline it began at, so it stays there.
        let outline = |style: &ViewStyle| rounded(local, style.radii());
        let path = fill.path().expect("a path");
        assert!(CGPath::equal_to_path(Some(&path), Some(&outline(&top))));

        // Under way, the shapes stay as it ends.
        restyle(&mut decor, &view, Kind::View, &all, 0.0, mtm);
        decor.apply(&view, Kind::View, &all, Color::BLACK, mtm);
        assert!(decor.fill.is_some());
        assert!(goes(&fill, &outline(&top), &outline(&all)));
    }

    /// Until a transition's delay has passed, its shapes show what it starts
    /// from, a resize in between included.
    #[test]
    fn corners_wait_for_the_delay_of_their_transition() {
        // SAFETY: the view lives on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let sized = |height| CGRect::new(CGPoint::ZERO, CGSize::new(200.0, height));
        let view = UIView::new(mtm);
        let tree = TestTree::new();
        tree.hold(&view.layer());
        view.setBounds(sized(100.0));
        let (red, blue) = (Color(0xff00_00ff), Color(0x0000_ffff));
        let (top, all) = ([20.0, 20.0, 0.0, 0.0], [20.0; 4]);
        let (old, new) = (rounded_style(top, red), rounded_style(all, blue));
        let mut decor = Decor::default();
        decor.apply(&view, Kind::View, &old, red, mtm);
        CATransaction::flush();
        let _alone = Alone::new();
        restyle(&mut decor, &view, Kind::View, &new, 50_000.0, mtm);
        let fill = decor.fill.clone().expect("a shape");
        for key in ["path", "fillColor"] {
            // SAFETY: a plain getter.
            let a = unsafe { fill.animationForKey(&NSString::from_str(key)) };
            let a = a.unwrap_or_else(|| panic!("{key} moves"));
            assert!(a.beginTime() > CACurrentMediaTime(), "{key} waits");
            // SAFETY: an immutable Core Animation constant.
            let backwards = unsafe { objc2_quartz_core::kCAFillModeBackwards };
            assert_eq!(&*a.fillMode(), backwards, "{key} shows its start");
        }

        view.setBounds(sized(300.0));
        let key = ns_string!("bounds.size");
        let resize = CABasicAnimation::animationWithKeyPath(Some(key));
        resize.setDuration(50_000.0);
        view.layer().addAnimation_forKey(&resize, Some(key));
        decor.apply_along(&view, Kind::View, &new, blue, mtm);
        let outline = |r, radii| rounded(r, rounded_style(radii, blue).radii());
        let (from, to) = (outline(sized(100.0), top), outline(sized(300.0), all));
        assert!(goes(&fill, &from, &to));
    }

    /// The shapes that take over from the layer's own corners start with its
    /// colors and its border too, so those don't jump either. One that masks
    /// the layer leaves it its background.
    #[test]
    fn colors_move_on_when_shapes_draw_the_corners() {
        // SAFETY: the views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let color = |c| {
            let c = cg_color(c).expect("a color");
            // SAFETY: a color is an Objective-C object.
            unsafe { Retained::retain(Retained::as_ptr(&c).cast_mut().cast::<AnyObject>()) }
                .expect("a color")
        };
        let number = |n| {
            Retained::into_super(Retained::into_super(Retained::into_super(
                NSNumber::new_f64(n),
            )))
        };
        let (red, blue) = (Color(0xff00_00ff), Color(0x0000_ffff));
        for clips in [false, true] {
            let view = UIView::new(mtm);
            let tree = TestTree::new();
            tree.hold(&view.layer());
            view.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(200.0, 100.0)));
            let style = |radii, background, width, color| {
                let mut style = ViewStyle {
                    overflow_hidden: clips,
                    ..rounded_style(radii, background)
                };
                style.borders.widths = nsh_core::geometry::Edges::all(px(width));
                style.borders.colors = [color; 4];
                style
            };
            let old = style([20.0, 20.0, 0.0, 0.0], red, 2.0, blue);
            let new = style([20.0; 4], blue, 6.0, red);
            let mut decor = Decor::default();
            decor.apply(&view, Kind::View, &old, red, mtm);
            CATransaction::flush();
            let _alone = Alone::new();
            restyle(&mut decor, &view, Kind::View, &new, 0.0, mtm);

            let layer = view.layer();
            for key in ["cornerRadius", "borderWidth"] {
                let own = ends_of(&layer, &NSString::from_str(key));
                assert!(own.is_none(), "{key} is the shapes' now");
            }
            assert_eq!(decor.fill.is_none(), clips);
            let (background, key): (&CALayer, _) = match &decor.fill {
                Some(fill) => (fill, ns_string!("fillColor")),
                None => (&layer, ns_string!("backgroundColor")),
            };
            let stroke = decor.stroke.as_ref().expect("a border");
            for (layer, key, from, to) in [
                (background, key, color(red), color(blue)),
                (stroke, ns_string!("strokeColor"), color(blue), color(red)),
                (stroke, ns_string!("lineWidth"), number(2.0), number(6.0)),
            ] {
                let [a, b] = ends_of(layer, key).unwrap_or_else(|| panic!("{key} moves"));
                let same = crate::spring::foundation;
                assert!(same(&a) == same(&from) && same(&b) == same(&to), "{key}");
            }
        }
    }

    /// A blur takes its new shape at once, so the background above it does too.
    #[test]
    fn corners_change_at_once_beside_a_blur() {
        // SAFETY: the view lives on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = UIView::new(mtm);
        let tree = TestTree::new();
        tree.hold(&view.layer());
        view.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(200.0, 100.0)));
        let style = |radii| {
            let mut style = Style::default();
            style
                .set("backdropFilter", StyleValue::Str("blur(8px)"))
                .unwrap();
            ViewStyle {
                corner_radius: rounded_style(radii, Color::BLACK).corner_radius,
                background_color: Color::BLACK,
                ..style.view.clone()
            }
        };
        let radii = [
            [30.0, 30.0, 10.0, 10.0],
            [10.0, 10.0, 30.0, 30.0],
            [20.0; 4],
        ];
        let mut decor = Decor::default();
        decor.apply(&view, Kind::View, &style(radii[0]), Color::BLACK, mtm);
        CATransaction::flush();
        let _alone = Alone::new();
        for radii in &radii[1..] {
            restyle(&mut decor, &view, Kind::View, &style(*radii), 0.0, mtm);
            let fill = decor.fill.as_ref().expect("a shape above the blur");
            assert!(ends_of(fill, ns_string!("path")).is_none(), "{radii:?}");
        }
    }

    /// A mask image or a clip path takes the place of the mask that rounds the
    /// layer's own background, so a shape draws it then.
    #[test]
    fn another_mask_leaves_the_background_its_corners() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let bounds = CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 100.0));
        for (key, value) in [
            ("maskImage", "linear-gradient(to right, black, black)"),
            ("clipPath", "inset(0px)"),
        ] {
            for kind in [Kind::View, Kind::Image] {
                let mut style = Style::default();
                style.set(key, StyleValue::Str(value)).unwrap();
                let radii = rounded_style([40.0, 40.0, 10.0, 10.0], Color::BLACK);
                let style = ViewStyle {
                    overflow_hidden: true,
                    corner_radius: radii.corner_radius,
                    background_color: radii.background_color,
                    ..style.view.clone()
                };
                let host = UIView::initWithFrame(UIView::alloc(mtm), bounds);
                let view = UIView::initWithFrame(UIView::alloc(mtm), bounds);
                host.addSubview(&view);
                let mut decor = match kind {
                    Kind::Image => Decor::for_image(),
                    _ => Decor::default(),
                };
                decor.apply(&view, kind, &style, Color::BLACK, mtm);
                let cx = bitmap_context(100, 100).unwrap();
                host.layer().renderInContext(&cx);
                // SAFETY: the live bitmap has 100 tightly packed rows of BGRA.
                let pixels = unsafe {
                    std::slice::from_raw_parts(
                        CGBitmapContextGetData(Some(&cx)).cast::<u8>(),
                        100 * 100 * 4,
                    )
                };
                let alpha = |x: usize, y: usize| pixels[4 * ((99 - y) * 100 + x) + 3];
                let image = kind == Kind::Image;
                assert_eq!(
                    (alpha(50, 50), alpha(3, 3)),
                    (255, 0),
                    "{key}, image {image}"
                );
            }
        }
    }

    /// Corners on their way go on along with a resize that is animated, and
    /// arrive with one that isn't: a shape on its way would show the old size.
    #[test]
    fn corners_on_their_way_keep_to_the_size_of_their_box() {
        // SAFETY: the view lives on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let sized = |height| CGRect::new(CGPoint::ZERO, CGSize::new(200.0, height));
        let (top, all) = ([20.0, 20.0, 0.0, 0.0], [20.0; 4]);
        for animated in [true, false] {
            // Shapes that have had no frame yet, and ones that are on screen.
            for shown in [false, true] {
                let case = format!("animated {animated}, shown {shown}");
                let view = UIView::new(mtm);
                let tree = TestTree::new();
                tree.hold(&view.layer());
                view.setBounds(sized(100.0));
                let new = rounded_style(all, Color::BLACK);
                let mut decor = Decor::default();
                let old = rounded_style(top, Color::BLACK);
                decor.apply(&view, Kind::View, &old, Color::BLACK, mtm);
                CATransaction::flush();
                if shown {
                    let other = rounded_style([0.0, 0.0, 20.0, 20.0], Color::BLACK);
                    restyle(&mut decor, &view, Kind::View, &other, 0.0, mtm);
                    CATransaction::flush();
                }
                let _alone = Alone::new();
                restyle(&mut decor, &view, Kind::View, &new, 0.0, mtm);

                view.setBounds(sized(300.0));
                if !animated {
                    decor.apply(&view, Kind::View, &new, Color::BLACK, mtm);
                    assert_eq!(decor.shapes().count(), 0, "{case}");
                    assert_eq!(layer_radii(&view.layer()), new.radii(), "{case}");
                    continue;
                }
                let key = ns_string!("bounds.size");
                let resize = CABasicAnimation::animationWithKeyPath(Some(key));
                resize.setDuration(50_000.0);
                view.layer().addAnimation_forKey(&resize, Some(key));
                decor.apply_along(&view, Kind::View, &new, Color::BLACK, mtm);
                let fill = decor.fill.as_ref().expect("a shape");
                let path = ns_string!("path");
                let [from, to] = ends_of(fill, path).expect("still on its way");
                assert_eq!(size_of(&from, path).height, 100.0, "{case}");
                assert_eq!(size_of(&to, path).height, 300.0, "{case}");
                if !shown {
                    let outline = |r, radii| rounded(r, rounded_style(radii, Color::BLACK).radii());
                    let (from, to) = (outline(sized(100.0), top), outline(sized(300.0), all));
                    assert!(goes(fill, &from, &to), "{case}");
                }
            }
        }
    }

    fn make_border_scroll(
        mtm: MainThreadMarker,
    ) -> (Retained<UIView>, Retained<objc2_ui_kit::UIScrollView>) {
        let host = UIView::initWithFrame(
            UIView::alloc(mtm),
            CGRect::new(CGPoint::ZERO, CGSize::new(260.0, 260.0)),
        );
        host.addSubview(&crate::native_view::scroll_view(mtm));
        let scroll = crate::mount::first_scroll_view(&host).unwrap();
        scroll.setFrame(CGRect::new(
            CGPoint::new(20.0, 20.0),
            CGSize::new(220.0, 220.0),
        ));
        scroll.setContentSize(CGSize::new(900.0, 2000.0));
        (host, scroll)
    }

    fn apply_border_kv(
        decor: &mut Decor,
        scroll: &UIView,
        kv: &[(&str, StyleValue)],
        mtm: MainThreadMarker,
    ) {
        let mut style = Style::default();
        for &(k, ref v) in kv {
            style.set(k, v.clone()).unwrap();
        }
        decor.apply(scroll, Kind::Scroll, &style.view, Color::TRANSPARENT, mtm);
    }

    /// Renders `host` offscreen into fresh BGRA bytes (rows still bottom-up in
    /// the raw buffer; `red_at` maps top-down coordinates).
    fn render_bgra(host: &UIView) -> Vec<u8> {
        let cx = bitmap_context(260, 260).unwrap();
        host.layer().renderInContext(&cx);
        // SAFETY: live 260x260 bitmap of 4-byte BGRA pixels.
        unsafe {
            std::slice::from_raw_parts(
                CGBitmapContextGetData(Some(&cx)).cast::<u8>(),
                260 * 260 * 4,
            )
            .to_vec()
        }
    }

    fn red_at(px: &[u8], x: usize, y: usize) -> bool {
        let i = 4 * ((259 - y) * 260 + x);
        px[i + 2] > 150 && px[i + 1] < 90 && px[i] < 100
    }

    fn red_frac(px: &[u8], horiz: bool, fixed: usize, a: usize, b: usize) -> f64 {
        (a..b)
            .filter(|&t| {
                if horiz {
                    red_at(px, t, fixed)
                } else {
                    red_at(px, fixed, t)
                }
            })
            .count() as f64
            / (b - a) as f64
    }

    fn red_bits(px: &[u8], horiz: bool, fixed: usize, a: usize, b: usize) -> Vec<bool> {
        (a..b)
            .map(|t| {
                if horiz {
                    red_at(px, t, fixed)
                } else {
                    red_at(px, fixed, t)
                }
            })
            .collect()
    }

    #[test]
    fn scroll_ring_stroke_and_layer_borders_stay_fixed_in_viewport_pixels() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };

        let run_case = |label: &str, kv: &[(&str, StyleValue)], widths: [usize; 4], solid: bool| {
            let (host, scroll) = make_border_scroll(mtm);
            let content = UIView::new(mtm);
            content.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(900.0, 2000.0)));
            content.setBackgroundColor(Some(&UIColor::whiteColor()));
            scroll.addSubview(&content);
            let mut decor = Decor::default();
            apply_border_kv(&mut decor, &scroll, kv, mtm);

            let [tw, rw, bw, lw] = widths;
            let top_y = 20 + tw / 2;
            let right_x = 20 + 220 - (rw + 1) / 2;
            let bottom_y = 20 + 220 - (bw + 1) / 2;
            let left_x = 20 + lw / 2;

            let sample = || {
                let px = render_bgra(&host);
                (
                    [
                        red_frac(&px, true, top_y, 60, 180),
                        red_frac(&px, false, right_x, 60, 200),
                        red_frac(&px, true, bottom_y, 60, 180),
                        red_frac(&px, false, left_x, 60, 200),
                    ],
                    red_bits(&px, true, bottom_y, 60, 180),
                    red_bits(&px, false, left_x, 60, 200),
                )
            };

            let (base_f, base_b, base_l) = sample();
            for (i, f) in base_f.iter().enumerate() {
                if solid {
                    assert!(
                        *f > 0.9,
                        "{label}: initial solid border line {i} red fraction {f} (expected >0.9)"
                    );
                } else {
                    assert!(
                        *f > 0.25 && *f < 0.8,
                        "{label}: initial dashed line {i} fraction {f}"
                    );
                }
            }

            for (ox, oy) in [(0.0, 430.0), (25.0, 710.0)] {
                let offset = CGPoint::new(ox, oy);
                scroll.setContentOffset(offset);
                assert_eq!(scroll.bounds().origin, offset);
                let (f, bot, left) = sample();
                for (i, v) in f.iter().enumerate() {
                    let ok = if solid {
                        *v > 0.9 && *v <= 1.0
                    } else {
                        *v > 0.25 && *v < 0.8
                    };
                    assert!(
                        ok,
                        "{label} after scroll ({ox},{oy}): border line {i} red fraction {v} moved with content"
                    );
                }
                assert_eq!(
                    bot, base_b,
                    "{label} after scroll ({ox},{oy}): bottom border pixel pattern shifted"
                );
                assert_eq!(
                    left, base_l,
                    "{label} after scroll ({ox},{oy}): left border pixel pattern shifted"
                );
            }
        };

        run_case(
            "ring unequal widths",
            &[
                ("borderTopWidth", StyleValue::Number(14.0)),
                ("borderRightWidth", StyleValue::Number(18.0)),
                ("borderBottomWidth", StyleValue::Number(10.0)),
                ("borderLeftWidth", StyleValue::Number(8.0)),
                ("borderColor", StyleValue::Str("#e01020".into())),
            ],
            [14, 18, 10, 8],
            true,
        );
        run_case(
            "uniform dashed stroke",
            &[
                ("borderWidth", StyleValue::Number(8.0)),
                ("borderColor", StyleValue::Str("#e01020".into())),
                ("borderStyle", StyleValue::Str("dashed".into())),
            ],
            [8, 8, 8, 8],
            false,
        );
        run_case(
            "uniform solid layer border control",
            &[
                ("borderWidth", StyleValue::Number(8.0)),
                ("borderColor", StyleValue::Str("#e01020".into())),
            ],
            [8, 8, 8, 8],
            true,
        );
    }

    #[test]
    fn scroll_border_overlay_releases_when_border_removed_or_becomes_layer_border() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (host, scroll) = make_border_scroll(mtm);
        let mut decor = Decor::default();

        let sample = || {
            let px = render_bgra(&host);
            (
                red_frac(&px, true, 235, 60, 180),
                red_frac(&px, true, 236, 60, 180),
                red_frac(&px, false, 24, 60, 200),
            )
        };

        // 1. Non-uniform ring: stays at viewport bottom after scroll.
        apply_border_kv(
            &mut decor,
            &scroll,
            &[
                ("borderTopWidth", StyleValue::Number(14.0)),
                ("borderRightWidth", StyleValue::Number(18.0)),
                ("borderBottomWidth", StyleValue::Number(10.0)),
                ("borderLeftWidth", StyleValue::Number(8.0)),
                ("borderColor", StyleValue::Str("#e01020".into())),
            ],
            mtm,
        );
        scroll.setContentOffset(CGPoint::new(0.0, 350.0));
        assert!(sample().0 > 0.9);

        // 2. Remove border: no red left anywhere on border lines (no stray leftover layers).
        apply_border_kv(&mut decor, &scroll, &[], mtm);
        assert_eq!(scroll.layer().borderWidth(), 0.0);
        scroll.setContentOffset(CGPoint::new(0.0, 120.0));
        let after_remove = sample();
        assert!(
            after_remove.0 < 0.05 && after_remove.1 < 0.05 && after_remove.2 < 0.05,
            "leftover red after removal: {after_remove:?}"
        );

        // 3. Uniform solid -> layer's own border, fixed after scroll.
        apply_border_kv(
            &mut decor,
            &scroll,
            &[
                ("borderWidth", StyleValue::Number(8.0)),
                ("borderColor", StyleValue::Str("#e01020".into())),
            ],
            mtm,
        );
        scroll.setContentOffset(CGPoint::new(0.0, 610.0));
        assert!(sample().0 > 0.95);

        // 4. Switch same uniform border to dashed: fixed at bottom (y = 236) after scroll.
        apply_border_kv(
            &mut decor,
            &scroll,
            &[
                ("borderWidth", StyleValue::Number(8.0)),
                ("borderColor", StyleValue::Str("#e01020".into())),
                ("borderStyle", StyleValue::Str("dashed".into())),
            ],
            mtm,
        );
        scroll.setContentOffset(CGPoint::new(0.0, 900.0));
        let dash_at_900 = sample().1;
        assert!(
            dash_at_900 > 0.2 && dash_at_900 < 0.85,
            "dashed bottom fraction {dash_at_900}"
        );
        scroll.setContentOffset(CGPoint::new(0.0, 1300.0));
        assert!((sample().1 - dash_at_900).abs() < 0.03);

        // 5. Back to uniform solid: dashed stroke layer removed, solid layer border remains.
        apply_border_kv(
            &mut decor,
            &scroll,
            &[
                ("borderWidth", StyleValue::Number(8.0)),
                ("borderColor", StyleValue::Str("#e01020".into())),
            ],
            mtm,
        );
        scroll.setContentOffset(CGPoint::new(0.0, 1500.0));
        assert!(sample().0 > 0.95);
    }

    /// The style of a view with a red border in `style`, `widths` (top,
    /// right, bottom, left) wide, and corners of `radius`.
    fn red_border(style: &'static str, widths: [f32; 4], radius: f32) -> ViewStyle {
        let mut s = Style::default();
        let sides = [
            "borderTopWidth",
            "borderRightWidth",
            "borderBottomWidth",
            "borderLeftWidth",
        ];
        for (key, width) in sides.into_iter().zip(widths) {
            s.set(key, StyleValue::Number(width)).unwrap();
        }
        s.set("borderRadius", StyleValue::Number(radius)).unwrap();
        s.set("borderStyle", StyleValue::Str(style.into())).unwrap();
        s.set("borderColor", StyleValue::Str("#e01020".into()))
            .unwrap();
        s.view
    }

    /// A dashed or dotted border whose sides differ has its gaps on every
    /// side, and draws nothing where a side has no width. It was solid.
    #[test]
    fn dashes_and_dots_of_sides_that_differ_have_gaps() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let rect = |x, w| CGRect::new(CGPoint::new(x, x), CGSize::new(w, w));
        let host = UIView::initWithFrame(UIView::alloc(mtm), rect(0.0, 260.0));
        let view = UIView::initWithFrame(UIView::alloc(mtm), rect(20.0, 220.0));
        host.addSubview(&view);
        let mut decor = Decor::default();
        for (widths, radius) in [
            ([0.0, 0.0, 6.0, 0.0], 0.0),
            ([4.0, 2.0, 6.0, 3.0], 0.0),
            ([0.0, 0.0, 6.0, 0.0], 24.0),
            ([4.0, 2.0, 6.0, 3.0], 24.0),
        ] {
            // The part of each side that is red, halfway into it.
            let red = || {
                let px = render_bgra(&host);
                [0, 1, 2, 3].map(|side| {
                    let half = (widths[side] / 2.0) as usize;
                    let at = if side % 3 == 0 { 20 + half } else { 239 - half };
                    red_frac(&px, side % 2 == 0, at, 60, 200)
                })
            };
            for style in ["dashed", "dotted", "solid"] {
                let label = format!("{style}, {widths:?}, corners {radius}");
                let s = red_border(style, widths, radius);
                decor.apply(&view, Kind::View, &s, Color::TRANSPARENT, mtm);
                let drawn = red();
                for (width, red) in widths.into_iter().zip(drawn) {
                    let expected = match style {
                        _ if width == 0.0 => 0.0..=0.0,
                        "solid" => 1.0..=1.0,
                        _ => 0.3..=0.8,
                    };
                    assert!(expected.contains(&red), "{label}: {drawn:?}");
                }
                // An animated color takes the place of the style's.
                decor.set_border_color(&view, Color::rgba(0, 0, 255, 255));
                assert_eq!(red(), [0.0; 4], "{label}");
                decor.set_border_color(&view, s.borders.colors[0]);
                assert_eq!(red(), drawn, "{label}");
            }
        }
    }

    /// The masks that keep a border's sides to their parts of the box move
    /// with a resize UIKit animates, as the sides do. A mask of the new size
    /// cut off the bottom of a box while it was still shrinking.
    #[test]
    fn the_sides_of_a_border_move_with_a_resize_uikit_animates() {
        // SAFETY: the view and its layers live on this test thread alone,
        // in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let tree = TestTree::new();
        let mut two_colors = red_border("solid", [2.0; 4], 0.0);
        two_colors.borders.colors[2] = Color::rgba(0, 0, 255, 255);
        // A dashed side alone draws in no other's part, so it has no mask.
        let dashed = red_border("dashed", [0.0, 0.0, 2.0, 0.0], 12.0);
        for (style, masked) in [(dashed, false), (two_colors, true)] {
            let view = UIView::new(mtm);
            tree.hold(&view.layer());
            let (old, new) = (CGSize::new(200.0, 160.0), CGSize::new(200.0, 80.0));
            view.setBounds(CGRect::new(CGPoint::ZERO, old));
            let mut decor = Decor::default();
            decor.apply(&view, Kind::View, &style, Color::TRANSPARENT, mtm);

            view.setBounds(CGRect::new(CGPoint::ZERO, new));
            let key = ns_string!("bounds.size");
            let resize = CABasicAnimation::animationWithKeyPath(Some(key));
            resize.setDuration(100.0);
            view.layer().addAnimation_forKey(&resize, Some(key));
            decor.apply_along(&view, Kind::View, &style, Color::TRANSPARENT, mtm);

            assert!(!decor.ring.is_empty());
            for side in &decor.ring {
                let mask = side.mask();
                assert_eq!(mask.is_some(), masked);
                for layer in [Some(&***side), mask.as_deref()].into_iter().flatten() {
                    for key in [ns_string!("bounds"), ns_string!("path")] {
                        // SAFETY: a plain getter.
                        let a = unsafe { layer.animationForKey(key) }
                            .and_then(|a| a.downcast::<CABasicAnimation>().ok())
                            .unwrap_or_else(|| panic!("{key} moves with the view"));
                        let from = size_of(&a.fromValue().expect("from"), key);
                        let to = size_of(&a.toValue().expect("to"), key);
                        assert!(from.height > to.height, "{key}: {from:?} to {to:?}");
                    }
                }
            }
        }
    }

    fn px_bgr(px: &[u8], x: usize, y: usize) -> (u8, u8, u8) {
        let i = 4 * ((259 - y) * 260 + x);
        (px[i], px[i + 1], px[i + 2])
    }

    #[test]
    fn scroll_gradient_and_inset_stay_fixed_below_content() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (host, scroll) = make_border_scroll(mtm);
        let mut decor = Decor::default();
        apply_border_kv(
            &mut decor,
            &scroll,
            &[
                ("backgroundColor", StyleValue::Str("#ffffff".into())),
                (
                    "backgroundImage",
                    StyleValue::Str("linear-gradient(#e01020, #1448e0)".into()),
                ),
            ],
            mtm,
        );
        let g0 = px_bgr(&render_bgra(&host), 100, 30);
        scroll.setContentOffset(CGPoint::new(0.0, 110.0));
        let g1 = px_bgr(&render_bgra(&host), 100, 30);
        assert_eq!(g0, g1, "gradient pixel at viewport top moved with content");

        apply_border_kv(
            &mut decor,
            &scroll,
            &[(
                "boxShadow",
                StyleValue::Str("inset 0 0 0 12px #00aa00".into()),
            )],
            mtm,
        );
        scroll.setContentOffset(CGPoint::new(0.0, 0.0));
        let in_ring0 = px_bgr(&render_bgra(&host), 25, 100);
        scroll.setContentOffset(CGPoint::new(0.0, 110.0));
        let in_ring1 = px_bgr(&render_bgra(&host), 25, 100);
        assert_eq!(
            in_ring0, in_ring1,
            "inset shadow ring pixel moved with content"
        );

        // Inset shadows stay below content, as at offset 0.
        let child = UIView::initWithFrame(
            UIView::alloc(mtm),
            CGRect::new(CGPoint::ZERO, CGSize::new(220.0, 600.0)),
        );
        child.setBackgroundColor(Some(&UIColor::redColor()));
        scroll.addSubview(&child);
        let covered = px_bgr(&render_bgra(&host), 25, 100);
        assert!(
            covered.2 > 180 && covered.1 < 90,
            "inset shadow lifted over content: {covered:?}"
        );
    }

    #[test]
    fn scroll_veil_and_outline_stay_at_viewport() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (host, scroll) = make_border_scroll(mtm);
        let mut decor = Decor::default();
        apply_border_kv(
            &mut decor,
            &scroll,
            &[
                ("backgroundColor", StyleValue::Str("#ffffff".into())),
                ("filter", StyleValue::Str("brightness(0.5)".into())),
            ],
            mtm,
        );
        let v0 = px_bgr(&render_bgra(&host), 100, 100);
        scroll.setContentOffset(CGPoint::new(0.0, 110.0));
        let v1 = px_bgr(&render_bgra(&host), 100, 100);
        assert_eq!(v0, v1, "brightness veil pixel moved with content");

        apply_border_kv(
            &mut decor,
            &scroll,
            &[
                ("filter", StyleValue::Str("brightness(1)".into())),
                ("outlineWidth", StyleValue::Number(5.0)),
                ("outlineColor", StyleValue::Str("#9333ea".into())),
                ("outlineOffset", StyleValue::Number(3.0)),
            ],
            mtm,
        );
        scroll.setContentOffset(CGPoint::new(0.0, 0.0));
        let before = render_bgra(&host);
        scroll.setContentOffset(CGPoint::new(0.0, 110.0));
        let after = render_bgra(&host);
        assert_eq!(
            before, after,
            "outline drew pixels into the scrolled viewport"
        );
    }

    #[test]
    fn scroll_backdrop_layer_stays_at_viewport() {
        // SAFETY: these views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (_host, scroll) = make_border_scroll(mtm);
        let mut decor = Decor::default();
        apply_border_kv(
            &mut decor,
            &scroll,
            &[("backdropFilter", StyleValue::Str("blur(12px)".into()))],
            mtm,
        );
        scroll.setContentOffset(CGPoint::new(0.0, 110.0));
        let origin = decor.visual.backdrop_view().unwrap().frame().origin;
        assert_eq!(
            origin.y,
            scroll.bounds().origin.y,
            "backdrop view left viewport origin"
        );
    }
}
