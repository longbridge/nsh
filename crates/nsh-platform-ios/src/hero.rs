//! The heroes of an `animation="shared"` page when the user pops it (the
//! back swipe, the back button): each moves into the view it goes back to
//! along UIKit's own transition.
//!
//! The core pairs them (`ScreenConfig::hero_links`); a pop the app makes
//! runs the core's layout animations instead. A copy of each hero moves
//! above both pages in the transition's container view, animated alongside
//! the transition, so UIKit drives it with the pages: it follows the finger,
//! finishes on UIKit's curve when the finger lets go, and goes back when
//! the swipe is cancelled. The hero and its source are hidden meanwhile.

use std::{cell::RefCell, ptr::NonNull, rc::Rc};

use block2::RcBlock;
use nsh_core::{HeroLink, SharedResize};
use objc2::{
    ClassType, MainThreadMarker, Message,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{NSNumber, NSObjectProtocol, ns_string};
use objc2_quartz_core::{CABasicAnimation, CALayer, CAMediaTiming, kCAFillModeBoth};
use objc2_ui_kit::{
    UIScrollView, UITransitionContextToViewControllerKey, UITransitionContextToViewKey, UIView,
    UIViewAnimationOptions, UIViewControllerTransitionCoordinator,
    UIViewControllerTransitionCoordinatorContext,
};

/// A hero of the page that leaves, with the view it goes back into.
pub(crate) struct Hero {
    pub(crate) link: HeroLink,
    pub(crate) hero: Retained<UIView>,
    pub(crate) source: Retained<UIView>,
}

/// How a pop the heroes moved along ended, for the mounter.
pub(crate) trait Landing {
    /// The pop ended (`cancelled`: the page stays). Answers whether the
    /// app took the page out meanwhile.
    fn page_gone(&self, cancelled: bool) -> bool;
    /// How long the pop the app makes of a page that stayed lasts.
    fn refly_seconds(&self) -> f64;
}

/// One hero in flight.
struct Flight {
    hero: Retained<UIView>,
    source: Retained<UIView>,
    link: HeroLink,
    /// The hero's frame and corners where the flight starts, in the
    /// window.
    from: CGRect,
    radius: CGFloat,
    /// A picture of the hero.
    picture: Retained<UIView>,
    /// Set up by the transition's animation: the moving frame, the
    /// source's picture (`sharedBounds`) and where the flight ends, in the
    /// container.
    frame: Option<Retained<UIView>>,
    source_picture: Option<Retained<UIView>>,
    to: CGRect,
    to_radius: CGFloat,
}

/// The key of the animation that hides a hero or its source in flight.
/// A running animation of `hidden` shows the layer hidden whatever its
/// model says, so the styles and layout the mounter writes meanwhile do
/// not bring it back.
fn hidden_key() -> &'static objc2_foundation::NSString {
    ns_string!("nsh.heroHidden")
}

fn hide(view: &UIView) {
    let animation = CABasicAnimation::animationWithKeyPath(Some(ns_string!("hidden")));
    let yes = NSNumber::new_bool(true);
    let yes: &AnyObject = &yes;
    // SAFETY: an NSNumber is a valid value for `hidden`.
    unsafe {
        animation.setFromValue(Some(yes));
        animation.setToValue(Some(yes));
    }
    // Forever: test steps that wait for motion to end leave it aside.
    animation.setDuration(f64::INFINITY);
    animation.setRemovedOnCompletion(false);
    // SAFETY: an immutable Core Animation constant.
    animation.setFillMode(unsafe { kCAFillModeBoth });
    view.layer()
        .addAnimation_forKey(&animation, Some(hidden_key()));
}

fn show(view: &UIView) {
    view.layer().removeAnimationForKey(hidden_key());
}

/// Ends every animation of `view` and the views in it at its model value:
/// a move the core sent while the hero flew (the app took the page out
/// mid-swipe) is over once the flight lands.
fn settle(layer: &CALayer) {
    // SAFETY: a plain getter.
    let hidden = unsafe { layer.animationForKey(hidden_key()) };
    layer.removeAllAnimations();
    if let Some(hidden) = hidden {
        layer.addAnimation_forKey(&hidden, Some(hidden_key()));
    }
    // SAFETY: the layer's own sublayers, read on the main thread.
    if let Some(sublayers) = unsafe { layer.sublayers() } {
        for sub in sublayers.iter() {
            settle(&sub);
        }
    }
}

/// `view`'s bounds in the window, when it shows: in a window, not hidden,
/// and not scrolled out of any scroll view around it (as the core judges
/// a view it pairs). Only views under `within` count, when given.
fn showing(view: &UIView, within: Option<&UIView>) -> Option<CGRect> {
    let window = view.window()?;
    if let Some(within) = within
        && !view.isDescendantOfView(within)
    {
        return None;
    }
    let mut v = view.retain();
    loop {
        if v.isHidden() {
            return None;
        }
        let Some(parent) = v.superview() else {
            break;
        };
        if parent.isKindOfClass(UIScrollView::class()) {
            let r = view.convertRect_toView(view.bounds(), Some(&parent));
            intersection(r, parent.bounds())?;
        }
        v = parent;
    }
    Some(view.convertRect_toView(view.bounds(), Some(&window)))
}

fn intersection(a: CGRect, b: CGRect) -> Option<CGRect> {
    let x0 = a.origin.x.max(b.origin.x);
    let y0 = a.origin.y.max(b.origin.y);
    let x1 = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    (x1 > x0 && y1 > y0).then(|| CGRect::new(CGPoint::new(x0, y0), CGSize::new(x1 - x0, y1 - y0)))
}

/// The corner radius `view` shows (one radius on its own layer; different
/// radii are drawn by a mask and read as none), mid-transition included.
fn radius(view: &UIView) -> CGFloat {
    let layer = view.layer();
    // SAFETY: the presentation copy is only read.
    let shown = unsafe { layer.presentationLayer() };
    shown.as_deref().unwrap_or(&layer).cornerRadius()
}

/// A picture of `view` drawn from its layers: the page below has just come
/// back into the window and has not been on screen yet, so a snapshot of
/// what the screen shows of it would be empty. It is drawn without the
/// view's corners: the moving frame rounds it, and scaled up, its own
/// corners would grow past the frame's.
fn drawn(view: &UIView) -> Option<Retained<UIView>> {
    let bounds = view.bounds();
    // SAFETY: UIGraphicsImageRenderer draws on this (main) thread, in the
    // block it runs inside `imageWithActions:`, whose context is a live
    // `UIGraphicsImageRendererContext`; UIImageView is UIKit's.
    unsafe {
        let class = objc2::runtime::AnyClass::get(c"UIGraphicsImageRenderer")?;
        let renderer: Retained<AnyObject> =
            objc2::msg_send![objc2::msg_send![class, alloc], initWithBounds: bounds];
        let layer = view.layer();
        let draw = RcBlock::new(move |context: *mut AnyObject| {
            let cg: *mut objc2_core_graphics::CGContext = objc2::msg_send![context, CGContext];
            if let Some(cg) = cg.as_ref() {
                // Put back before the transaction ends: it never shows.
                let radius = layer.cornerRadius();
                crate::decor::quiet(|| layer.setCornerRadius(0.0));
                layer.renderInContext(cg);
                crate::decor::quiet(|| layer.setCornerRadius(radius));
            }
        });
        let image: Option<Retained<AnyObject>> =
            objc2::msg_send![&*renderer, imageWithActions: &*draw];
        let class = objc2::runtime::AnyClass::get(c"UIImageView")?;
        let shown: Option<Retained<UIView>> =
            objc2::msg_send![objc2::msg_send![class, alloc], initWithImage: &*image?];
        shown
    }
}

/// Where content of size `content` goes in bounds of size `bounds`:
/// clipped at its size from their corner, or scaled to fill their width,
/// centered (`sharedResize="layout"` is scaled: a picture cannot be laid
/// out anew).
fn content_frame(resize: SharedResize, content: CGSize, bounds: CGSize) -> CGRect {
    if resize == SharedResize::Clip || content.width <= 0.0 {
        return CGRect::new(CGPoint::ZERO, content);
    }
    let k = bounds.width / content.width;
    let height = content.height * k;
    CGRect::new(
        CGPoint::new(0.0, (bounds.height - height) / 2.0),
        CGSize::new(bounds.width, height),
    )
}

/// Moves `heroes` along the pop `coordinator` runs of the page whose view
/// is `page` (those that show, at both ends), and tells `landing` how the
/// pop ended, also when none shows. Returns false when UIKit refuses (the
/// transition is already ending): none moves.
pub(crate) fn fly(
    coordinator: &ProtocolObject<dyn UIViewControllerTransitionCoordinator>,
    page: &UIView,
    heroes: Vec<Hero>,
    landing: Rc<dyn Landing>,
    mtm: MainThreadMarker,
) -> bool {
    let page_rect = showing(page, None);
    // Measured and pictured before the transition moves anything.
    let flights: Vec<Flight> = heroes
        .into_iter()
        .filter_map(|h| {
            let page_rect = page_rect?;
            let from = showing(&h.hero, Some(page))?;
            intersection(from, page_rect)?;
            let picture = h.hero.snapshotViewAfterScreenUpdates(false)?;
            Some(Flight {
                radius: radius(&h.hero),
                hero: h.hero,
                source: h.source,
                link: h.link,
                from,
                picture,
                frame: None,
                source_picture: None,
                to: CGRect::ZERO,
                to_radius: 0.0,
            })
        })
        .collect();
    let flights = Rc::new(RefCell::new(flights));
    let page = page.retain();
    let moving = flights.clone();
    let animation = RcBlock::new(
        move |context: NonNull<
            ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>,
        >| {
            // SAFETY: UIKit passes a live context to the animation.
            let context = unsafe { context.as_ref() };
            if let Some(page_rect) = page_rect {
                take_off(context, &page, page_rect, &mut moving.borrow_mut(), mtm);
            }
        },
    );
    let landed = flights.clone();
    let completion = RcBlock::new(
        move |context: NonNull<
            ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>,
        >| {
            // SAFETY: UIKit passes a live context to the completion.
            let cancelled = unsafe { context.as_ref() }.isCancelled();
            let flights = std::mem::take(&mut *landed.borrow_mut());
            land(flights, cancelled, &*landing, mtm);
        },
    );
    coordinator.animateAlongsideTransition_completion(Some(&animation), Some(&completion))
}

/// The transition's animation: the pictures go above both pages, the
/// heroes and their sources hide, and the pictures move to the sources.
fn take_off(
    context: &ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>,
    page: &UIView,
    page_rect: CGRect,
    flights: &mut [Flight],
    mtm: MainThreadMarker,
) {
    let container = context.containerView();
    // The page below, now in the container: it ends where the page that
    // leaves was.
    // SAFETY: UIKit's immutable keys.
    let below = unsafe { context.viewForKey(UITransitionContextToViewKey) }.or_else(|| {
        unsafe { context.viewControllerForKey(UITransitionContextToViewControllerKey) }
            .and_then(|c| c.viewIfLoaded())
    });
    let page_at = container.convertRect_fromView(page_rect, None);
    let flights = RefCell::new(flights);
    let start = RcBlock::new(|| {
        for f in flights.borrow_mut().iter_mut() {
            // The source shows once the page below is in: anywhere but on
            // the page that leaves, not scrolled away.
            let source_in_below = below
                .as_ref()
                .is_some_and(|b| f.source.isDescendantOfView(b));
            if f.source.isDescendantOfView(page) || showing(&f.source, None).is_none() {
                continue;
            }
            // In the page below, where it is once that page is in place
            // (the page may start off to the side); elsewhere, where it is.
            f.to = match below.as_ref().filter(|_| source_in_below) {
                Some(b) => {
                    let r = f.source.convertRect_toView(f.source.bounds(), Some(b));
                    CGRect::new(
                        CGPoint::new(r.origin.x + page_at.origin.x, r.origin.y + page_at.origin.y),
                        r.size,
                    )
                }
                None => f
                    .source
                    .convertRect_toView(f.source.bounds(), Some(&container)),
            };
            f.to_radius = radius(&f.source);
            let from = container.convertRect_fromView(f.from, None);
            let frame = UIView::new(mtm);
            frame.setClipsToBounds(true);
            frame.setUserInteractionEnabled(false);
            frame.setFrame(from);
            let layer = frame.layer();
            // The corners of the end that has them (a radius on its own
            // layer; none reads as all corners).
            let rounded = if f.radius > 0.0 { &f.hero } else { &f.source }.layer();
            layer.setCornerRadius(f.radius);
            layer.setCornerCurve(&rounded.cornerCurve());
            layer.setMaskedCorners(rounded.maskedCorners());
            f.picture.setFrame(content_frame(
                f.link.hero_resize,
                f.hero.bounds().size,
                from.size,
            ));
            frame.addSubview(&f.picture);
            if f.link.bounds {
                // The source's content fades in as the hero's fades out.
                if let Some(p) = drawn(&f.source) {
                    p.setAlpha(0.0);
                    p.setFrame(content_frame(
                        f.link.source_resize,
                        f.source.bounds().size,
                        from.size,
                    ));
                    frame.addSubview(&p);
                    f.source_picture = Some(p);
                }
            }
            // In the order the core stacks them: the last one on top.
            container.addSubview(&frame);
            hide(&f.hero);
            hide(&f.source);
            f.frame = Some(frame);
        }
    });
    UIView::performWithoutAnimation(&start, mtm);
    // Animated by the transition, on its time line.
    for f in flights.borrow().iter() {
        let Some(frame) = &f.frame else { continue };
        frame.setFrame(f.to);
        // UIKit animates a view's own layer's radius with the view.
        frame.layer().setCornerRadius(f.to_radius);
        f.picture.setFrame(content_frame(
            f.link.hero_resize,
            f.hero.bounds().size,
            f.to.size,
        ));
        if let Some(p) = &f.source_picture {
            f.picture.setAlpha(0.0);
            p.setAlpha(1.0);
            p.setFrame(content_frame(
                f.link.source_resize,
                f.source.bounds().size,
                f.to.size,
            ));
        }
    }
}

/// The pop ended: the heroes and their sources show again where the
/// pictures are. When the app took the page out meanwhile, what the core
/// moved under the pictures ends where it was going; and if the swipe was
/// cancelled, the page still goes, by the app's pop, and the pictures
/// move from the heroes to the sources with it.
fn land(flights: Vec<Flight>, cancelled: bool, landing: &dyn Landing, mtm: MainThreadMarker) {
    let gone = landing.page_gone(cancelled);
    let flown: Vec<Flight> = flights.into_iter().filter(|f| f.frame.is_some()).collect();
    if gone {
        for f in &flown {
            settle(&f.source.layer());
            settle(&f.hero.layer());
        }
    }
    if gone && cancelled && !flown.is_empty() {
        refly(flown, landing.refly_seconds(), mtm);
        return;
    }
    for f in flown {
        if let Some(frame) = &f.frame {
            frame.removeFromSuperview();
        }
        show(&f.hero);
        show(&f.source);
    }
}

/// The swipe was cancelled after the app took the page out: the app's pop
/// follows at once, and the pictures move from where the heroes are back
/// to the sources with it, above the stack.
fn refly(flights: Vec<Flight>, seconds: f64, mtm: MainThreadMarker) {
    let Some(window) = flights
        .iter()
        .find_map(|f| f.frame.as_ref().and_then(|frame| frame.window()))
    else {
        for f in &flights {
            show(&f.hero);
            show(&f.source);
        }
        return;
    };
    let flights = Rc::new(flights);
    // Where each lands, in the window, worked out before moving them.
    let targets: Vec<CGRect> = flights
        .iter()
        .map(|f| {
            f.frame
                .as_ref()
                .and_then(|frame| frame.superview())
                .map_or(f.to, |c| c.convertRect_toView(f.to, Some(&window)))
        })
        .collect();
    let lift = RcBlock::new(|| {
        for f in flights.iter() {
            let Some(frame) = &f.frame else { continue };
            frame.removeFromSuperview();
            window.addSubview(frame);
            frame.setFrame(f.from);
            frame.layer().setCornerRadius(f.radius);
            f.picture.setAlpha(1.0);
            f.picture.setFrame(content_frame(
                f.link.hero_resize,
                f.hero.bounds().size,
                f.from.size,
            ));
            if let Some(p) = &f.source_picture {
                p.setAlpha(0.0);
                p.setFrame(content_frame(
                    f.link.source_resize,
                    f.source.bounds().size,
                    f.from.size,
                ));
            }
        }
    });
    UIView::performWithoutAnimation(&lift, mtm);
    drop(lift);
    let moving = flights.clone();
    let animation = RcBlock::new(move || {
        for (f, to) in moving.iter().zip(&targets) {
            let Some(frame) = &f.frame else { continue };
            frame.setFrame(*to);
            frame.layer().setCornerRadius(f.to_radius);
            f.picture.setFrame(content_frame(
                f.link.hero_resize,
                f.hero.bounds().size,
                to.size,
            ));
            if let Some(p) = &f.source_picture {
                f.picture.setAlpha(0.0);
                p.setAlpha(1.0);
                p.setFrame(content_frame(
                    f.link.source_resize,
                    f.source.bounds().size,
                    to.size,
                ));
            }
        }
    });
    let completion = RcBlock::new(move |_finished: objc2::runtime::Bool| {
        for f in flights.iter() {
            settle(&f.source.layer());
            if let Some(frame) = &f.frame {
                frame.removeFromSuperview();
            }
            show(&f.hero);
            show(&f.source);
        }
    });
    UIView::animateWithDuration_delay_options_animations_completion(
        seconds,
        0.0,
        UIViewAnimationOptions::CurveEaseInOut,
        &animation,
        Some(&completion),
        mtm,
    );
}
