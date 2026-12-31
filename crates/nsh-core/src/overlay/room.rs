//! What an overlay shown in a popup of its own
//! ([`crate::ViewProps::beyond_root`]) draws past its frame, which its popup
//! needs room for: its shadows and outlines, its views', and where transforms
//! put them.
//!
//! A platform places its open popups after every batch, so an open menu of
//! many rows is not measured whole each time. Each view keeps what it was
//! measured to draw ([`Mark`]). One whose state changes is noted
//! ([`Mark::touch`]) and looked at again after the batch ([`settle`]), alone:
//! if it draws over the same area in its parent (another color), all that was
//! kept stands. Otherwise the views above it take its new area into theirs, as
//! far up as that makes theirs larger. Comparing what comes out, and not which
//! property changed, leaves none out.
//!
//! A popup's room does not shrink while it is open, so an area that got
//! smaller is not worth asking the view's siblings how far they reach. What
//! is above it stays as large and is noted as `loose`: it holds what is
//! drawn, and maybe more. Only where that is too much for the room the popup
//! has (the overlay itself got smaller, with room asked for by where its edge
//! was) are the loose views measured again, from what their other children
//! kept ([`outgrown`]).

use std::cell::Cell;

use crate::geometry::{Edges, Point, Points, Size};

/// Where the edges of an area are, in a view's coordinates.
pub type Area = Edges<Points>;

/// `a` and `b` in one.
pub fn union(a: Area, b: Area) -> Area {
    Area {
        top: Points(a.top.0.min(b.top.0)),
        right: Points(a.right.0.max(b.right.0)),
        bottom: Points(a.bottom.0.max(b.bottom.0)),
        left: Points(a.left.0.min(b.left.0)),
    }
}

/// What a view and its shown views draw: their frames, out by their shadows
/// and outlines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    /// With every view at its frame.
    pub rest: Area,
    /// Where the transforms of the views in it put them.
    pub moved: Area,
}

impl Drawn {
    fn union(self, other: Drawn) -> Drawn {
        Drawn {
            rest: union(self.rest, other.rest),
            moved: union(self.moved, other.moved),
        }
    }

    /// What a view of `own` that draws nothing else draws.
    fn of(own: Area) -> Drawn {
        Drawn {
            rest: own,
            moved: own,
        }
    }

    /// Whether a part of it may have reached as far as it does on some side,
    /// and no longer does: `from` became `to` (`None`: it is gone). `own` is
    /// a part that stays.
    fn left_by(self, own: Option<Area>, from: Drawn, to: Option<Drawn>) -> bool {
        left_by(self.rest, own, from.rest, to.map(|to| to.rest))
            || left_by(self.moved, own, from.moved, to.map(|to| to.moved))
    }
}

/// [`Drawn::left_by`] of one of its areas, `all`.
fn left_by(all: Area, own: Option<Area>, from: Area, to: Option<Area>) -> bool {
    // How far out on each side.
    let out = |a: Area| [-a.left.0, -a.top.0, a.right.0, a.bottom.0];
    let none = [f32::NEG_INFINITY; 4];
    let (all, from) = (out(all), out(from));
    let (own, to) = (own.map_or(none, out), to.map_or(none, out));
    (0..4).any(|i| to[i] < from[i] && from[i] >= all[i] && own[i] < all[i])
}

/// A view as its own state has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// What it draws itself: its frame, its shadows and its outline.
    pub own: Area,
    /// Its views draw nothing past its frame.
    pub clips: bool,
    /// It does not show.
    pub hidden: bool,
}

/// A platform's view, for measuring.
pub trait View: Sized {
    /// Its mark.
    fn mark(&self) -> &Mark;
    /// Its own part.
    fn look(&self) -> Look;
    /// `drawn`, in its coordinates, in its parent's: at its frame, and
    /// through its transform too.
    fn in_parent(&self, drawn: Drawn) -> Drawn;
    /// The view it is in.
    fn parent(&self) -> Option<Self>;
    /// Calls `f` with each view in it.
    fn each_child(&self, f: &mut dyn FnMut(&Self));
}

/// What a view was measured to draw.
#[derive(Debug, Clone, Copy)]
struct Kept {
    look: Look,
    /// In its coordinates; none of a view that was hidden as it was measured,
    /// whose views were not looked at.
    drawn: Option<Drawn>,
    /// `drawn` in its parent's, as that counts it; none of a hidden view.
    given: Option<Drawn>,
    /// Its state may have changed since.
    touched: bool,
    /// It may draw less than `drawn`: it got smaller, or a view in it did.
    loose: bool,
    /// An overlay's: `drawn` fits the room its popup has ([`outgrown`]).
    fits: bool,
    /// [`outgrown`] was asked about it: a popup's overlay.
    overlay: bool,
}

/// What a view keeps of being measured: nothing until it is in a popup, and
/// a pointer in every view.
#[derive(Default)]
pub struct Mark(Cell<Option<Box<Kept>>>);

impl std::fmt::Debug for Mark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Mark").field(&self.get()).finish()
    }
}

impl Mark {
    /// The view's state is about to change. Whether to give the view to the
    /// next [`settle`]: it was measured, and not given yet. Every change of
    /// every view asks, most with no popup open: that reads the mark alone.
    #[inline]
    pub fn touch(&self) -> bool {
        // SAFETY: a `Cell` is not shared with other threads, nothing here
        // runs while the reference lives, and none leaves this module.
        unsafe { &*self.0.as_ptr() }
            .as_deref()
            .is_some_and(|kept| !kept.touched)
            && self.touch_kept()
    }

    #[cold]
    #[inline(never)]
    fn touch_kept(&self) -> bool {
        let Some(mut kept) = self.0.take() else {
            return false;
        };
        let first = !std::mem::replace(&mut kept.touched, true);
        self.0.set(Some(kept));
        first
    }

    /// Whether the view is in a measured popup.
    #[inline]
    pub fn is_kept(&self) -> bool {
        // SAFETY: as in `touch`.
        unsafe { &*self.0.as_ptr() }.is_some()
    }

    fn get(&self) -> Option<Kept> {
        // SAFETY: as in `touch`; what is kept is copied out.
        unsafe { &*self.0.as_ptr() }.as_deref().copied()
    }

    /// Changes what is kept, if anything is.
    fn update(&self, change: impl FnOnce(&mut Kept)) {
        let mut kept = self.0.take();
        if let Some(kept) = &mut kept {
            change(kept);
        }
        self.0.set(kept);
    }

    /// Whether it fits the room it was last asked about ([`outgrown`]).
    #[inline]
    fn fits(&self) -> bool {
        // SAFETY: as in `touch`.
        unsafe { &*self.0.as_ptr() }
            .as_deref()
            .is_some_and(|kept| kept.fits)
    }

    /// The popup has less room than it had: [`outgrown`] asks again.
    pub fn less_room(&self) {
        self.update(|kept| kept.fits = false);
    }

    /// Whether it is the overlay of a popup, which closes as the overlay
    /// leaves its view: what it and its views keep is right for the next one,
    /// which has no room yet.
    pub fn closes(&self) -> bool {
        let mut overlay = false;
        self.update(|kept| {
            overlay = kept.overlay;
            kept.fits &= !overlay;
        });
        overlay
    }

    fn set(&self, new: Kept) {
        let mut kept = self.0.take();
        match &mut kept {
            Some(kept) => **kept = new,
            None => kept = Some(Box::new(new)),
        }
        self.0.set(kept);
    }

    /// Forgets what was measured: whether anything was.
    pub fn clear(&self) -> bool {
        self.0.take().is_some()
    }
}

/// `view` and the views above it are to be measured again: a view came into
/// it or left it. Goes up to the first that is already, so for a view in no
/// popup it reads its mark alone.
pub fn children_changed<V: View>(view: V) {
    let mut next = Some(view);
    while let Some(view) = next.filter(|view| view.mark().clear()) {
        next = view.parent();
    }
}

/// `child` came into `parent`. Whether to give it to the next [`settle`],
/// which has the views above count it: they were measured, and read no view
/// beside it.
pub fn child_added<V: View>(parent: &V, child: &V) -> bool {
    if parent.mark().get().is_none_or(|kept| kept.look.clips) {
        return false;
    }
    // As a hidden view, which counts for nothing yet.
    let zero = Points(0.0);
    child.mark().set(Kept {
        look: Look {
            own: Edges {
                top: zero,
                right: zero,
                bottom: zero,
                left: zero,
            },
            clips: false,
            hidden: true,
        },
        drawn: None,
        given: None,
        touched: true,
        loose: false,
        fits: false,
        overlay: false,
    });
    true
}

/// `child` left `parent`, which stays as large, as where a view hides.
/// Whether it is the overlay of a popup, which is to be measured anew.
pub fn child_left<V: View>(parent: V, child: &V) -> bool {
    let Some(kept) = child.mark().get() else {
        return false;
    };
    child.mark().clear();
    if kept.given.is_some() {
        child_moved(Some(parent), kept.given, None, false);
    }
    kept.overlay
}

/// Only the origin of a view marked `mark` changes, to `at`, in the view
/// marked `parent`. True if that one counts it for as much as before: it was
/// noted here, and the change is no [`Mark::touch`].
pub fn moved_inside(mark: &Mark, parent: &Mark, at: Point<Points>) -> bool {
    counted_inside(mark, parent, at, |_| true)
}

/// [`moved_inside`] of a view that goes from size `old` to `new` as well, not
/// transformed. `views`: it has views, which may draw past it as it shrinks.
pub fn resized_inside(
    mark: &Mark,
    parent: &Mark,
    at: Point<Points>,
    (old, new): (Size<Points>, Size<Points>),
    views: bool,
) -> bool {
    let frame = |size: Size<Points>| Area {
        top: Points(0.0),
        right: size.width,
        bottom: size.height,
        left: Points(0.0),
    };
    counted_inside(mark, parent, at, |kept| {
        // It draws its frame, no more, and so it will.
        let drawn = Drawn::of(frame(old));
        let grows = old.width.0 <= new.width.0 && old.height.0 <= new.height.0;
        if kept.look.own != drawn.rest
            || kept.drawn != Some(drawn)
            || (views && !kept.look.clips && !grows)
        {
            return false;
        }
        kept.look.own = frame(new);
        kept.drawn = Some(Drawn::of(kept.look.own));
        true
    })
}

/// Notes the view marked `mark` as `change` has it, at `at` in the view marked
/// `parent`, if that one counts it for as much as before. Else nothing is
/// noted.
#[inline]
fn counted_inside(
    mark: &Mark,
    parent: &Mark,
    at: Point<Points>,
    change: impl FnOnce(&mut Kept) -> bool,
) -> bool {
    let mut kept = mark.0.take();
    // SAFETY: as in `Mark::touch`.
    let around = unsafe { &*parent.0.as_ptr() }.as_deref();
    let inside = (|| {
        let (kept, around) = (kept.as_deref_mut()?, around?);
        let (drawn, given, all) = (kept.drawn?, kept.given?, around.drawn?);
        // A transform is left to `settle`, and so is an overlay in another's
        // popup, which its own follows.
        if kept.touched || kept.overlay || drawn.rest != drawn.moved || given.rest != given.moved {
            return None;
        }
        let was = kept.look;
        if !change(kept) {
            return None;
        }
        let new = kept.drawn?.rest;
        let to = Area {
            top: Points(new.top.0 + at.y.0),
            right: Points(new.right.0 + at.x.0),
            bottom: Points(new.bottom.0 + at.y.0),
            left: Points(new.left.0 + at.x.0),
        };
        let as_far = |all: Area| {
            holds(all, to)
                && (around.loose || !left_by(all, Some(around.look.own), given.rest, Some(to)))
        };
        // Cut off, it counts for nothing.
        if !around.look.clips && !(as_far(all.rest) && (all.rest == all.moved || as_far(all.moved)))
        {
            (kept.look, kept.drawn) = (was, Some(drawn));
            return None;
        }
        kept.given = Some(Drawn::of(to));
        Some(())
    })()
    .is_some();
    mark.0.set(kept);
    inside
}

/// Whether `b` is inside `a`.
fn holds(a: Area, b: Area) -> bool {
    a.top.0 <= b.top.0 && a.left.0 <= b.left.0 && b.right.0 <= a.right.0 && b.bottom.0 <= a.bottom.0
}

/// `parent` counted `from` for a view in it, which gives it `to` now
/// (`None`: nothing), or less if `loose`. Whether the overlay draws more, or
/// maybe less.
fn child_moved<V: View>(
    parent: Option<V>,
    mut from: Option<Drawn>,
    mut to: Option<Drawn>,
    mut loose: bool,
) -> bool {
    let mut next = parent;
    let mut overlay = false;
    while let Some(view) = next {
        let Some(kept) = view.mark().get() else {
            return overlay;
        };
        // Cutting it off, or not looked into: it counts for nothing in it.
        let (Some(drawn), false) = (kept.drawn, kept.look.clips) else {
            return overlay;
        };
        let now = to.map_or(drawn, |to| drawn.union(to));
        loose |=
            kept.loose || from.is_some_and(|from| drawn.left_by(Some(kept.look.own), from, to));
        if now == drawn && loose == kept.loose {
            return overlay;
        }
        let given = kept.given.map(|given| match now == drawn {
            true => given,
            false => view.in_parent(now),
        });
        view.mark().set(Kept {
            drawn: Some(now),
            given,
            loose,
            fits: false,
            ..kept
        });
        overlay |= kept.overlay;
        if given.is_none() {
            return overlay;
        }
        (from, to) = (kept.given, given);
        next = view.parent();
    }
    overlay
}

/// Looks at the views `touched` since the last time ([`Mark::touch`]), and
/// has the views above them count what they draw now. Whether an overlay
/// itself changed, or may draw over another area.
pub fn settle<V: View>(touched: impl IntoIterator<Item = V>) -> bool {
    let mut overlays = false;
    for view in touched {
        // None once the views in it are to be measured again.
        let Some(kept) = view.mark().get().filter(|kept| kept.touched) else {
            continue;
        };
        overlays |= kept.overlay;
        let look = view.look();
        let own = Drawn::of(look.own);
        let (drawn, loose) = match kept.drawn {
            // Its views stay unseen.
            None if look.hidden => (None, false),
            // The same itself: it may have moved.
            Some(drawn) if look == kept.look => (Some(drawn), kept.loose),
            Some(_) if look.clips => (Some(own), false),
            Some(drawn) if !kept.look.clips => {
                let left = drawn.left_by(None, Drawn::of(kept.look.own), Some(own));
                (Some(drawn.union(own)), kept.loose || left)
            }
            // It shows, or cuts them off no longer.
            _ => {
                let shown = measure_as(&view, look);
                (shown.drawn, shown.loose)
            }
        };
        let given = drawn
            .filter(|_| !look.hidden)
            .map(|drawn| view.in_parent(drawn));
        if look == kept.look && given == kept.given {
            view.mark().update(|kept| kept.touched = false);
            continue;
        }
        view.mark().set(Kept {
            look,
            drawn,
            given,
            touched: false,
            loose,
            fits: false,
            overlay: kept.overlay,
        });
        overlays |= child_moved(view.parent(), kept.given, given, loose && given.is_some());
    }
    overlays
}

/// What overlay `view` and its shown views draw, unless that `fits` the room
/// its popup has, which only grows ([`Mark::less_room`]). Reads what the
/// overlay kept alone, but for one that grew out of the room or got smaller.
/// The views touched were settled ([`settle`]).
pub fn outgrown<V: View>(view: &V, fits: impl Fn(Drawn) -> bool) -> Option<Drawn> {
    if view.mark().fits() {
        return None;
    }
    let all = |kept: Kept| kept.drawn.unwrap_or(Drawn::of(kept.look.own));
    let kept = measure(view);
    let fit = |drawn: Drawn| {
        let fit = fits(drawn);
        view.mark().update(|kept| {
            kept.fits = fit;
            kept.overlay = true;
        });
        fit
    };
    if fit(all(kept)) {
        return None;
    }
    if !kept.loose {
        return Some(all(kept));
    }
    let drawn = all(tighten(view));
    (!fit(drawn)).then_some(drawn)
}

/// What overlay `view` and its shown views draw, no more ([`outgrown`]).
pub fn drawn<V: View>(view: &V) -> Drawn {
    let kept = tighten(view);
    kept.drawn.unwrap_or(Drawn::of(kept.look.own))
}

/// Measures `view` again where it or a view in it may draw less than is kept,
/// from what the others kept.
fn tighten<V: View>(view: &V) -> Kept {
    let kept = measure(view);
    if !kept.loose {
        return kept;
    }
    view.each_child(&mut |child| {
        if child.mark().get().is_some_and(|kept| kept.loose) {
            tighten(child);
        }
    });
    measure_as(view, view.look())
}

fn measure<V: View>(view: &V) -> Kept {
    match view.mark().get() {
        // One that was hidden or came in, and not settled yet: now is as good.
        Some(kept) if !kept.touched || kept.drawn.is_some() => kept,
        _ => measure_as(view, view.look()),
    }
}

/// Measures `view`, which looks like `look`.
fn measure_as<V: View>(view: &V, look: Look) -> Kept {
    let mut loose = false;
    let drawn = (!look.hidden).then(|| {
        let mut all = Drawn::of(look.own);
        if !look.clips {
            view.each_child(&mut |child| {
                let kept = measure(child);
                if let Some(given) = kept.given {
                    all = all.union(given);
                    loose |= kept.loose;
                }
            });
        }
        all
    });
    let kept = Kept {
        look,
        drawn,
        given: drawn.map(|drawn| view.in_parent(drawn)),
        touched: false,
        loose,
        fits: false,
        overlay: view.mark().get().is_some_and(|kept| kept.overlay),
    };
    view.mark().set(kept);
    kept
}

/// Overlay `view`'s popup closed: its views keep nothing more.
pub fn forget<V: View>(view: &V) {
    if view.mark().clear() {
        view.each_child(&mut |child| forget(child));
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        rc::{Rc, Weak},
    };

    use super::*;
    use crate::geometry::{point, size};

    fn area(left: f32, top: f32, right: f32, bottom: f32) -> Area {
        Area {
            top: Points(top),
            right: Points(right),
            bottom: Points(bottom),
            left: Points(left),
        }
    }

    #[derive(Default)]
    struct Node {
        mark: Mark,
        size: Cell<f32>,
        at: Cell<(f32, f32)>,
        scale: Cell<Option<f32>>,
        shadow: Cell<f32>,
        clips: Cell<bool>,
        hidden: Cell<bool>,
        parent: RefCell<Weak<Node>>,
        children: RefCell<Vec<Tree>>,
        looks: Rc<Cell<usize>>,
        /// How often it was read as a child of another.
        read: Rc<Cell<usize>>,
    }

    #[derive(Clone)]
    struct Tree(Rc<Node>);

    /// The views looked at, and those read as another's child.
    type Counts = (Rc<Cell<usize>>, Rc<Cell<usize>>);

    impl View for Tree {
        fn mark(&self) -> &Mark {
            &self.0.mark
        }

        fn look(&self) -> Look {
            self.0.looks.set(self.0.looks.get() + 1);
            let (size, by) = (self.0.size.get(), self.0.shadow.get());
            Look {
                own: area(-by, -by, size + by, size + by),
                clips: self.0.clips.get(),
                hidden: self.0.hidden.get(),
            }
        }

        fn in_parent(&self, drawn: Drawn) -> Drawn {
            let (x, y) = self.0.at.get();
            let at = |a: Area, by: f32| {
                let [l, t, r, b] = [a.left, a.top, a.right, a.bottom].map(|v| v.0 * by);
                area(l + x, t + y, r + x, b + y)
            };
            Drawn {
                rest: at(drawn.rest, 1.0),
                moved: at(drawn.moved, self.0.scale.get().unwrap_or(1.0)),
            }
        }

        fn parent(&self) -> Option<Self> {
            self.0.parent.borrow().upgrade().map(Tree)
        }

        fn each_child(&self, f: &mut dyn FnMut(&Self)) {
            let children = self.0.children.borrow();
            self.0.read.set(self.0.read.get() + children.len());
            children.iter().for_each(f);
        }
    }

    thread_local! {
        static ADDED: RefCell<Vec<Tree>> = const { RefCell::new(Vec::new()) };
    }

    impl Tree {
        fn new((looks, read): &Counts, size: f32, at: (f32, f32)) -> Tree {
            let node = Node {
                looks: looks.clone(),
                read: read.clone(),
                ..Default::default()
            };
            node.size.set(size);
            node.at.set(at);
            Tree(Rc::new(node))
        }

        fn add(&self, child: &Tree) {
            *child.0.parent.borrow_mut() = Rc::downgrade(&self.0);
            self.0.children.borrow_mut().push(child.clone());
            if child_added(self, child) {
                ADDED.with_borrow_mut(|a| a.push(child.clone()));
            }
        }

        fn leave(&self) {
            let Some(parent) = self.parent() else { return };
            *self.0.parent.borrow_mut() = Weak::new();
            let mut children = parent.0.children.borrow_mut();
            children.retain(|c| !Rc::ptr_eq(&c.0, &self.0));
            drop(children);
            child_left(parent, self);
        }

        /// The whole of it measured, whatever is kept.
        fn walk(&self) -> Drawn {
            let look = self.look();
            let mut all = Drawn {
                rest: look.own,
                moved: look.own,
            };
            if !look.clips {
                for child in self.0.children.borrow().iter() {
                    if !child.0.hidden.get() {
                        all = all.union(child.in_parent(child.walk()));
                    }
                }
            }
            all
        }
    }

    /// A change looks at the views that changed and at none beside them,
    /// however many there are, while what is drawn fits the room there is.
    #[test]
    fn a_change_in_the_room_reads_no_other_view() {
        for count in [20, 1000] {
            let counts = Counts::default();
            let (looks, read) = &counts;
            let overlay = Tree::new(&counts, 100.0, (0.0, 0.0));
            let list = Tree::new(&counts, 100.0, (0.0, 0.0));
            overlay.add(&list);
            let rows: Vec<Tree> = (0..count)
                .map(|i| {
                    let row = Tree::new(&counts, 20.0, (0.0, i as f32 * 0.05));
                    row.add(&Tree::new(&counts, 10.0, (2.0, 2.0)));
                    list.add(&row);
                    row
                })
                .collect();
            let room = Cell::new(overlay.walk());
            looks.set(0);
            // The views looked at and read, and whether the room grew.
            let measured = |touched: &[&Tree]| {
                let touched = touched.iter().filter(|t| t.0.mark.touch());
                looks.set(0);
                read.set(0);
                settle(touched.map(|t| (*t).clone()));
                let fits = |drawn: Drawn| room.get().union(drawn) == room.get();
                let more = outgrown(&overlay, fits);
                room.set(more.map_or(room.get(), |more| room.get().union(more)));
                let counted = (looks.get(), read.get(), more.is_some());
                assert_eq!(room.get(), room.get().union(overlay.walk()));
                counted
            };
            let all = 2 + 2 * count;
            assert_eq!(measured(&[]), (all, all - 1, false), "all of them once");
            assert_eq!(measured(&[]), (0, 0, false));
            let row = &rows[7];
            assert_eq!(measured(&[row]), (1, 0, false), "it draws where it did");
            row.0.at.set((50.0, 40.0));
            assert_eq!(measured(&[row]), (1, 0, false), "still in the list");
            row.0.at.set((90.0, 40.0));
            assert_eq!(measured(&[row]), (1, 0, true), "past its edge");
            row.0.at.set((0.0, 40.0));
            assert_eq!(measured(&[row]), (1, 0, false), "and back");
            row.0.at.set((90.0, 40.0));
            assert_eq!(measured(&[row]), (1, 0, false), "where it was before");
            row.0.shadow.set(8.0);
            // Something got smaller before: more room is asked for once it is
            // known that no less will do.
            let (_, read, more) = measured(&[row]);
            assert!(more && read > 0, "a focus ring");
            row.0.shadow.set(0.0);
            assert_eq!(measured(&[row]), (1, 0, false), "it goes");
            row.0.shadow.set(8.0);
            assert_eq!(measured(&[row]), (1, 0, false), "and is back");
            row.0.shadow.set(0.0);
            assert_eq!(measured(&[row]), (1, 0, false));
            row.0.hidden.set(true);
            assert_eq!(measured(&[row]), (1, 0, false), "with the row");
            row.0.children.borrow()[0].0.size.set(9000.0);
            let label = row.0.children.borrow()[0].clone();
            assert_eq!(measured(&[&label]), (1, 0, false), "not seen");
            label.0.size.set(10.0);
            assert_eq!(measured(&[&label]), (1, 0, false));
            // The overlay got smaller, and what was at its edge with it: only
            // now does it matter where the others are.
            overlay.0.size.set(100.0);
            row.0.hidden.set(false);
            row.0.at.set((0.0, 40.0));
            measured(&[row]);
            room.set(overlay.walk());
            overlay.0.mark.less_room();
            assert!(!measured(&[]).2, "measured again, and it fits");
            assert_eq!(measured(&[]), (0, 0, false), "once");
            forget(&overlay);
            assert!(!rows[3].0.mark.touch(), "nothing is kept");
        }
    }

    /// Whatever changes, in whatever order and number, the room is enough for
    /// what measuring the whole overlay again comes to, and grows to no more.
    #[test]
    fn what_is_kept_comes_to_a_whole_walk() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as usize % below
        };
        let (mut noted, mut resized) = (0, 0);
        for _ in 0..40 {
            let mut ask = true;
            let counts = Counts::default();
            let overlay = Tree::new(&counts, 100.0, (0.0, 0.0));
            let mut room = overlay.walk();
            let mut views = vec![overlay.clone()];
            for _ in 0..30 {
                let at = (next(200) as f32 - 100.0, next(200) as f32 - 100.0);
                let view = Tree::new(&counts, next(60) as f32, at);
                views[next(views.len())].add(&view);
                views.push(view);
            }
            let mut touched: Vec<Tree> = Vec::new();
            for step in 0..400 {
                for _ in 0..next(4) {
                    let view = views[1 + next(views.len() - 1)].clone();
                    let node = &view.0;
                    let mut state = || {
                        if node.mark.touch() {
                            touched.push(view.clone());
                        }
                    };
                    match next(10) {
                        9 => {
                            let (x, y) = node.at.get();
                            let to = (x + next(5) as f32 - 2.0, y);
                            let (old, new) = (node.size.get(), next(60) as f32);
                            let square = |side| size(Points(side), Points(side));
                            let sizes = (square(old), square(new));
                            let views = !node.children.borrow().is_empty();
                            let inside = node.scale.get().is_none()
                                && view.parent().is_some_and(|parent| {
                                    let to = point(Points(to.0), Points(to.1));
                                    resized_inside(&node.mark, &parent.0.mark, to, sizes, views)
                                });
                            resized += usize::from(inside);
                            if !inside {
                                state();
                            }
                            node.size.set(new);
                            node.at.set(to);
                        }
                        8 => {
                            let (x, y) = node.at.get();
                            let to = (x + next(5) as f32 - 2.0, y + next(5) as f32 - 2.0);
                            let inside = view.parent().is_some_and(|parent| {
                                let to = point(Points(to.0), Points(to.1));
                                moved_inside(&node.mark, &parent.0.mark, to)
                            });
                            noted += usize::from(inside);
                            if !inside {
                                state();
                            }
                            node.at.set(to);
                        }
                        0 => (state(), node.size.set(next(60) as f32)).1,
                        1 => (state(), node.at.set((next(300) as f32 - 150.0, 5.0))).1,
                        2 => (state(), node.scale.set(Some(next(5) as f32))).1,
                        3 => (state(), node.shadow.set(next(40) as f32)).1,
                        4 => (state(), node.clips.set(!node.clips.get())).1,
                        5 => (state(), node.hidden.set(!node.hidden.get())).1,
                        // Touched for nothing.
                        6 => state(),
                        // Into another view that is not in it, with all in it.
                        _ => {
                            let to = views[next(views.len())].clone();
                            let mut above = Some(to.clone());
                            let inside = std::iter::from_fn(|| {
                                let at = above.take()?;
                                above = at.parent();
                                Some(at)
                            })
                            .any(|at| Rc::ptr_eq(&at.0, node));
                            if !inside {
                                view.leave();
                                // Out of any for a while, now and then.
                                if next(3) > 0 {
                                    to.add(&view);
                                }
                            }
                        }
                    }
                }
                ask |= settle(ADDED.take().into_iter().chain(touched.drain(..)));
                let all = overlay.walk();
                // Room that only grows, and never too much, and is enough as
                // long as no overlay changed.
                if std::mem::take(&mut ask)
                    && let Some(more) = outgrown(&overlay, |drawn| room.union(drawn) == room)
                {
                    assert_eq!(more, all, "step {step}");
                    room = room.union(more);
                }
                assert_eq!(room, room.union(all), "step {step}");
                // Popups that close, and the overlay smaller than its room.
                match next(16) {
                    0 => {
                        room = all;
                        overlay.0.mark.less_room();
                        ask = true;
                    }
                    1 => assert_eq!(drawn(&overlay), all, "step {step}"),
                    _ => {}
                }
            }
        }
        assert!(noted > 100, "{noted} moves noted in place");
        assert!(resized > 50, "{resized} sizes noted in place");
    }
}
